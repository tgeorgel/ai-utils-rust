//! The native `task:*` commands on the `~/.config/ai-utils` layout:
//! `task:exec` grading in-process, `task:sweep` starting a real detached
//! `task:exec` (no `tmux` on `PATH`), `task:eval`, `task:unblock` and
//! `task:prune-worktrees`.
//!
//! Every run has a scratch `HOME` (its `.config/ai-utils/config` and
//! `providers/stub.sh`) and `TASKS_DIR`, and a `PATH` with no `tmux` on it:
//! no test reaches a tmux server. The stub provider's `ai_run` appends one
//! line to `calls` per call, so a test can tell a graded run (two calls: the
//! work, then the grader) from one that stood ungraded (one).

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process, test_kill_process};

/// `PATH` without any directory holding a `tmux`.
fn path_without_tmux() -> OsString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let kept: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|d| !d.join("tmux").exists())
        .collect();
    std::env::join_paths(kept).unwrap()
}

struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    /// The stub provider answers every call with a report ending in
    /// `verdict`; the config runs it by default, with no suggester.
    fn new(verdict: &str) -> Scratch {
        let s = Scratch {
            dir: tempfile::Builder::new()
                .prefix("aiu-native-task-")
                .tempdir()
                .unwrap(),
        };
        for d in [
            "home",
            "tasks/inbox",
            "tasks/run",
            "tasks/done",
            "tasks/review",
        ] {
            fs::create_dir_all(s.path(d)).unwrap();
        }
        s.put(
            "home/.config/ai-utils/config",
            "default_runner=stub\nsuggest_enabled=0\n",
        );
        s.put(
            "home/.config/ai-utils/providers/stub.sh",
            &format!(
                "ai_run() {{ echo call >> '{calls}'; printf '## Summary\\ndone\\n\\nVERDICT: {verdict}\\n' > \"$5\"; : > \"$6\"; }}\n\
                 ai_json_text() {{ cat \"$1\"; }}\n\
                 ai_usage_table() {{ :; }}\n\
                 ai_is_auth_failure() {{ return 1; }}\n\
                 ai_model_alias() {{ printf '%s\\n' \"$1\"; }}\n\
                 ai_preamble_extra() {{ :; }}\n",
                calls = s.path("calls").display()
            ),
        );
        // The detached run's output lands here.
        s.put("tasks/cron.log", "");
        s
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn tasks(&self) -> PathBuf {
        self.path("tasks")
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// `ai args` with the scratch `HOME`, `TASKS_DIR` and `TZ`, and a
    /// `PATH` without `tmux`; the cwd is the scratch home.
    fn ai(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ai"));
        cmd.args(args)
            .env_clear()
            .env("HOME", self.path("home"))
            .env("TASKS_DIR", self.tasks())
            .env("TZ", "UTC")
            .env("PATH", path_without_tmux())
            .current_dir(self.path("home"))
            .stdin(Stdio::null());
        cmd
    }

    fn calls(&self) -> usize {
        fs::read_to_string(self.path("calls"))
            .map(|t| t.lines().count())
            .unwrap_or(0)
    }

    /// The names in `done/`.
    fn done(&self) -> Vec<String> {
        fs::read_dir(self.tasks().join("done"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn cron_log(&self) -> String {
        fs::read_to_string(self.tasks().join("cron.log")).unwrap_or_default()
    }
}

const TASK: &str = "# t\n\n## Tasks\n1. x\n\n## Acceptance Criteria\n- x\n";

fn output(cmd: &mut Command) -> Output {
    cmd.output().expect("run ai")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn path_has_no_tmux() {
    let path = path_without_tmux();
    assert!(
        std::env::split_paths(&path).all(|d| !d.join("tmux").exists()),
        "{path:?}"
    );
}

/// `task:exec` grades in this process: no `ai-eval` exists anywhere, yet
/// the grader's call is made (two calls) and the PASS lands in `done/`.
#[test]
fn native_exec_grades_in_process() {
    let s = Scratch::new("PASS");
    s.put("tasks/run/t.md", TASK);
    let file = s.tasks().join("run/t.md");
    let out = output(&mut s.ai(&["task:exec", file.to_str().unwrap(), "--runner", "stub"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(s.calls(), 2, "the work and the grader: {out:?}");
    let done = s.done();
    assert!(done.iter().any(|n| n.ends_with("_t.task.md")), "{done:?}");
    assert!(!file.exists());
    assert!(!s.tasks().join("run/t.state").exists());
}

/// The same run graded FAIL does not reach `done/`: the grader's verdict,
/// not the mere end of the run, decides.
#[test]
fn native_exec_fail_is_not_done() {
    let s = Scratch::new("FAIL");
    s.put("tasks/run/t.md", TASK);
    let file = s.tasks().join("run/t.md");
    let out = output(&mut s.ai(&["task:exec", file.to_str().unwrap(), "--runner", "stub"]));
    assert_eq!(s.calls(), 2, "{out:?}");
    let done = s.done();
    assert!(!done.iter().any(|n| n.ends_with("_t.task.md")), "{done:?}");
}

/// `task:exec` on a file that is not there: status 1, nothing run.
#[test]
fn native_exec_missing_file() {
    let s = Scratch::new("PASS");
    let out = output(&mut s.ai(&["task:exec", "nowhere.md"]));
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(text(&out.stderr), "Task file not found: nowhere.md\n");
    assert_eq!(s.calls(), 0);
}

/// The pid in `Task '<t>' started (pid <pid>, runner: <r>).`.
fn announced_pid(stdout: &str) -> Option<i32> {
    let rest = stdout.split("started (pid ").nth(1)?;
    rest.split(',').next()?.parse().ok()
}

/// `pid` exists and, on Linux, is not a zombie (an orphan whose reaper has
/// not waited for it yet).
fn alive(pid: i32) -> bool {
    let exists = Pid::from_raw(pid).is_some_and(|p| test_kill_process(p).is_ok());
    if cfg!(target_os = "linux") {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let zombie = stat
            .rsplit_once(") ")
            .is_some_and(|(_, r)| r.starts_with('Z'));
        return exists && !zombie;
    }
    exists
}

/// The detached run `pid`, taken down when dropped if still alive: SIGTERM
/// (the run guard takes the run's own children down with it), a bounded
/// wait, then SIGKILL. Declared after the scratch tree, so it drops first,
/// whichever way the test ends.
struct Reaper(i32);

impl Drop for Reaper {
    fn drop(&mut self) {
        let Some(pid) = Pid::from_raw(self.0) else {
            return;
        };
        if !alive(self.0) {
            return;
        }
        let _ = kill_process(pid, Signal::TERM);
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive(self.0) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        if alive(self.0) {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

/// The native sweep, with no `tmux` on `PATH` (Review Focus 6): it claims
/// the task, starts a detached `task:exec` and says so with its pid; that
/// run grades the task (two calls) into `done/`. Whatever it started is
/// gone, or killed, before the test returns.
#[test]
fn native_sweep_spawns_task_exec() {
    let s = Scratch::new("PASS");
    s.put("tasks/inbox/first.md", TASK);
    let out = output(&mut s.ai(&["task:sweep"]));
    let stdout = text(&out.stdout);
    let pid = announced_pid(&stdout).unwrap_or_else(|| panic!("no pid: {out:?}"));
    let _reaper = Reaper(pid);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(stdout.contains("Task 'first' started (pid "), "{stdout}");
    assert!(stdout.contains(", runner: stub).\n"), "{stdout}");
    assert!(
        stdout.ends_with(&format!(
            "Result  : {}/*_first.md\n",
            s.tasks().join("done").display()
        )),
        "{stdout}"
    );
    assert!(!stdout.contains("tmux"), "{stdout}");

    let deadline = Instant::now() + Duration::from_secs(20);
    while !(s.done().iter().any(|n| n.ends_with("_first.task.md")) && !alive(pid)) {
        assert!(
            Instant::now() < deadline,
            "the detached run did not finish: done {:?}, cron.log:\n{}",
            s.done(),
            s.cron_log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(s.calls(), 2, "cron.log:\n{}", s.cron_log());
    assert!(!s.tasks().join("run/first.md").exists());
    assert!(!s.tasks().join("run/first.state").exists());
}

/// The native dry run names the task and claims nothing.
#[test]
fn native_sweep_dry_run() {
    let s = Scratch::new("PASS");
    s.put("tasks/inbox/first.md", TASK);
    let out = output(&mut s.ai(&["task:sweep", "--dry-run"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains(&format!(
            "would claim: {}\n",
            s.tasks().join("inbox/first.md").display()
        )),
        "{stdout}"
    );
    assert!(s.tasks().join("inbox/first.md").exists());
    assert_eq!(s.calls(), 0);
}

/// `task:eval` grades a result file and prints the report: the grader's
/// call is made (one call), and its verdict is the status.
#[test]
fn native_eval_grades() {
    let s = Scratch::new("PASS");
    s.put("home/task.md", TASK);
    s.put("home/result.md", "## Summary\ndone\n");
    let out = output(&mut s.ai(&["task:eval", "task.md", "result.md", "--runner", "stub"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(text(&out.stdout), "## Summary\ndone\n\nVERDICT: PASS\n");
    assert_eq!(s.calls(), 1);

    let out = output(&mut s.ai(&["task:eval", "task.md", "result.md", "out.md"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(text(&out.stdout), "");
    assert_eq!(
        fs::read_to_string(s.path("home/out.md")).unwrap(),
        "## Summary\ndone\n\nVERDICT: PASS\n"
    );

    let out = output(&mut s.ai(&["task:eval", "missing.md", "result.md"]));
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(
        text(&out.stderr),
        "ai-eval: task file not found: missing.md\n"
    );
}

/// As `legacy_task_unblock_and_prune_through_shim`, natively.
#[test]
fn native_unblock_and_prune() {
    let s = Scratch::new("PASS");
    s.put("tasks/review/stuck.md", "# stuck\n\n## Retries\n3\n");
    let out = output(&mut s.ai(&["task:unblock", "stuck"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!s.tasks().join("review/stuck.md").exists());
    let moved = fs::read_to_string(s.tasks().join("inbox/stuck.md")).unwrap();
    assert!(moved.contains("## Retries\n0\n"), "{moved}");
    let stdout = text(&out.stdout);
    assert!(stdout.starts_with("Unblocked: stuck.md\n"), "{stdout}");

    let out = output(&mut s.ai(&["task:prune-worktrees"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(text(&out.stdout), "No finished worktree to prune.\n");
}

#[test]
fn list_names_task_commands() {
    let s = Scratch::new("PASS");
    let out = output(&mut s.ai(&["list"]));
    let stdout = text(&out.stdout);
    for name in [
        "legacy:ai-eval",
        "task:eval",
        "task:sweep",
        "task:exec",
        "task:unblock",
        "task:prune-worktrees",
    ] {
        assert!(stdout.contains(name), "{name}: {stdout}");
    }
}
