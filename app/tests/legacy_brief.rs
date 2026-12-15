//! `legacy:ai-brief` and `legacy:ai-briefs` through their shims, and the
//! native `brief:decompose`: the argument loops, the tmux launch (stubbed),
//! the exact session check, a brief named as typed, `--run`'s criteria
//! gate (the black-box case of bash's `test_brief_criteria.py`), the
//! differentials against bash (`AIU_BASHREF=1`), and the native detached
//! fan-out with no `tmux` on `PATH`.
//!
//! Every run has a scratch `HOME` and `TASKS_DIR`, and a stub `tmux` first
//! on `PATH` (or none at all): no test starts a tmux server. Every provider
//! is a scratch stub: no run reaches a real CLI.

mod support;

use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use ai_app::console::brief::{
    BRIEF_USAGE, BRIEFS_USAGE, LegacyBrief, LegacyBriefs, parse_legacy_brief, parse_legacy_briefs,
};
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process};
use support::scratch::{Scratch, bashref, listing, noop_provider, output, text};

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn os_args(a: &[&str]) -> Vec<OsString> {
    a.iter().map(OsString::from).collect()
}

fn brief(run: bool, runner: Option<&str>, file: Option<&str>) -> LegacyBrief {
    LegacyBrief {
        run,
        runner: runner.map(str::to_owned),
        brief: file.map(OsString::from),
        help: false,
    }
}

/// `a<0xff>.md`: a brief name that is not UTF-8.
fn non_utf8_name() -> OsString {
    OsStr::from_bytes(b"a\xff.md").to_os_string()
}

fn brief_help() -> LegacyBrief {
    LegacyBrief {
        run: false,
        runner: None,
        brief: None,
        help: true,
    }
}

/// One row per branch of bash `ai-brief`'s loop (l.46–80).
#[test]
fn parse_legacy_brief_cases() {
    type Parsed = Result<LegacyBrief, (u8, String)>;
    let refused = |m: &str| Err((1, format!("ai-brief: 2: {m}\n")));
    let rows: Vec<(Vec<&str>, Parsed)> = vec![
        (vec![], Ok(brief(false, None, None))),
        (vec!["--run", "F"], Ok(brief(true, None, Some("F")))),
        (
            vec!["--runner", "R", "--run", "F"],
            Ok(brief(true, Some("R"), Some("F"))),
        ),
        (
            vec!["--run", "F", "--runner", "R"],
            Ok(brief(true, Some("R"), Some("F"))),
        ),
        (
            vec!["--run", "F", "--runner=R"],
            Ok(brief(true, Some("R"), Some("F"))),
        ),
        (
            vec!["--runner=R", "b.md"],
            Ok(brief(false, Some("R"), Some("b.md"))),
        ),
        (
            vec!["b.md", "--runner", "R"],
            Ok(brief(false, Some("R"), Some("b.md"))),
        ),
        (vec!["--runner="], Ok(brief(false, Some(""), None))),
        // The last runner wins.
        (
            vec!["--runner", "a", "--runner=b"],
            Ok(brief(false, Some("b"), None)),
        ),
        (vec!["--run"], refused("--run requires a brief file")),
        (vec!["--run", ""], refused("--run requires a brief file")),
        (vec!["--runner"], refused("--runner requires a runner name")),
        (
            vec!["--runner", ""],
            refused("--runner requires a runner name"),
        ),
        (
            vec!["--bogus"],
            Err((1, format!("Unknown option: --bogus\n{BRIEF_USAGE}"))),
        ),
        (
            vec!["--"],
            Err((1, format!("Unknown option: --\n{BRIEF_USAGE}"))),
        ),
        (vec!["-x"], Ok(brief(false, None, Some("-x")))),
        (
            vec!["a.md", "b.md"],
            Err((1, "Unexpected extra argument: b.md\n".to_owned())),
        ),
        (
            vec!["--run", "F", "b.md"],
            Err((1, "Unexpected extra argument: b.md\n".to_owned())),
        ),
        // `--run` overwrites a positional; an empty positional stays unset.
        (vec!["a.md", "--run", "F"], Ok(brief(true, None, Some("F")))),
        (vec!["", "b.md"], Ok(brief(false, None, Some("b.md")))),
        (vec!["-h"], Ok(brief_help())),
        (vec!["--help"], Ok(brief_help())),
        (vec!["--runner", "R", "-h", "--bogus"], Ok(brief_help())),
        (
            vec!["--bogus", "-h"],
            Err((1, format!("Unknown option: --bogus\n{BRIEF_USAGE}"))),
        ),
    ];
    for (input, want) in rows {
        assert_eq!(parse_legacy_brief(&os_args(&input)), want, "{input:?}");
    }
}

/// bash passes a brief's bytes through: a non-UTF-8 `--run` value or
/// positional is kept as given; any other non-UTF-8 word is read lossily.
#[test]
fn parse_legacy_brief_non_utf8() {
    let name = non_utf8_name();
    let run = parse_legacy_brief(&[OsString::from("--run"), name.clone()]).unwrap();
    assert!(run.run);
    assert_eq!(run.brief.as_deref(), Some(name.as_os_str()));
    let positional = parse_legacy_brief(std::slice::from_ref(&name)).unwrap();
    assert!(!positional.run);
    assert_eq!(positional.brief.as_deref(), Some(name.as_os_str()));
    let mut extra = OsString::from("--x");
    extra.push(&name);
    assert_eq!(
        parse_legacy_brief(&[extra]),
        Err((1, format!("Unknown option: --xa\u{FFFD}.md\n{BRIEF_USAGE}")))
    );
}

/// A non-UTF-8 brief argument reaches core (here: not found, named as
/// typed, status 1) instead of the framework's usage error (status 2), on
/// the native command and through the shim.
#[test]
fn non_utf8_brief_argument_reaches_core() {
    let s = picker("default_runner=alpha\n");
    s.put("home/.config/ai-utils/config", "default_runner=alpha\n");
    s.put("home/.config/ai-utils/providers/alpha.sh", &noop_provider());
    let ai = Path::new(env!("CARGO_BIN_EXE_ai"));
    let name = non_utf8_name();
    let mut want = b"Brief file not found: ".to_vec();
    want.extend_from_slice(name.as_bytes());
    want.push(b'\n');
    let cmds: [(&str, Command); 4] = [
        ("native --run", {
            let mut c = s.command(ai, &["brief:decompose", "--run"]);
            c.arg(&name);
            c
        }),
        ("native positional", {
            let mut c = s.command(ai, &["brief:decompose"]);
            c.arg(&name);
            c
        }),
        ("shim --run", {
            let mut c = s.script("ai-brief", &["--run"]);
            c.arg(&name);
            c
        }),
        ("shim positional", {
            let mut c = s.script("ai-brief", &[]);
            c.arg(&name);
            c
        }),
    ];
    for (label, mut cmd) in cmds {
        let out = output(&mut cmd);
        assert_eq!(out.status.code(), Some(1), "{label}: {out:?}");
        assert_eq!(out.stderr, want, "{label}");
    }
    assert_eq!(s.tmux_capture(), "");
}

/// A brief whose name is not UTF-8, auto-picked into `run/`, decomposes
/// through what the launch starts (`brief:decompose --run` and the shim's
/// `--run`) instead of being stranded there. Linux only: macOS file
/// systems refuse such a name.
#[cfg(target_os = "linux")]
#[test]
fn non_utf8_brief_run_decomposes() {
    let name = non_utf8_name();
    let ai = Path::new(env!("CARGO_BIN_EXE_ai"));
    let native = Scratch::bare("");
    native.put("home/.config/ai-utils/config", CRITERIA_CONFIG);
    let shim = Scratch::new(&["ai-brief"], CRITERIA_CONFIG);
    let runs = [
        (&native, "home/.config/ai-utils/providers", true),
        (&shim, "app/providers", false),
    ];
    for (s, providers, is_native) in runs {
        let example = criteria_tree(s, providers, &draft("- `test -f report.md` succeeds"), "");
        let file = s.tasks().join("run").join(&name);
        fs::rename(&example, &file).unwrap();
        let mut cmd = if is_native {
            s.command(ai, &["brief:decompose", "--run"])
        } else {
            s.script("ai-brief", &["--run"])
        };
        cmd.arg(&file).args(["--runner", "fake"]);
        let out = output(with_fixtures(s, &mut cmd));
        assert_eq!(out.status.code(), Some(0), "native={is_native}: {out:?}");
        let tasks = s.tasks();
        assert_eq!(
            md_in(&tasks.join("backlog-for-review")),
            vec![NAME.to_owned()]
        );
        assert!(tasks.join("briefs/done").join(&name).is_file());
        assert!(!file.exists());
    }
}

/// One row per branch of bash `ai-briefs`'s loop (l.25–48).
#[test]
fn parse_legacy_briefs_cases() {
    type Parsed = Result<LegacyBriefs, (u8, String)>;
    let ok = |r: Option<&str>| {
        Ok(LegacyBriefs {
            runner: r.map(str::to_owned),
            help: false,
        })
    };
    let help = Ok(LegacyBriefs {
        runner: None,
        help: true,
    });
    let unknown = |a: &str| {
        Err((
            1,
            format!("Unknown argument: {a}\nUsage: ai-briefs [--runner NAME]\n"),
        ))
    };
    let rows: Vec<(Vec<&str>, Parsed)> = vec![
        (vec![], ok(None)),
        (vec!["--runner", "R"], ok(Some("R"))),
        (vec!["--runner=R"], ok(Some("R"))),
        (vec!["--runner="], ok(Some(""))),
        (
            vec!["--runner"],
            Err((
                1,
                "ai-briefs: 2: --runner requires a runner name\n".to_owned(),
            )),
        ),
        (vec!["-h"], help.clone()),
        (vec!["--help"], help.clone()),
        (vec!["x"], unknown("x")),
        (vec!["--bogus"], unknown("--bogus")),
        (vec!["--runner", "R", "x"], unknown("x")),
    ];
    for (input, want) in rows {
        assert_eq!(parse_legacy_briefs(&args(&input)), want, "{input:?}");
    }
    assert_eq!(
        BRIEFS_USAGE,
        "Usage: ai-briefs [--runner NAME]\n\n\
         Decomposes every .md brief in $TASKS_DIR/briefs/, one tmux session each.\n\
         Output goes to backlog-for-review/ for human review. Never to inbox/.\n"
    );
}

/// The layout of bash's `test_task_picker.py`: providers `alpha` (the
/// default) and `beta`, both no-ops, and both shims.
fn picker(config: &str) -> Scratch {
    let s = Scratch::new(&["ai-brief", "ai-briefs"], config);
    s.put("app/providers/alpha.sh", &noop_provider());
    s.put("app/providers/beta.sh", &noop_provider());
    s
}

/// The launch claims the brief into `run/`, starts bash's tmux line, and
/// prints bash's four lines.
#[test]
fn shim_launch_tmux_line() {
    let s = picker("default_runner=alpha\n");
    s.put("tasks/briefs/plan.md", "# plan\n");
    let out = output(&mut s.script("ai-brief", &["--runner", "beta"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!s.tasks().join("briefs/plan.md").exists());
    assert!(s.tasks().join("run/plan.md").is_file());
    let launched = s.tmux_capture();
    assert!(launched.contains("ai-brief-beta-plan"), "{launched}");
    assert!(launched.contains("--runner beta"), "{launched}");
    assert!(launched.contains("TASKS_DIR="), "{launched}");
    assert!(
        launched.contains(&format!(
            " {} --run ",
            s.script_dir().join("ai-brief").display()
        )),
        "the shim's directory gives SELF_BIN: {launched}"
    );
    let tasks = s.tasks();
    assert_eq!(
        text(&out.stdout),
        format!(
            "Decomposing 'plan' in tmux session 'ai-brief-beta-plan' (runner: beta).\n\
             Tasks will be stamped: ## Runner beta\n\
             Monitor : tmux attach -t ai-brief-beta-plan\n\
             Result  : {r}/ (review it, then move what you want into {i}/)\n",
            r = tasks.join("backlog-for-review").display(),
            i = tasks.join("inbox").display(),
        )
    );
    assert_eq!(text(&out.stderr), "");
}

/// The session check asks tmux for the exact name (`=<session>`); a live
/// session of that exact name refuses the launch and leaves the brief.
#[test]
fn shim_session_check_exact() {
    let s = picker("default_runner=alpha\n");
    s.put("tasks/briefs/plan.md", "# plan\n");
    // Only the prefix-matching form is live: not this brief's session.
    let out = output(
        s.script("ai-brief", &["--runner", "beta"])
            .env("ACTIVE_SESSION", "ai-brief-beta-plan"),
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        s.tmux_capture()
            .starts_with("has-session\n-t\n=ai-brief-beta-plan\n--\n"),
        "{}",
        s.tmux_capture()
    );

    fs::rename(
        s.tasks().join("run/plan.md"),
        s.tasks().join("briefs/plan.md"),
    )
    .unwrap();
    let out = output(
        s.script("ai-brief", &["--runner", "beta"])
            .env("ACTIVE_SESSION", "=ai-brief-beta-plan"),
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        text(&out.stdout),
        "Session 'ai-brief-beta-plan' already running. Attach: tmux attach -t ai-brief-beta-plan\n"
    );
    assert!(s.tasks().join("briefs/plan.md").is_file());
}

/// A missing brief is named as typed, relative to the cwd, in both modes.
#[test]
fn shim_brief_not_found_as_typed() {
    let s = picker("default_runner=alpha\n");
    for argv in [
        vec!["--runner", "beta", "nope/b.md"],
        vec!["--run", "nope/b.md", "--runner", "beta"],
    ] {
        let out = output(&mut s.script("ai-brief", &argv));
        assert_eq!(out.status.code(), Some(1), "{argv:?}: {out:?}");
        assert_eq!(
            text(&out.stderr),
            "Brief file not found: nope/b.md\n",
            "{argv:?}"
        );
        assert_eq!(text(&out.stdout), "", "{argv:?}");
    }
    assert_eq!(s.tmux_capture(), "");
}

/// `test_brief_criteria.py`'s draft file `2026-09-20_report.md`.
const NAME: &str = "2026-09-20_report.md";

fn draft(criterion: &str) -> String {
    format!(
        "===TASK_FILE_BEGIN: {NAME}===\n## Project\ndemo\n\
         ## Tasks\n1. Write report.md.\n## Acceptance Criteria\n\
         {criterion}\n===TASK_FILE_END===\n"
    )
}

/// `test_brief_criteria.py`'s fake provider: call `n` answers with
/// `$FIXTURES/draft-<n>` and records its prompt.
const FAKE: &str = r#"
ai_run() {
    local n=0
    [ ! -f "$CALLS" ] || n=$(cat "$CALLS")
    n=$((n + 1)); printf '%s' "$n" > "$CALLS"
    printf '%s' "$1" > "$FIXTURES/prompt-$n"
    cp "$FIXTURES/draft-$n" "$5"
    : > "$6"
    if [ "$n" = 2 ]; then
        [ "${REPAIR_AUTH:-0}" = 0 ] || echo AUTH_FAILURE > "$6"
        return "${REPAIR_EXIT:-0}"
    fi
}
ai_json_text() { cat "$1"; }
ai_usage_table() { :; }
ai_is_auth_failure() { grep -q AUTH_FAILURE "$1"; }
ai_model_alias() { printf '%s' "$1"; }
ai_preamble_extra() { :; }
"#;

const CRITERIA_CONFIG: &str = "default_runner=fake\nbrief_timeout_min=1\n";

/// `setUp` of `test_brief_criteria.py`, with the provider in `providers`
/// (relative to the scratch root) and the drafts written.
fn criteria_tree(s: &Scratch, providers: &str, original: &str, repaired: &str) -> PathBuf {
    s.put(&format!("{providers}/fake.sh"), FAKE);
    s.exe("stub/notify-send", "#!/bin/sh\nexit 0\n");
    s.put(
        "tasks/run/example.md",
        "## Project\ndemo\n## Tasks\nWrite a report.\n",
    );
    s.put("draft-1", original);
    s.put("draft-2", repaired);
    s.tasks().join("run/example.md")
}

fn with_fixtures<'a>(s: &Scratch, cmd: &'a mut Command) -> &'a mut Command {
    cmd.env("CALLS", s.path("calls")).env("FIXTURES", s.root())
}

fn md_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|rd| {
            rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".md"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// `assert_rejected`, and the accepted case, of `test_brief_criteria.py`
/// through the shim: a draft (and its repair) holding a git working-tree
/// assertion publishes nothing and restores the brief; a valid draft
/// publishes one stamped task.
#[test]
fn shim_run_rejects_draft_like_brief_criteria() {
    let bad = draft("- `git diff -- src/ | wc -l` returns 0");
    let s = Scratch::new(&["ai-brief"], CRITERIA_CONFIG);
    let file = criteria_tree(&s, "app/providers", &bad, &bad);
    let out = output(with_fixtures(
        &s,
        &mut s.script("ai-brief", &["--run", file.to_str().unwrap()]),
    ));
    assert_ne!(out.status.code(), Some(0), "{out:?}");
    let tasks = s.tasks();
    assert!(tasks.join("briefs/example.md").exists(), "{out:?}");
    assert!(md_in(&tasks.join("backlog-for-review")).is_empty());
    let raws: Vec<_> = fs::read_dir(tasks.join("run"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".raw")
        })
        .collect();
    assert!(!raws.is_empty(), "no .raw: {out:?}");
    assert!(!tasks.join("inbox").exists());
    assert_eq!(fs::read_to_string(s.path("calls")).unwrap(), "2");

    let ok = accepted_shim();
    assert_eq!(ok.0.status.code(), Some(0), "{:?}", ok.0);
}

/// The accepted case through the shim: its output and scratch (kept alive).
fn accepted_shim() -> (Output, Scratch) {
    let s = Scratch::new(&["ai-brief"], CRITERIA_CONFIG);
    let file = criteria_tree(
        &s,
        "app/providers",
        &draft("- `test -f report.md` succeeds"),
        "",
    );
    let out = output(with_fixtures(
        &s,
        &mut s.script("ai-brief", &["--run", file.to_str().unwrap()]),
    ));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_accepted(&s);
    (out, s)
}

fn assert_accepted(s: &Scratch) {
    let tasks = s.tasks();
    assert_eq!(
        md_in(&tasks.join("backlog-for-review")),
        vec![NAME.to_owned()]
    );
    let task = fs::read_to_string(tasks.join("backlog-for-review").join(NAME)).unwrap();
    assert!(task.contains("## Runner\nfake"), "{task}");
    assert!(tasks.join("briefs/done/example.md").is_file());
    assert!(!tasks.join("inbox").exists());
    assert_eq!(fs::read_to_string(s.path("calls")).unwrap(), "1");
}

/// The tree under `tasks/`, the scratch root masked.
fn masked_tree(s: &Scratch) -> String {
    mask(s, &listing(&s.tasks()))
}

/// `t` with the scratch root (canonical, then as given) replaced by
/// `<ROOT>`.
fn mask(s: &Scratch, t: &str) -> String {
    let canon = fs::canonicalize(s.root()).unwrap();
    t.replace(&canon.display().to_string(), "<ROOT>")
        .replace(&s.root().display().to_string(), "<ROOT>")
}

/// `brief:decompose --run` publishes what the shim's `--run` publishes.
#[test]
fn native_decompose_run() {
    let s = Scratch::bare("");
    s.put("home/.config/ai-utils/config", CRITERIA_CONFIG);
    let file = criteria_tree(
        &s,
        "home/.config/ai-utils/providers",
        &draft("- `test -f report.md` succeeds"),
        "",
    );
    let ai = Path::new(env!("CARGO_BIN_EXE_ai"));
    let out = output(with_fixtures(
        &s,
        &mut s.command(
            ai,
            &[
                "brief:decompose",
                "--run",
                file.to_str().unwrap(),
                "--runner",
                "fake",
            ],
        ),
    ));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_accepted(&s);
    let (_, shim) = accepted_shim();
    assert_eq!(masked_tree(&s), masked_tree(&shim));
}

// ── The native fan-out, detached (R1) ──────────────────────────────────

/// The tools the detached run reaches through `PATH`; never `tmux`.
const TOOLS: [&str; 26] = [
    "bash", "sh", "env", "cat", "printf", "echo", "timeout", "git", "rm", "mkdir", "mv", "cp",
    "sleep", "date", "awk", "sed", "grep", "tr", "head", "tail", "wc", "mktemp", "dirname",
    "basename", "realpath", "flock",
];

/// `bin`, a link to the first executable of each of [`TOOLS`] on `path`.
fn curated_bin(bin: &Path, path: &OsStr) {
    fs::create_dir_all(bin).unwrap();
    for tool in TOOLS {
        let found = std::env::split_paths(path).map(|d| d.join(tool)).find(|p| {
            fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        });
        if let Some(target) = found {
            symlink(target, bin.join(tool)).unwrap();
        }
    }
}

/// The pid in `Decomposing '<n>' (pid <pid>, runner: <r>).`.
fn announced_pid(stdout: &str) -> Option<i32> {
    let rest = stdout.split("(pid ").nth(1)?;
    rest.split(',').next()?.parse().ok()
}

/// Some process is left in process group `pgid`.
fn group_alive(pgid: i32) -> bool {
    Pid::from_raw(pgid).is_some_and(|p| {
        rustix::process::test_kill_process_group(p).is_ok() && {
            // On Linux an unreaped zombie leader still answers; look at its
            // state.
            let stat = fs::read_to_string(format!("/proc/{pgid}/stat")).unwrap_or_default();
            let zombie_leader = stat
                .rsplit_once(") ")
                .is_some_and(|(_, r)| r.starts_with('Z'));
            !(zombie_leader && test_kill_process(p).is_ok() && only_leader(pgid))
        }
    })
}

/// On Linux, whether the zombie leader is the group's only member.
fn only_leader(pgid: i32) -> bool {
    let Ok(rd) = fs::read_dir("/proc") else {
        return true;
    };
    !rd.filter_map(Result::ok).any(|e| {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<i32>().ok()) else {
            return false;
        };
        if pid == pgid {
            return false;
        }
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        stat.rsplit_once(") ")
            .and_then(|(_, r)| r.split(' ').nth(2))
            .and_then(|g| g.parse::<i32>().ok())
            == Some(pgid)
    })
}

/// The detached run's session (its pid is its pgid, `setsid`), let go by
/// creating `release`, then waited for; killed when dropped if any of it
/// is still alive. Declared after the scratch, so it drops first.
struct Reaper {
    pgid: i32,
    release: PathBuf,
}

impl Reaper {
    fn settle(&self) -> bool {
        let _ = fs::write(&self.release, "");
        let deadline = Instant::now() + Duration::from_secs(20);
        while group_alive(self.pgid) {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        if self.settle() {
            return;
        }
        if let Some(p) = Pid::from_raw(self.pgid) {
            let _ = kill_process_group(p, Signal::KILL);
        }
    }
}

/// `brief:decompose --all` with no `tmux` on `PATH`: the brief is claimed
/// into `run/` and a detached `brief:decompose --run` is started, named by
/// its pid. The provider `beta` is a scratch stub that waits for the test
/// to let it go, so the claim is seen before the run can archive it.
#[test]
fn native_decompose_all_setsid() {
    let s = Scratch::bare("");
    let release = s.path("release");
    s.put(
        "home/.config/ai-utils/config",
        "default_runner=alpha\nbrief_timeout_min=1\n",
    );
    s.put(
        "home/.config/ai-utils/providers/beta.sh",
        &format!(
            "ai_run() {{ i=0; while [ ! -f '{rel}' ] && [ $i -lt 200 ]; do sleep 0.1; i=$((i+1)); done; \
             : > \"$5\"; : > \"$6\"; }}\n\
             ai_json_text() {{ cat \"$1\"; }}\n\
             ai_usage_table() {{ :; }}\n\
             ai_is_auth_failure() {{ return 1; }}\n\
             ai_model_alias() {{ printf '%s' \"$1\"; }}\n\
             ai_preamble_extra() {{ :; }}\n",
            rel = release.display()
        ),
    );
    s.put("tasks/briefs/plan.md", "# plan\n");
    s.put("tasks/cron.log", "");
    curated_bin(
        &s.path("bin"),
        &std::env::var_os("PATH").unwrap_or_default(),
    );
    assert!(!s.path("bin/tmux").exists());

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ai"));
    cmd.args(["brief:decompose", "--all", "--runner", "beta"])
        .env_clear()
        .env("HOME", s.path("home"))
        .env("TASKS_DIR", s.tasks())
        .env("TZ", "UTC")
        .env("PATH", s.path("bin"))
        .current_dir(s.path("home"))
        .stdin(Stdio::null());
    let out = output(&mut cmd);
    let stdout = text(&out.stdout);
    let pid = announced_pid(&stdout).unwrap_or_else(|| panic!("no pid: {out:?}"));
    let _reaper = Reaper { pgid: pid, release };
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(stdout.starts_with("Decomposing 'plan' (pid "), "{stdout}");
    assert!(stdout.contains(", runner: beta).\n"), "{stdout}");
    assert!(
        stdout.contains("\n1 brief(s) launched in parallel.\n"),
        "{stdout}"
    );
    assert!(!stdout.contains("tmux"), "{stdout}");
    assert!(!s.tasks().join("briefs/plan.md").exists());
    assert!(s.tasks().join("run/plan.md").is_file());
    // Not a pass condition (R1): `_reaper` lets the run go and takes it
    // down when the test ends, whichever way it ends.
}

// ── Differentials against bash (AIU_BASHREF=1) ────────────────────────

/// One run's observable result, roots masked.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    status: Option<i32>,
    stdout: String,
    stderr: String,
    tree: String,
    tmux: String,
}

/// The bash D10 line (`<script>: line N: 2: <msg>` against the shim's
/// `<script>: 2: <msg>`), masked.
fn mask_d10(t: &str) -> String {
    t.lines()
        .map(|l| {
            if l.ends_with(": 2: --runner requires a runner name") {
                "<D10>"
            } else {
                l
            }
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

/// `script args` on bash's tree and on the shims' tree, each set up by
/// `setup`, with `env` added; what each showed.
fn both(
    config: &str,
    setup: &dyn Fn(&Scratch),
    script: &str,
    argv: &[&str],
    env: &[(&str, &str)],
) -> (Seen, Seen) {
    let run = |s: Scratch| {
        s.put("app/providers/alpha.sh", &noop_provider());
        s.put("app/providers/beta.sh", &noop_provider());
        setup(&s);
        let mut cmd = s.script(script, argv);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = output(&mut cmd);
        Seen {
            status: out.status.code(),
            stdout: mask(&s, &text(&out.stdout)),
            stderr: mask_d10(&mask(&s, &text(&out.stderr))),
            tree: masked_tree(&s),
            tmux: mask(&s, &s.tmux_capture()),
        }
    };
    let bash = Scratch::bare(config);
    bash.install_bash(&["ai-brief", "ai-briefs"]);
    let shim = Scratch::new(&["ai-brief", "ai-briefs"], config);
    (run(bash), run(shim))
}

fn assert_same(label: &str, (bash, shim): (Seen, Seen)) {
    assert_eq!(shim, bash, "{label}: shim (left) against bash (right)");
}

fn two_briefs(s: &Scratch) {
    s.put("tasks/briefs/a.md", "# a\n");
    s.put("tasks/briefs/b.md", "# b\n\n## Runner\nbeta\n");
}

#[test]
fn briefs_shim_matches_bash() {
    if !bashref() {
        eprintln!("skipped: AIU_BASHREF unset");
        return;
    }
    let cfg = "default_runner=alpha\n";
    let none = |_: &Scratch| {};
    assert_same("empty queue", both(cfg, &none, "ai-briefs", &[], &[]));
    assert_same("two briefs", both(cfg, &two_briefs, "ai-briefs", &[], &[]));
    assert_same(
        "two briefs, --runner beta",
        both(cfg, &two_briefs, "ai-briefs", &["--runner", "beta"], &[]),
    );
    assert_same(
        "--runner= with two briefs",
        both(cfg, &two_briefs, "ai-briefs", &["--runner="], &[]),
    );
    let not_exec = |s: &Scratch| {
        two_briefs(s);
        fs::set_permissions(s.path("app/ai-brief"), fs::Permissions::from_mode(0o644)).unwrap();
    };
    assert_same(
        "ai-brief not executable",
        both(cfg, &not_exec, "ai-briefs", &[], &[]),
    );
    assert_same("-h", both(cfg, &none, "ai-briefs", &["-h"], &[]));
    assert_same("unknown", both(cfg, &none, "ai-briefs", &["x"], &[]));
    let one_live = |s: &Scratch| two_briefs(s);
    assert_same(
        "one session live",
        both(
            cfg,
            &one_live,
            "ai-briefs",
            &[],
            &[("ACTIVE_SESSION", "=ai-brief-alpha-a")],
        ),
    );
}

#[test]
fn brief_shim_matches_bash() {
    if !bashref() {
        eprintln!("skipped: AIU_BASHREF unset");
        return;
    }
    let cfg = "default_runner=alpha\n";
    let none = |_: &Scratch| {};
    let plan = |s: &Scratch| s.put("tasks/briefs/plan.md", "# plan\n");
    let cooldown = |s: &Scratch| {
        plan(s);
        s.put("tasks/.auth-cooldown-alpha", "");
    };
    assert_same("no runner", both("", &plan, "ai-brief", &[], &[]));
    assert_same(
        "unknown runner",
        both(cfg, &plan, "ai-brief", &["--runner", "nope"], &[]),
    );
    assert_same(
        "cooldown, no brief named",
        both(cfg, &cooldown, "ai-brief", &[], &[]),
    );
    assert_same(
        "cooldown, brief named",
        both(
            cfg,
            &cooldown,
            "ai-brief",
            &["../tasks/briefs/plan.md"],
            &[],
        ),
    );
    assert_same("no brief", both(cfg, &none, "ai-brief", &[], &[]));
    assert_same(
        "live session",
        both(
            cfg,
            &plan,
            "ai-brief",
            &[],
            &[("ACTIVE_SESSION", "=ai-brief-alpha-plan")],
        ),
    );
    assert_same("launch", both(cfg, &plan, "ai-brief", &[], &[]));
    assert_same(
        "launch, --runner=beta, named",
        both(
            cfg,
            &plan,
            "ai-brief",
            &["../tasks/briefs/plan.md", "--runner=beta"],
            &[],
        ),
    );
    assert_same(
        "not found",
        both(cfg, &plan, "ai-brief", &["nope/b.md"], &[]),
    );
    assert_same("--bogus", both(cfg, &none, "ai-brief", &["--bogus"], &[]));
    assert_same(
        "extra argument",
        both(cfg, &none, "ai-brief", &["a.md", "b.md"], &[]),
    );
    assert_same("-h", both(cfg, &none, "ai-brief", &["-h"], &[]));
    let out = output(&mut picker(cfg).script("ai-brief", &["-h"]));
    assert_eq!(text(&out.stdout), BRIEF_USAGE);
}
