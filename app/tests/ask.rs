//! `legacy:ai-ask` (through its shim) and `agent:ask`.
//!
//! Every run has a scratch `HOME` and `TASKS_DIR`. The shim is the one-line
//! `shims/ai-ask`, copied to a scratch directory beside a `config`;
//! the built `ai` is found on `PATH`. Under `AIU_BASHREF=1`, a copy of
//! `reference/ai-utils/ai-ask` and `lib.sh` runs on the same tree and every
//! row is compared with it as bytes (status, stdout, stderr).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use ai_app::console::ask::{LegacyAsk, parse_legacy_ask};
use ai_core::ask::USAGE;

/// The committed shim, so these tests cannot drift from it.
const SHIM: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../shims/ai-ask"));

fn bashref() -> bool {
    std::env::var("AIU_BASHREF").is_ok_and(|v| v == "1")
}

fn unknown(opt: &str) -> String {
    format!("ai-ask: unknown option '{opt}'\n{USAGE}")
}

fn no_question(agent: &str) -> String {
    format!("ai-ask: no question for '{agent}'\n{USAGE}")
}

const NO_RUNNER: &str = "ai-ask: no ask_runner or default_runner in config\n";

/// A scratch tree: `home/`, `tasks/scheduled/`, the agents root `agents/`
/// (agents `mail` and `idle`), the shim in `shim/` and, for the bash side,
/// `bash/ai-ask` beside `lib.sh`. Both directories hold the same `config`.
struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    fn new() -> Scratch {
        let s = Scratch {
            dir: tempfile::tempdir().unwrap(),
        };
        for d in ["home", "tasks/scheduled", "agents", "shim", "bash"] {
            fs::create_dir_all(s.path(d)).unwrap();
        }
        let cfg = format!("agents_root={}\n", s.path("agents").display());
        s.put("shim/config", &cfg);
        s.put("bash/config", &cfg);
        s.put("shim/ai-ask", SHIM);
        fs::set_permissions(s.path("shim/ai-ask"), fs::Permissions::from_mode(0o755)).unwrap();
        let reference = Path::new(env!("CARGO_MANIFEST_DIR")).join("../reference/ai-utils");
        fs::copy(reference.join("ai-ask"), s.path("bash/ai-ask")).unwrap();
        fs::copy(reference.join("lib.sh"), s.path("bash/lib.sh")).unwrap();
        s.put(
            "agents/mail/AGENT.md",
            "# Mail\n\n## Domain: Synthetic inbox triage\n",
        );
        s.put(
            "agents/mail/routines/inbound.md",
            "## Kind: monitor\nWatch.\n",
        );
        s.put(
            "agents/mail/routines/weekly.md",
            "## Kind: monitor\nSum up.\n",
        );
        s.put("tasks/scheduled/inbound.md", "## Kind: monitor\nWatch.\n");
        s.put("agents/idle/AGENT.md", "No domain here.\n");
        s
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// `script` with the scratch environment: `HOME`, `TASKS_DIR`, `TZ`,
    /// and `PATH` with the built `ai` first. The cwd is the scratch home.
    fn command(&self, script: &Path, args: &[&str]) -> Command {
        let bin = Path::new(env!("CARGO_BIN_EXE_ai")).parent().unwrap();
        let mut path = bin.as_os_str().to_owned();
        if let Some(p) = std::env::var_os("PATH") {
            path.push(":");
            path.push(p);
        }
        let mut cmd = Command::new(script);
        cmd.args(args)
            .env_clear()
            .env("HOME", self.path("home"))
            .env("TASKS_DIR", self.path("tasks"))
            .env("TZ", "UTC")
            .env("PATH", path)
            .current_dir(self.path("home"))
            .stdin(Stdio::null());
        cmd
    }

    fn shim(&self, args: &[&str]) -> Command {
        self.command(&self.path("shim/ai-ask"), args)
    }

    fn bash(&self, args: &[&str]) -> Command {
        self.command(&self.path("bash/ai-ask"), args)
    }

    /// The listing bash prints for this tree (`printf '  %-22s …'`).
    fn listing(&self) -> String {
        "  idle                   0 routine(s), 0 published  \n  \
         mail                   2 routine(s), 1 published  Synthetic inbox triage\n\n\
         Ask one with: ai-ask AGENT \"your question\"\n"
            .to_owned()
    }
}

const ETXTBSY: i32 = 26;

/// `cmd.output()`, retried on ETXTBSY (a parallel test may hold a freshly
/// written shim open across its fork).
fn output(cmd: &mut Command) -> Output {
    for _ in 0..50 {
        match cmd.output() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            r => return r.expect("run"),
        }
    }
    panic!("ETXTBSY 50 times");
}

fn spawn(cmd: &mut Command) -> Child {
    for _ in 0..50 {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            r => return r.expect("spawn"),
        }
    }
    panic!("ETXTBSY 50 times");
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn ask(agent: Option<&str>, question: &str, context_only: bool) -> LegacyAsk {
    LegacyAsk {
        agent: agent.map(str::to_owned),
        question: question.to_owned(),
        context_only,
        help: false,
    }
}

fn help() -> LegacyAsk {
    LegacyAsk {
        agent: None,
        question: String::new(),
        context_only: false,
        help: true,
    }
}

/// Each row read from the loop in `reference/ai-utils/ai-ask`:
/// `--context` sets a flag; `-h|--help` stops with the usage; `--` joins
/// the rest as `$*` and stops; any other `-*` is refused with status 2;
/// a word fills `AGENT` while it is empty, else joins `QUESTION` as
/// `${QUESTION:+$QUESTION }$1`.
#[test]
fn legacy_ask_args() {
    type Parsed = Result<LegacyAsk, (u8, String)>;
    let rows: Vec<(&[&str], Parsed)> = vec![
        (&[], Ok(ask(None, "", false))),
        (&["mail"], Ok(ask(Some("mail"), "", false))),
        (&["mail", "--context"], Ok(ask(Some("mail"), "", true))),
        (&["--context", "mail"], Ok(ask(Some("mail"), "", true))),
        (&["mail", "a", "b"], Ok(ask(Some("mail"), "a b", false))),
        (
            &["mail", "--", "--context"],
            Ok(ask(Some("mail"), "--context", false)),
        ),
        (
            &["mail", "a", "--", "-x", "y"],
            Ok(ask(Some("mail"), "a -x y", false)),
        ),
        // `--` with nothing after it still adds the separator.
        (&["mail", "a", "--"], Ok(ask(Some("mail"), "a ", false))),
        // `--` before any word: the words are the question, no agent.
        (&["--", "mail", "hi"], Ok(ask(None, "mail hi", false))),
        // An empty word leaves an empty QUESTION empty, but not a set one.
        (&["mail", "", ""], Ok(ask(Some("mail"), "", false))),
        (&["mail", "a", ""], Ok(ask(Some("mail"), "a ", false))),
        // An empty word leaves AGENT empty: the next word fills it.
        (&["", "mail", "hi"], Ok(ask(Some("mail"), "hi", false))),
        (&["-h"], Ok(help())),
        (&["--help"], Ok(help())),
        (&["mail", "a", "-h", "--bogus"], Ok(help())),
        (&["mail", "-n", "5"], Err((2, unknown("-n")))),
        (&["--bogus"], Err((2, unknown("--bogus")))),
        (&["--bogus", "-h"], Err((2, unknown("--bogus")))),
        (&["mail", "-"], Err((2, unknown("-")))),
    ];
    for (argv, want) in rows {
        let args: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
        assert_eq!(parse_legacy_ask(&args), want, "argv {argv:?}");
    }
}

/// The rows of `legacy_ask_args`, through the shim and the binary: every
/// argument arrives as the shim passed it, and each ends as bash would.
#[test]
fn legacy_ask_rows_through_shim() {
    let s = Scratch::new();
    let context_head = "=== CHARTER (mail) ===\n# Mail\n";
    let rows: Vec<(&[&str], i32, &str, String)> = vec![
        (&[], 0, "", String::new()),
        (&["mail"], 2, "", no_question("mail")),
        (&["mail", "--context"], 0, context_head, String::new()),
        (&["mail", "a", "b"], 1, "", NO_RUNNER.to_owned()),
        (&["mail", "--", "--context"], 1, "", NO_RUNNER.to_owned()),
        (&["mail", "", ""], 2, "", no_question("mail")),
        (&["-h"], 0, USAGE, String::new()),
        (&["--help"], 0, USAGE, String::new()),
        (&["mail", "-n", "5"], 2, "", unknown("-n")),
        (&["--bogus"], 2, "", unknown("--bogus")),
    ];
    for (argv, status, stdout_head, stderr) in rows {
        let out = output(&mut s.shim(argv));
        let stdout = text(&out.stdout);
        assert_eq!(out.status.code(), Some(status), "argv {argv:?}: {out:?}");
        assert_eq!(text(&out.stderr), stderr, "argv {argv:?}");
        if argv.is_empty() {
            assert_eq!(stdout, s.listing());
        } else if stdout_head == USAGE || stdout_head.is_empty() {
            assert_eq!(stdout, stdout_head, "argv {argv:?}");
        } else {
            assert!(stdout.starts_with(stdout_head), "argv {argv:?}: {stdout}");
        }
    }
}

/// Differential: the same rows (and the parser's edge rows), bash
/// `ai-ask` against the shim, compared as bytes.
#[test]
fn legacy_ask_rows_match_bash() {
    if !bashref() {
        eprintln!("skipped: AIU_BASHREF unset");
        return;
    }
    let s = Scratch::new();
    let rows: &[&[&str]] = &[
        &[],
        &["mail"],
        &["mail", "--context"],
        &["--context", "mail"],
        &["mail", "a", "b"],
        &["mail", "--", "--context"],
        &["mail", "a", "--"],
        &["--", "mail", "hi"],
        &["mail", "", ""],
        &["", "mail", "hi"],
        &["-h"],
        &["--help"],
        &["mail", "-n", "5"],
        &["--bogus"],
        &["--bogus", "-h"],
        &["mail", "-"],
        &["nosuch", "hi"],
        &["Mail", "hi"],
    ];
    for argv in rows {
        let rust = output(&mut s.shim(argv));
        let bash = output(&mut s.bash(argv));
        assert_eq!(rust.status.code(), bash.status.code(), "argv {argv:?}");
        assert_eq!(text(&rust.stdout), text(&bash.stdout), "argv {argv:?}");
        assert_eq!(text(&rust.stderr), text(&bash.stderr), "argv {argv:?}");
    }
}

/// Waits up to `limit` for `child`; kills it and returns `None` on timeout.
fn wait_for(child: &mut Child, limit: Duration) -> Option<i32> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if let Some(st) = child.try_wait().unwrap() {
            return st.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// Stdin an open pipe nobody writes to (cron, ssh): the paths bash returns
/// from at once never read it.
#[test]
fn ask_does_not_block_on_open_pipe() {
    let s = Scratch::new();
    let rows: &[(&[&str], i32)] = &[
        (&[], 0),
        (&["mail", "--context"], 0),
        (&["nosuch", "hi"], 2),
    ];
    for (argv, status) in rows {
        let mut child = spawn(
            s.shim(argv)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        );
        let pipe = child.stdin.take().unwrap();
        let code = wait_for(&mut child, Duration::from_secs(5));
        drop(pipe);
        assert_eq!(code, Some(*status), "argv {argv:?}");
    }

    // The control: with no question, the pipe is read, so the run waits
    // for its end, and ends when the writer closes it.
    let mut child = spawn(
        s.shim(&["mail"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let pipe = child.stdin.take().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        child.try_wait().unwrap().is_none(),
        "`mail` with no question did not wait for stdin"
    );
    drop(pipe);
    assert_eq!(wait_for(&mut child, Duration::from_secs(5)), Some(2));
}

/// The agent list, through the shim: bash's listing for this tree.
#[test]
fn ask_lists_agents_through_shim() {
    let s = Scratch::new();
    let out = output(&mut s.shim(&[]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(text(&out.stderr), "");
    assert_eq!(text(&out.stdout), s.listing());
    if bashref() {
        let bash = output(&mut s.bash(&[]));
        assert_eq!(text(&bash.stdout), s.listing());
        assert_eq!(text(&bash.stderr), "");
        assert_eq!(bash.status.code(), Some(0));
    }
}

/// The caller's shell does not configure `ai`: with any of these framework
/// variables set, the shim still prints bash's listing, exits 0 and writes
/// nothing on stderr, as bash `ai-ask`, which ignores them all.
#[test]
fn shim_ignores_framework_vars() {
    let s = Scratch::new();
    let mut wrong = Vec::new();
    for (key, value) in [
        ("LOG_LEVEL", "debug"),
        ("LOG_LEVEL", "bogus"),
        ("CACHE_STORE", "file"),
        ("SESSION_LIFETIME", "x"),
        ("APP_DEBUG", "maybe"),
    ] {
        let out = output(s.shim(&[]).env(key, value));
        if out.status.code() != Some(0)
            || !out.stderr.is_empty()
            || text(&out.stdout) != s.listing()
        {
            wrong.push(format!(
                "{key}={value}: status {:?}, stderr {:?}",
                out.status.code(),
                text(&out.stderr)
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Without the shim, `legacy:ai-ask` refuses: it has no script directory.
#[test]
fn legacy_ask_without_shim_refuses() {
    let s = Scratch::new();
    let mut cmd = s.command(
        Path::new(env!("CARGO_BIN_EXE_ai")),
        &["legacy:ai-ask", "--"],
    );
    let out = output(&mut cmd);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        text(&out.stderr),
        "ai: legacy:ai-ask must be run through its shim (AI_SCRIPT_DIR unset)\n"
    );
    assert_eq!(text(&out.stdout), "");
}

/// `agent:ask` reads `~/.config/ai-utils/config`, not the shim's.
#[test]
fn agent_ask_uses_home_config() {
    let s = Scratch::new();
    s.put(
        "home/.config/ai-utils/config",
        &format!("agents_root={}\n", s.path("agents").display()),
    );
    let ai = Path::new(env!("CARGO_BIN_EXE_ai"));

    let out = output(&mut s.command(ai, &["agent:ask"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(text(&out.stderr), "");
    assert_eq!(text(&out.stdout), s.listing());

    let out = output(&mut s.command(ai, &["agent:ask", "mail", "--context"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(text(&out.stdout).starts_with("=== CHARTER (mail) ===\n"));

    let out = output(&mut s.command(ai, &["agent:ask", "mail", "what", "now"]));
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(text(&out.stderr), NO_RUNNER);

    let out = output(&mut s.command(ai, &["agent:ask", "nosuch", "hi"]));
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(
        text(&out.stderr),
        format!(
            "ai-ask: no agent 'nosuch' in {} (run ai-ask to list them)\n",
            s.path("agents").display()
        )
    );
}
