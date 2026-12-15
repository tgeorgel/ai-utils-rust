//! `legacy:ai-task` through its shim: the argument loop, the usage, the
//! launcher and its dry run (tmux stubbed), `--run` graded by a stub
//! `ai-eval` (the Rust twin of bash's `test_propose_launch.sh`), the run
//! guard on SIGHUP/SIGTERM/SIGINT, `--unblock` and `--prune-worktrees`.
//!
//! Every run has a scratch `HOME` and `TASKS_DIR`, and a stub `tmux` first
//! on `PATH`: no test starts a tmux server. The shim is the committed
//! `shims/ai-task`, copied beside a `config` and `providers/`, the layout
//! of bash's `test_task_picker.py`; the built `ai` is found on `PATH`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use ai_app::console::task::{LegacyTask, Mode, TASK_USAGE, parse_legacy_task};

/// The committed shim, so these tests cannot drift from it.
const SHIM: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../shims/ai-task"));

fn bashref() -> bool {
    std::env::var("AIU_BASHREF").is_ok_and(|v| v == "1")
}

/// The six contract functions, each a no-op (`test_task_picker.py`).
fn noop_provider() -> String {
    [
        "ai_run",
        "ai_json_text",
        "ai_usage_table",
        "ai_is_auth_failure",
        "ai_model_alias",
        "ai_preamble_extra",
    ]
    .iter()
    .map(|f| format!("{f}() {{ :; }}\n"))
    .collect()
}

/// `test_task_picker.py`'s tmux: `has-session` is true only for
/// `$ACTIVE_SESSION`; anything else writes its argv, one per line, to
/// `$TMUX_CAPTURE`.
const TMUX: &str = r#"#!/bin/bash
if [ "$1" = has-session ]; then
    [ "$3" = "${ACTIVE_SESSION:-}" ]
else
    printf '%s\n' "$@" > "$TMUX_CAPTURE"
fi
"#;

/// A scratch root: the shim's directory `app/` (shim, `config`,
/// `providers/`), `home/`, `tasks/`, and `stub/` holding the stub `tmux`.
struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    fn new(config: &str) -> Scratch {
        let s = Scratch {
            dir: tempfile::Builder::new()
                .prefix("aiu-legacy-task-")
                .tempdir()
                .unwrap(),
        };
        for d in ["app/providers", "home", "tasks", "stub"] {
            fs::create_dir_all(s.path(d)).unwrap();
        }
        s.put("app/config", config);
        s.exe("app/ai-task", SHIM);
        s.exe("stub/tmux", TMUX);
        s
    }

    /// `config` with the picker's providers `alpha` and `beta`.
    fn picker() -> Scratch {
        let s = Scratch::new("default_runner=alpha\n");
        s.put("app/providers/alpha.sh", &noop_provider());
        s.put("app/providers/beta.sh", &noop_provider());
        s
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    /// `AI_SCRIPT_DIR` as the shim sets it: `app/`, realpath'd.
    fn script_dir(&self) -> PathBuf {
        fs::canonicalize(self.path("app")).unwrap()
    }

    fn tasks(&self) -> PathBuf {
        self.path("tasks")
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn exe(&self, rel: &str, text: &str) {
        self.put(rel, text);
        fs::set_permissions(self.path(rel), fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// `script` with the scratch environment: `HOME`, `TASKS_DIR`, `TZ`,
    /// `TMUX_CAPTURE`, and `PATH` with the stub `tmux`, then the built
    /// `ai`, first. The cwd is the scratch home.
    fn command(&self, script: &Path, args: &[&str]) -> Command {
        let bin = Path::new(env!("CARGO_BIN_EXE_ai")).parent().unwrap();
        let mut path = self.path("stub").into_os_string();
        path.push(":");
        path.push(bin);
        if let Some(p) = std::env::var_os("PATH") {
            path.push(":");
            path.push(p);
        }
        let mut cmd = Command::new(script);
        cmd.args(args)
            .env_clear()
            .env("HOME", self.path("home"))
            .env("TASKS_DIR", self.tasks())
            .env("TZ", "UTC")
            .env("TMUX_CAPTURE", self.path("tmux.txt"))
            .env("PATH", path)
            .current_dir(self.path("home"))
            .stdin(Stdio::null());
        cmd
    }

    fn shim(&self, args: &[&str]) -> Command {
        self.command(&self.path("app/ai-task"), args)
    }
}

const ETXTBSY: i32 = 26;

/// `cmd.output()`, retried on ETXTBSY (a parallel test may hold a freshly
/// written script open across its fork).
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

#[cfg(target_os = "linux")]
fn spawn(cmd: &mut Command) -> std::process::Child {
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

fn task(mode: Mode, runner: Option<&str>, task: Option<&str>, dry_run: bool) -> LegacyTask {
    LegacyTask {
        mode,
        runner: runner.map(str::to_owned),
        task: task.map(str::to_owned),
        dry_run,
    }
}

fn help() -> LegacyTask {
    task(Mode::Help, None, None, false)
}

/// Each row's expected value read from bash's loop (l.38–95).
#[test]
fn legacy_task_args() {
    use Mode::*;
    let unknown = |o: &str| Err((1, format!("Unknown option: {o}\n{TASK_USAGE}")));
    let extra = |a: &str| Err((1, format!("Unexpected extra argument: {a}\n")));
    let refused = |m: &str| Err((1, format!("ai-task: 2: {m}\n")));
    type Parsed = Result<LegacyTask, (u8, String)>;
    let rows: Vec<(Vec<&str>, Parsed)> = vec![
        (vec![], Ok(task(Launch, None, None, false))),
        (vec!["--dry-run"], Ok(task(Launch, None, None, true))),
        (
            vec!["--runner", "beta"],
            Ok(task(Launch, Some("beta"), None, false)),
        ),
        (
            vec!["--runner=beta"],
            Ok(task(Launch, Some("beta"), None, false)),
        ),
        (
            vec!["--run", "f.md", "--runner", "b"],
            Ok(task(Run, Some("b"), Some("f.md"), false)),
        ),
        (
            vec!["--runner", "b", "--run", "f.md"],
            Ok(task(Run, Some("b"), Some("f.md"), false)),
        ),
        (
            vec!["--unblock", "s"],
            Ok(task(Unblock("s".into()), None, None, false)),
        ),
        (
            vec!["--unblock=s"],
            Ok(task(Unblock("s".into()), None, None, false)),
        ),
        (
            vec!["--prune-worktrees"],
            Ok(task(Prune, None, None, false)),
        ),
        (vec!["-h"], Ok(help())),
        (vec!["--help"], Ok(help())),
        (vec!["--bogus"], unknown("--bogus")),
        (vec!["a.md", "b.md"], extra("b.md")),
        (vec!["--run"], refused("--run requires a task file")),
        (
            vec!["--runner", ""],
            refused("--runner requires a runner name"),
        ),
        (vec!["--runner="], Ok(task(Launch, None, None, false))),
        (
            vec!["--unblock="],
            Ok(task(Unblock(String::new()), None, None, false)),
        ),
        (vec!["-x"], Ok(task(Launch, None, Some("-x"), false))),
        (vec!["--bogus", "-h"], unknown("--bogus")),
        (vec!["-h", "--bogus"], Ok(help())),
        // `${2:?}` refuses an empty value as it refuses a missing one.
        (vec!["--run", ""], refused("--run requires a task file")),
        (vec!["--unblock"], refused("--unblock requires a task slug")),
        (
            vec!["--unblock", ""],
            refused("--unblock requires a task slug"),
        ),
        (vec!["--runner"], refused("--runner requires a runner name")),
        // The last mode flag wins.
        (
            vec!["--run", "f.md", "--prune-worktrees"],
            Ok(task(Prune, None, Some("f.md"), false)),
        ),
        (
            vec!["--unblock", "s", "--run", "f.md"],
            Ok(task(Run, None, Some("f.md"), false)),
        ),
        // `--run` overwrites the task argument; a positional after it is
        // one too many.
        (
            vec!["a.md", "--run", "f.md"],
            Ok(task(Run, None, Some("f.md"), false)),
        ),
        (vec!["--run", "f.md", "g.md"], extra("g.md")),
        // An empty positional leaves the task unset.
        (
            vec!["", "b.md"],
            Ok(task(Launch, None, Some("b.md"), false)),
        ),
        // `${1#*=}`: everything after the first `=`.
        (
            vec!["--runner=a=b"],
            Ok(task(Launch, Some("a=b"), None, false)),
        ),
        // Only the listed long options are known.
        (vec!["--run=f.md"], unknown("--run=f.md")),
        (vec!["--dry-run=1"], unknown("--dry-run=1")),
        (vec!["--"], unknown("--")),
        (vec!["--runnerx"], unknown("--runnerx")),
        (
            vec!["--runner", "b", "--dry-run", "t.md"],
            Ok(task(Launch, Some("b"), Some("t.md"), true)),
        ),
    ];
    let mut wrong = Vec::new();
    for (argv, want) in rows {
        let args: Vec<String> = argv.iter().map(|s| (*s).to_owned()).collect();
        let got = parse_legacy_task(&args);
        if got != want {
            wrong.push(format!("{argv:?}: got {got:?}, want {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `-h` through the shim prints [`TASK_USAGE`]; under `AIU_BASHREF=1`, it
/// equals bash's `-h` byte for byte.
#[test]
fn legacy_task_usage_matches_bash() {
    let s = Scratch::picker();
    let out = output(&mut s.shim(&["-h"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(text(&out.stdout), TASK_USAGE);
    assert_eq!(text(&out.stderr), "");
    if !bashref() {
        return;
    }
    let reference = Path::new(env!("CARGO_MANIFEST_DIR")).join("../reference/ai-utils");
    fs::create_dir_all(s.path("bash")).unwrap();
    fs::copy(reference.join("ai-task"), s.path("bash/ai-task")).unwrap();
    fs::copy(reference.join("lib.sh"), s.path("bash/lib.sh")).unwrap();
    fs::copy(s.path("app/config"), s.path("bash/config")).unwrap();
    let bash = output(&mut s.command(&s.path("bash/ai-task"), &["-h"]));
    assert_eq!(bash.status.code(), Some(0), "{bash:?}");
    assert_eq!(text(&out.stdout), text(&bash.stdout));
    assert_eq!(TASK_USAGE, text(&bash.stdout));
}

/// Without the shim, `legacy:ai-task` refuses: it has no script directory.
#[test]
fn legacy_task_requires_script_dir() {
    let s = Scratch::picker();
    let mut cmd = s.command(
        Path::new(env!("CARGO_BIN_EXE_ai")),
        &["legacy:ai-task", "--", "--dry-run"],
    );
    let out = output(&mut cmd);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        text(&out.stderr),
        "ai: legacy:ai-task must be run through its shim (AI_SCRIPT_DIR unset)\n"
    );
    assert_eq!(text(&out.stdout), "");
}

/// `test_task_picker.py`'s task: `inbox/<name>.md` with its runner.
fn inbox_task(s: &Scratch, name: &str, runner: &str) -> PathBuf {
    let p = s.tasks().join(format!("inbox/{name}.md"));
    s.put(
        &format!("tasks/inbox/{name}.md"),
        &format!("# {name}\n\n## Runner\n{runner}\n"),
    );
    p
}

/// The dry run names the task's own runner and claims nothing.
#[test]
fn legacy_task_dry_run_through_shim() {
    let s = Scratch::picker();
    let first = inbox_task(&s, "first", "beta");
    let out = output(&mut s.shim(&["--dry-run"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = text(&out.stdout);
    assert!(stdout.contains("runner: beta\n"), "{stdout}");
    assert!(
        stdout.contains(&format!("would claim: {}\n", first.display())),
        "{stdout}"
    );
    assert!(first.exists(), "the dry run claimed the task");
    assert!(!s.path("tmux.txt").exists(), "the dry run launched");
}

/// The launch claims the task, records its runner in the state file and
/// starts bash's tmux line; stdout ends with bash's three lines.
#[test]
fn legacy_task_launch_through_shim() {
    let s = Scratch::picker();
    let first = inbox_task(&s, "first", "beta");
    let out = output(&mut s.shim(&[]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!first.exists(), "the task was not claimed");
    assert!(s.tasks().join("run/first.md").is_file());
    let state = fs::read_to_string(s.tasks().join("run/first.state")).unwrap();
    assert!(state.contains("runner=beta"), "{state}");
    let launched = fs::read_to_string(s.path("tmux.txt")).unwrap();
    assert!(launched.contains("ai-beta-first"), "{launched}");
    assert!(launched.contains("--runner beta"), "{launched}");
    assert!(
        launched.contains(&format!(
            " {} --run ",
            s.script_dir().join("ai-task").display()
        )),
        "the shim's directory gives SELF_BIN: {launched}"
    );
    let stdout = text(&out.stdout);
    let tail = format!(
        "Task 'first' started in tmux session 'ai-beta-first' (runner: beta).\n\
         Monitor : tmux attach -t ai-beta-first\n\
         Result  : {}/done/*_first.md\n",
        s.tasks().display()
    );
    assert!(stdout.ends_with(&tail), "{stdout}");
}

/// `--unblock` moves a reviewed task back to `inbox/` with its retries
/// reset; `--prune-worktrees` on a tree without worktrees says so. Both
/// exit 0.
#[test]
fn legacy_task_unblock_and_prune_through_shim() {
    let s = Scratch::picker();
    s.put("tasks/review/stuck.md", "# stuck\n\n## Retries\n3\n");
    let out = output(&mut s.shim(&["--unblock", "stuck"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!s.tasks().join("review/stuck.md").exists());
    let moved = fs::read_to_string(s.tasks().join("inbox/stuck.md")).unwrap();
    assert!(moved.contains("## Retries\n0\n"), "{moved}");
    let stdout = text(&out.stdout);
    assert!(stdout.starts_with("Unblocked: stuck.md\n"), "{stdout}");
    assert!(stdout.contains("## Retries reset: 3 → 0\n"), "{stdout}");

    let out = output(&mut s.shim(&["--prune-worktrees"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(text(&out.stdout), "No finished worktree to prune.\n");
}

/// `--run` on a missing file names it as typed (bash l.522-524), relative
/// or not, and exits 1 with nothing written.
#[test]
fn legacy_task_run_missing_file_as_typed() {
    let s = Scratch::picker();
    for arg in ["missing.md", "../nowhere/missing.md"] {
        let out = output(&mut s.shim(&["--run", arg]));
        assert_eq!(out.status.code(), Some(1), "{arg}: {out:?}");
        assert_eq!(text(&out.stderr), format!("Task file not found: {arg}\n"));
        assert_eq!(text(&out.stdout), "");
    }
    assert!(!s.tasks().join("DONE.md").exists());
}

/// The twin of `test_propose_launch.sh`'s tree: a stub provider `stub`, a
/// project `demo`, a stub `ai-propose` that records its argument and
/// whether the project lock is free while it runs. `eval` is the stub
/// `ai-eval`'s body, `None` for no `ai-eval` at all.
fn propose_tree(config: &str, eval: Option<&str>) -> Scratch {
    let s = Scratch::new(config);
    s.put(
        "app/providers/stub.sh",
        "ai_run() { printf '## Summary\\ndone\\n' > \"$5\"; : > \"$6\"; }\n\
         ai_json_text() { cat \"$1\"; }\n\
         ai_usage_table() { :; }\n\
         ai_is_auth_failure() { return 1; }\n\
         ai_model_alias() { printf '%s\\n' \"$1\"; }\n\
         ai_preamble_extra() { :; }\n",
    );
    if let Some(body) = eval {
        s.exe("app/ai-eval", &format!("#!/bin/bash\n{body}\n"));
    }
    // The lock is tried for a while: only a lock fd the proposal inherited
    // keeps it held past the run's own exit.
    let lock = s.tasks().join(".locks/demo.lock");
    let (rec, state) = (s.path("proposed"), s.path("lock-state"));
    s.exe(
        "app/ai-propose",
        &format!(
            "#!/bin/bash\n\
             if ! command -v flock >/dev/null; then echo noflock > '{state}.tmp'\n\
             else\n\
               echo held > '{state}.tmp'\n\
               for _ in $(seq 50); do\n\
                 if flock -n '{lock}' true; then echo free > '{state}.tmp'; break; fi\n\
                 sleep 0.1\n\
               done\n\
             fi\n\
             mv '{state}.tmp' '{state}'\n\
             echo \"$1\" > '{rec}.tmp'\n\
             mv '{rec}.tmp' '{rec}'\n",
            state = state.display(),
            lock = lock.display(),
            rec = rec.display(),
        ),
    );
    for d in ["inbox", "review", "done", "run", "projects", ".locks"] {
        fs::create_dir_all(s.tasks().join(d)).unwrap();
    }
    fs::create_dir_all(s.path("work")).unwrap();
    s.put(
        "tasks/projects/demo.md",
        &format!(
            "# demo\n\n## Working Directory\n{}\n",
            s.path("work").display()
        ),
    );
    s
}

/// `run_task`: the task in `run/`, then `ai-task --run FILE --runner stub`.
fn run_propose_task(s: &Scratch, name: &str) -> Output {
    let file = s.tasks().join(format!("run/{name}.md"));
    fs::write(
        &file,
        "## Project\ndemo\n\n## Tasks\n1. x\n\n## Acceptance Criteria\n- x\n",
    )
    .unwrap();
    output(&mut s.shim(&["--run", file.to_str().unwrap(), "--runner", "stub"]))
}

/// The file `path` once it exists (20 s at most: bash's test allows 5 s,
/// but a loaded machine can take longer to start a fresh script).
fn wait_for(path: &Path) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(t) = fs::read_to_string(path) {
            return Some(t);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

const UNSATISFIABLE: &str =
    "printf '## Unsatisfiable Criteria\\n- x: `true` -> 0\\n\\nVERDICT: UNSATISFIABLE\\n'\nexit 5";

/// The Rust twin of `test_propose_launch.sh`, through the shim.
#[test]
fn legacy_task_run_twin_of_propose_launch() {
    // ai-eval exits 5: review/, the proposal ran with the task's name, and
    // the project lock was free while it ran.
    let s = propose_tree("default_runner=stub\n", Some(UNSATISFIABLE));
    let out = run_propose_task(&s, "2026-11-06_first");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(s.tasks().join("review/2026-11-06_first.md").is_file());
    assert_eq!(
        wait_for(&s.path("proposed")).as_deref(),
        Some("2026-11-06_first\n"),
        "ai-propose was not launched"
    );
    let lock = wait_for(&s.path("lock-state")).unwrap();
    if cfg!(target_os = "linux") {
        assert_eq!(lock, "free\n", "project lock held by the proposal");
    } else {
        // Advisory off Linux: without `flock` on PATH the stub records
        // `noflock` and the lock is not checked here; Linux is binding.
        assert_ne!(lock, "held\n", "project lock held by the proposal");
    }

    // review_proposals=0: review/, no proposal.
    let s = propose_tree(
        "default_runner=stub\nreview_proposals=0\n",
        Some(UNSATISFIABLE),
    );
    let out = run_propose_task(&s, "2026-11-06_second");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(s.tasks().join("review/2026-11-06_second.md").is_file());
    std::thread::sleep(Duration::from_secs(1));
    assert!(!s.path("proposed").exists(), "review_proposals=0 proposed");

    // ai-eval exits 0: done/, no proposal.
    let s = propose_tree("default_runner=stub\n", Some("exit 0"));
    let out = run_propose_task(&s, "2026-11-06_third");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let archived: Vec<String> = fs::read_dir(s.tasks().join("done"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        archived
            .iter()
            .any(|n| n.ends_with("_2026-11-06_third.task.md")),
        "{archived:?}"
    );
    assert!(!s.tasks().join("run/2026-11-06_third.md").exists());
    std::thread::sleep(Duration::from_secs(1));
    assert!(!s.path("proposed").exists(), "a PASS proposed");

    // No ai-eval anywhere: the result says so, and the task is done.
    let s = propose_tree("default_runner=stub\n", None);
    let out = run_propose_task(&s, "2026-11-06_fourth");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let done: Vec<PathBuf> = fs::read_dir(s.tasks().join("done"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let result = done
        .iter()
        .find(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.ends_with("_2026-11-06_fourth.md")
        })
        .unwrap_or_else(|| panic!("no result file: {done:?}"));
    let report = fs::read_to_string(result).unwrap();
    assert!(
        report.ends_with(&format!(
            "_No evaluator available ({}); result not graded._\n",
            s.script_dir().join("ai-eval").display()
        )),
        "{report}"
    );
    assert!(
        done.iter()
            .any(|p| p.to_string_lossy().ends_with("_2026-11-06_fourth.task.md")),
        "{done:?}"
    );
    std::thread::sleep(Duration::from_secs(1));
    assert!(!s.path("proposed").exists(), "nothing graded, yet proposed");
}

/// Processes of group `pgid` that are not zombies, from `/proc`.
#[cfg(target_os = "linux")]
fn live_members(pgid: i32) -> usize {
    fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| fs::read_to_string(e.path().join("stat")).ok())
        .filter(|stat| {
            // `pid (comm) state ppid pgrp …`; comm may hold spaces.
            let Some(rest) = stat.rsplit_once(") ").map(|(_, r)| r) else {
                return false;
            };
            let f: Vec<&str> = rest.split(' ').collect();
            f.len() > 2 && f[0] != "Z" && f[2] == pgid.to_string()
        })
        .count()
}

/// Live `sleep 20` processes started under `root` (their environment holds
/// it: `TASKS_DIR` is inherited), from `/proc`. Zombies excluded.
#[cfg(target_os = "linux")]
fn sleepers(root: &Path) -> Vec<i32> {
    let needle = root.to_string_lossy().into_owned();
    fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| {
            let dir = PathBuf::from(format!("/proc/{pid}"));
            let cmdline = fs::read(dir.join("cmdline")).unwrap_or_default();
            let environ = fs::read(dir.join("environ")).unwrap_or_default();
            let stat = fs::read_to_string(dir.join("stat")).unwrap_or_default();
            let zombie = stat
                .rsplit_once(") ")
                .is_some_and(|(_, r)| r.starts_with('Z'));
            cmdline == b"sleep\x0020\x00"
                && !zombie
                && String::from_utf8_lossy(&environ).contains(&needle)
        })
        .collect()
}

/// `true` once `cond` holds, polled for 5 s at most.
#[cfg(target_os = "linux")]
fn settles(cond: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if cond() {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `ai-task --run run/t.md` through the shim, in its own process group,
/// with `ai_run` as given (it touches `started` first), signalled with
/// `sig` (to the group when `group`) once the agent started. Checks
/// Review Focus 1: the status is the signal, the state file is gone, the
/// task is still in `run/`, nothing is logged, the wait is short; returns
/// the scratch tree and the group, for the caller's own checks.
#[cfg(target_os = "linux")]
fn signalled_run(
    ai_run: &str,
    sig: rustix::process::Signal,
    group: bool,
) -> (Scratch, rustix::process::Pid) {
    use rustix::process::{Pid, kill_process, kill_process_group};
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    let what = format!("{sig:?} group={group}");
    let s = Scratch::new("default_runner=stub\nsuggest_enabled=0\n");
    let started = s.path("started");
    s.put(
        "app/providers/stub.sh",
        &format!(
            "{}\nai_run() {{ {} }}\n",
            noop_provider(),
            ai_run.replace("$started", &started.to_string_lossy())
        ),
    );
    s.put("tasks/run/t.md", "# t\n");
    let file = s.tasks().join("run/t.md");
    let mut cmd = s.shim(&["--run", file.to_str().unwrap()]);
    cmd.process_group(0)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SIGINT at its default disposition, whatever the runner inherited: an
    // inherited ignored INT is rightly left ignored by the guard.
    // SAFETY: `signal(2)` is async-signal-safe and touches no parent memory.
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
    let mut child = spawn(&mut cmd);
    let pid = Pid::from_child(&child);
    let t0 = Instant::now();
    while !started.exists() {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "{what}: agent never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(s.tasks().join("run/t.state").exists(), "{what}");
    let t1 = Instant::now();
    if group {
        kill_process_group(pid, sig).unwrap();
    } else {
        kill_process(pid, sig).unwrap();
    }
    let status = child.wait().unwrap();
    let waited = t1.elapsed();

    assert!(
        waited < Duration::from_secs(15),
        "{what}: waited for the agent"
    );
    assert_eq!(status.signal(), Some(sig.as_raw()), "{what}: {status:?}");
    assert!(
        !s.tasks().join("run/t.state").exists(),
        "{what}: state kept"
    );
    assert!(file.exists(), "{what}: task moved");
    assert!(!s.tasks().join("DONE.md").exists(), "{what}: logged");
    (s, pid)
}

/// Review Focus 1, through the shim: SIGHUP, SIGTERM and SIGINT, to the pid
/// and to the group, end the run by that signal with its agent gone in both
/// cases.
#[cfg(target_os = "linux")]
#[test]
fn run_signal_kills_agent() {
    use rustix::process::{Signal, kill_process_group};
    for sig in [Signal::HUP, Signal::TERM, Signal::INT] {
        for group in [false, true] {
            let what = format!("{sig:?} group={group}");
            let (_s, pid) = signalled_run(": > \"$started\"; sleep 20;", sig, group);
            let gone = settles(|| live_members(pid.as_raw_nonzero().get()) == 0);
            let _ = kill_process_group(pid, Signal::KILL);
            assert!(
                gone,
                "{what}: a member of the agent's group is still running"
            );
        }
    }
}

/// Review Focus 5: the agent behind GNU `timeout`, which moves itself into
/// a group of its own. No `sleep 20` survives the run, whichever signal
/// (SIGINT included: Ctrl-C in the run's tmux pane) and target.
#[cfg(target_os = "linux")]
#[test]
fn run_signal_kills_timeout_child() {
    use rustix::process::{Pid, Signal, kill_process, kill_process_group};
    for sig in [Signal::HUP, Signal::TERM, Signal::INT] {
        for group in [false, true] {
            let what = format!("{sig:?} group={group}");
            let (s, pid) = signalled_run(": > \"$started\"; timeout 30 sleep 20;", sig, group);
            let gone = settles(|| sleepers(s.path("").as_path()).is_empty());
            let left = sleepers(s.path("").as_path());
            let _ = kill_process_group(pid, Signal::KILL);
            for p in &left {
                if let Some(p) = Pid::from_raw(*p) {
                    let _ = kill_process(p, Signal::KILL);
                }
            }
            assert!(gone, "{what}: sleep 20 still running: {left:?}");
        }
    }
}
