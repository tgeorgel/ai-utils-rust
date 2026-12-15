//! `legacy:ai-agent` through its shim, and the native `agent:list`,
//! `agent:show`, `agent:validate` and `agent:publish-plan`: the argument
//! loop, the differentials against bash (`AIU_BASHREF=1`), the native
//! views against the shim's, D7's refusal of a relative `agents_root`, and
//! the read-only promise.
//!
//! Every run has a scratch `HOME` and `TASKS_DIR`, and a stub `tmux` first
//! on `PATH`: no test starts a tmux server. The fixture is synthetic.

mod support;

use std::fs;
use std::path::Path;
use std::time::SystemTime;

use ai_app::console::agent::{AGENT_USAGE, AgentMode, LegacyAgent, parse_legacy_agent};
use support::scratch::{Scratch, bashref, output, text};

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

type Parsed = Result<LegacyAgent, (u8, String)>;

fn mode(mode: AgentMode) -> Parsed {
    Ok(LegacyAgent { mode, help: false })
}

/// One row per branch of bash `ai-agent`'s loop (l.48–62).
#[test]
fn parse_legacy_agent_cases() {
    use AgentMode::{List, PublishPlan, Show, Validate};
    let show = |s: &str| mode(Show(s.to_owned()));
    let plan = |s: &str| mode(PublishPlan(Some(s.to_owned())));
    let help = Ok(LegacyAgent {
        mode: List,
        help: true,
    });
    let unknown = |a: &str| Err((1, format!("Unknown option: {a}\n{AGENT_USAGE}")));
    let refused = Err((
        1,
        "ai-agent: 2: --show requires a routine slug\n".to_owned(),
    ));
    let rows: Vec<(Vec<&str>, Parsed)> = vec![
        (vec![], mode(List)),
        (vec!["--list"], mode(List)),
        (vec!["--show", "s"], show("s")),
        (vec!["--show=s"], show("s")),
        (vec!["--show="], show("")),
        // `${2:?}`: whatever follows is the slug, a flag included.
        (vec!["--show", "--list"], show("--list")),
        (vec!["--show"], refused.clone()),
        (vec!["--show", ""], refused),
        (vec!["--validate"], mode(Validate)),
        (vec!["--publish-plan"], mode(PublishPlan(None))),
        (vec!["--publish-plan", "s"], plan("s")),
        (vec!["--publish-plan=s"], plan("s")),
        (vec!["--publish-plan="], mode(PublishPlan(None))),
        // An empty positional is taken (it does not start with `-`).
        (vec!["--publish-plan", ""], mode(PublishPlan(None))),
        // The last mode wins, and the flag is not swallowed.
        (vec!["--publish-plan", "--validate"], mode(Validate)),
        (vec!["--show", "a", "--list"], mode(List)),
        // One ARG_SLUG for both modes: a bare --publish-plan keeps it.
        (vec!["--show", "a", "--publish-plan"], plan("a")),
        (vec!["--publish-plan", "x", "--show=y"], show("y")),
        (vec!["--bogus"], unknown("--bogus")),
        (vec!["foo"], unknown("foo")),
        (vec!["--bogus", "-h"], unknown("--bogus")),
        (vec!["-h"], help.clone()),
        (vec!["--help"], help.clone()),
        (vec!["-h", "--bogus"], help),
    ];
    for (argv, want) in rows {
        assert_eq!(parse_legacy_agent(&args(&argv)), want, "{argv:?}");
    }
}

// ── The fixture ───────────────────────────────────────────────────────

/// Two agents under `dir` (relative to the scratch root):
/// - `alpha` (ceiling `propose`): `daily-digest`, published in
///   `scheduled/`, and `over-reach`, whose `act` exceeds the ceiling;
/// - `beta` (ceiling `act`): `bad-sched`, with an invalid schedule and a
///   runner that has no provider.
fn agents(s: &Scratch, dir: &str) {
    s.put(
        &format!("{dir}/alpha/AGENT.md"),
        "# Alpha\n\n## Domain\nSynthetic digests\n\n## Sources\nexample inbox\n\n\
         ## Permission-Ceiling\npropose\n",
    );
    s.put(
        &format!("{dir}/alpha/routines/daily-digest.md"),
        DAILY_DIGEST,
    );
    s.put(
        &format!("{dir}/alpha/routines/over-reach.md"),
        "## Kind\nmonitor\n\n## Schedule\nweekly\n\n## Agent\nalpha\n\n## Permission\nact\n\n\
         Reach too far.\n",
    );
    s.put(
        &format!("{dir}/beta/AGENT.md"),
        "# Beta\n\n## Domain\nSynthetic plans\n\n## Sources\nexample notes\n\n\
         ## Permission-Ceiling\nact\n",
    );
    s.put(
        &format!("{dir}/beta/routines/bad-sched.md"),
        "## Kind\nplanner\n\n## Schedule\nwhenever\n\n## Agent\nbeta\n\n## Permission\npropose\n\n\
         ## Runner\nnope\n\nPlan something.\n",
    );
}

const DAILY_DIGEST: &str = "## Kind\ntemplate\n\n## Schedule\ndaily\n\n## Agent\nalpha\n\n\
                            ## Permission\nread\n\nDigest the day.\n";

/// The tree: `daily-digest` published.
fn tree(s: &Scratch) {
    s.put("tasks/scheduled/daily-digest.md", DAILY_DIGEST);
}

/// Every legacy mode the differential runs.
const MODES: [&[&str]; 13] = [
    &["--list"],
    &[],
    &["--show", "daily-digest"],
    &["--show", "nosuch"],
    &["--show="],
    &["--validate"],
    &["--publish-plan"],
    &["--publish-plan", "over-reach"],
    &["--publish-plan", "nosuch"],
    &["--publish-plan", "--validate"],
    &["--show", "bad-sched", "--publish-plan"],
    &["-h"],
    &["--bogus"],
];

/// Where the definitions are, and the config line naming them.
#[derive(Clone, Copy)]
enum Root {
    /// `agents_root=<root>/defs`.
    Absolute,
    /// No `agents_root`: `<script_dir>/agents`.
    Default,
    /// `agents_root=<root>/missing`, which does not exist.
    Missing,
    /// `agents_root=rel/agents`, which resolves from the cwd (`home/`).
    Relative,
}

impl Root {
    /// The config line, and where [`agents`] puts the fixture (if at all).
    fn layout(self, s: &Scratch) -> (String, Option<&'static str>) {
        let root = s.root().display();
        match self {
            Root::Absolute => (format!("agents_root={root}/defs\n"), Some("defs")),
            Root::Default => (String::new(), Some("app/agents")),
            Root::Missing => (format!("agents_root={root}/missing\n"), None),
            Root::Relative => (
                "agents_root=rel/agents\n".to_owned(),
                Some("home/rel/agents"),
            ),
        }
    }
}

/// `s` with the fixture at `root`'s place, the config in `app/config`.
fn setup(s: &Scratch, root: Root) {
    let (config, dir) = root.layout(s);
    s.put("app/config", &config);
    if let Some(dir) = dir {
        agents(s, dir);
    }
    tree(s);
}

/// `t` with the scratch root replaced by `<ROOT>`.
fn mask(s: &Scratch, t: &str) -> String {
    let canon = fs::canonicalize(s.root()).unwrap();
    t.replace(&canon.display().to_string(), "<ROOT>")
        .replace(&s.root().display().to_string(), "<ROOT>")
}

/// The bash D10 line (`<script>: line N: 2: <msg>` against the shim's
/// `<script>: 2: <msg>`), masked.
fn mask_d10(t: &str) -> String {
    t.lines()
        .map(|l| {
            if l.ends_with(": 2: --show requires a routine slug") {
                "<D10>"
            } else {
                l
            }
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
struct Seen {
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

fn seen(s: &Scratch, out: &std::process::Output) -> Seen {
    Seen {
        status: out.status.code(),
        stdout: mask(s, &text(&out.stdout)),
        stderr: mask_d10(&mask(s, &text(&out.stderr))),
    }
}

/// `ai-agent argv` on bash's tree and on the shim's, each set up at `root`.
fn both(root: Root, argv: &[&str]) -> (Seen, Seen) {
    let bash = Scratch::bare("");
    bash.install_bash(&["ai-agent"]);
    setup(&bash, root);
    let b = seen(&bash, &output(&mut bash.script("ai-agent", argv)));
    let shim = Scratch::new(&["ai-agent"], "");
    setup(&shim, root);
    let s = seen(&shim, &output(&mut shim.script("ai-agent", argv)));
    (b, s)
}

#[test]
fn agent_shim_matches_bash() {
    if !bashref() {
        eprintln!("skipped: AIU_BASHREF unset");
        return;
    }
    for (label, root) in [
        ("absolute", Root::Absolute),
        ("default", Root::Default),
        ("missing", Root::Missing),
        ("relative", Root::Relative),
    ] {
        // Not vacuous: bash sees the fixture wherever it is.
        let (listed, _) = both(root, &["--list"]);
        let (validated, _) = both(root, &["--validate"]);
        if matches!(root, Root::Missing) {
            assert_eq!(listed.stdout, "(no agents defined)\n", "{label}");
            assert!(listed.stderr.contains("agents_dir:"), "{label}: {listed:?}");
        } else {
            assert!(
                listed.stdout.contains("daily-digest"),
                "{label}: {listed:?}"
            );
            assert!(listed.stdout.contains("published"), "{label}: {listed:?}");
            assert!(
                validated.stdout.contains("exceeds the charter ceiling"),
                "{label}: {validated:?}"
            );
            assert!(
                validated.stdout.contains("not a valid schedule"),
                "{label}: {validated:?}"
            );
        }
        for argv in MODES {
            let (bash, shim) = both(root, argv);
            assert_eq!(
                shim, bash,
                "{label} {argv:?}: shim (left) against bash (right)"
            );
        }
    }
    // The D10 refusal: the masked line, status 1, no stdout.
    let (bash, shim) = both(Root::Absolute, &["--show"]);
    assert_eq!(bash.stderr, "<D10>\n");
    assert_eq!(shim, bash, "--show alone");
}

// ── Native ────────────────────────────────────────────────────────────

/// One scratch: the fixture at `defs/`, `agents_root` absolute in both
/// the shim's config and `~/.config/ai-utils/config`.
fn native_scratch() -> Scratch {
    let s = Scratch::new(&["ai-agent"], "");
    setup(&s, Root::Absolute);
    let config = fs::read_to_string(s.path("app/config")).unwrap();
    s.put("home/.config/ai-utils/config", &config);
    s
}

#[test]
fn native_agent_commands() {
    let s = native_scratch();
    let ai = Path::new(env!("CARGO_BIN_EXE_ai"));
    let pairs: [(&[&str], &[&str]); 7] = [
        (&["agent:list"], &["--list"]),
        (&["agent:show", "daily-digest"], &["--show", "daily-digest"]),
        (&["agent:show", "nosuch"], &["--show", "nosuch"]),
        (&["agent:validate"], &["--validate"]),
        (&["agent:publish-plan"], &["--publish-plan"]),
        (
            &["agent:publish-plan", "over-reach"],
            &["--publish-plan", "over-reach"],
        ),
        (
            &["agent:publish-plan", "nosuch"],
            &["--publish-plan", "nosuch"],
        ),
    ];
    for (native, legacy) in pairs {
        let n = output(&mut s.command(ai, native));
        let l = output(&mut s.script("ai-agent", legacy));
        assert!(!n.stdout.is_empty() || !n.stderr.is_empty(), "{native:?}");
        assert_eq!(text(&n.stdout), text(&l.stdout), "{native:?} stdout");
        assert_eq!(text(&n.stderr), text(&l.stderr), "{native:?} stderr");
        assert_eq!(n.status.code(), l.status.code(), "{native:?} status");
    }
}

/// D7: a relative `agents_root` is refused by every native command, before
/// core runs.
#[test]
fn native_relative_agents_root_refused() {
    let s = Scratch::bare("");
    s.put("home/.config/ai-utils/config", "agents_root=rel/agents\n");
    agents(&s, "home/rel/agents");
    let ai = Path::new(env!("CARGO_BIN_EXE_ai"));
    let cases: [&[&str]; 6] = [
        &["agent:list"],
        &["agent:show", "daily-digest"],
        &["agent:validate"],
        &["agent:publish-plan"],
        &["agent:ask", "--context", "x"],
        &["agent:ask"],
    ];
    for argv in cases {
        let out = output(&mut s.command(ai, argv));
        assert_eq!(
            text(&out.stderr),
            "agents_root must be an absolute path: rel/agents\n",
            "{argv:?}"
        );
        assert_eq!(text(&out.stdout), "", "{argv:?}");
        assert_eq!(out.status.code(), Some(1), "{argv:?}");
    }
}

/// A native agent command loads the config once: a malformed line warns
/// once, not once for D7's check and again for the run.
#[test]
fn native_config_warning_printed_once() {
    let s = Scratch::bare("");
    agents(&s, "home/agents");
    let root = s.path("home/agents");
    s.put(
        "home/.config/ai-utils/config",
        &format!("not a config line\nagents_root={}\n", root.display()),
    );
    let ai = Path::new(env!("CARGO_BIN_EXE_ai"));
    let cases: [&[&str]; 4] = [
        &["agent:list"],
        &["agent:validate"],
        &["agent:ask", "--context", "nobody", "hi"],
        &["agent:ask"],
    ];
    for argv in cases {
        let out = output(&mut s.command(ai, argv));
        let err = text(&out.stderr);
        assert_eq!(
            err.matches("config:1: not understood, ignored").count(),
            1,
            "{argv:?}: {err}"
        );
    }
}

// ── Read-only ─────────────────────────────────────────────────────────

/// Every entry under `root`, relative, sorted, with its mtime and (for a
/// file) its contents.
fn stamped(root: &Path) -> String {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else {
            return;
        };
        for entry in rd {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().display().to_string();
            let meta = fs::symlink_metadata(&path).unwrap();
            let mtime = meta
                .modified()
                .unwrap()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            if meta.is_dir() {
                out.push(format!("d {rel} {mtime}\n"));
                walk(root, &path, out);
            } else {
                let body = fs::read(&path).unwrap_or_default();
                out.push(format!(
                    "f {rel} {mtime}\n{}",
                    String::from_utf8_lossy(&body)
                ));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out.concat()
}

#[test]
fn legacy_writes_nothing() {
    let s = Scratch::new(&["ai-agent"], "");
    setup(&s, Root::Absolute);
    let before = (stamped(&s.tasks()), stamped(&s.path("defs")));
    assert!(before.0.contains("daily-digest"), "{before:?}");
    for argv in MODES.iter().chain([&["--show"] as &[&str]].iter()) {
        let out = output(&mut s.script("ai-agent", argv));
        assert!(out.status.code().is_some(), "{argv:?}: {out:?}");
        let after = (stamped(&s.tasks()), stamped(&s.path("defs")));
        assert_eq!(after, before, "{argv:?} wrote");
    }
}
