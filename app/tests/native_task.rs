//! The native `task:*` commands on the `~/.config/ai-utils` layout:
//! `task:exec` grading in-process, `task:sweep` starting a real detached
//! `task:exec` (no `tmux` on `PATH`), `task:eval`, `task:unblock` and
//! `task:prune-worktrees`.
//!
//! Every run has a scratch `HOME` (its `.config/ai-utils/config` and
//! `providers/stub.sh`) and `TASKS_DIR`, and a `PATH` that is a scratch
//! `bin/` of links to the tools the runs need, `tmux` never among them: no
//! test reaches a tmux server, whichever directory the host keeps it in. The stub provider's `ai_run` appends one
//! line to `calls` per call, so a test can tell a graded run (two calls: the
//! work, then the grader) from one that stood ungraded (one).

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process, test_kill_process};

/// The tools a run reaches through `PATH`: the stub provider's shell and
/// commands, the test commands' `timeout`, and what core's lookups use.
/// Any the host lacks is left out.
const TOOLS: [&str; 26] = [
    "bash", "sh", "env", "cat", "printf", "echo", "timeout", "git", "rm", "mkdir", "mv", "cp",
    "sleep", "date", "awk", "sed", "grep", "tr", "head", "tail", "wc", "mktemp", "dirname",
    "basename", "realpath", "flock",
];

/// `bin`, filled with a link to the first executable of each of [`TOOLS`]
/// on `path`; never `tmux`, wherever it lives.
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

struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    /// The stub provider answers every call with a report ending in
    /// `verdict`; the config runs it by default, with no suggester.
    fn new(verdict: &str) -> Scratch {
        Scratch::with_ai_run(&format!(
            "printf '## Summary\\ndone\\n\\nVERDICT: {verdict}\\n' > \"$5\"; : > \"$6\";"
        ))
    }

    /// As [`Scratch::new`], with `ai_run`'s body after the call is counted
    /// (`$n` is this call's number, from 1; `$d` the scratch root).
    fn with_ai_run(body: &str) -> Scratch {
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
                "ai_run() {{ d='{root}'; echo call >> \"$d/calls\"; n=$(wc -l < \"$d/calls\"); {body} }}\n\
                 ai_json_text() {{ cat \"$1\"; }}\n\
                 ai_usage_table() {{ :; }}\n\
                 ai_is_auth_failure() {{ return 1; }}\n\
                 ai_model_alias() {{ printf '%s\\n' \"$1\"; }}\n\
                 ai_preamble_extra() {{ :; }}\n",
                root = s.dir.path().display()
            ),
        );
        // The detached run's output lands here.
        s.put("tasks/cron.log", "");
        curated_bin(
            &s.path("bin"),
            &std::env::var_os("PATH").unwrap_or_default(),
        );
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
            .env("PATH", self.path("bin"))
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

/// A `tmux` beside `bash` in one `PATH` directory (`/usr/bin` on a usual
/// Linux host) is left out of the scratch `bin/`, and `bash` kept; the
/// scratch `PATH` of every test resolves no `tmux`.
#[test]
fn bin_has_no_tmux() {
    let d = tempfile::tempdir().unwrap();
    let host = d.path().join("usr-bin");
    fs::create_dir_all(&host).unwrap();
    for tool in ["bash", "tmux", "cat"] {
        let p = host.join(tool);
        fs::write(&p, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let bin = d.path().join("bin");
    curated_bin(&bin, host.as_os_str());
    assert!(bin.join("bash").exists());
    assert!(bin.join("cat").exists());
    assert!(!bin.join("tmux").exists());

    let s = Scratch::new("PASS");
    assert!(!s.path("bin/tmux").exists());
    assert!(s.path("bin/bash").exists(), "no bash on the test's PATH");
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

/// Review Focus 1 on the native run: SIGTERM to `task:exec` while the
/// in-process grader's call (the second) runs. The run dies by TERM, its
/// state file is gone, the task is still in `run/`, nothing is logged, and
/// the grader's `sleep`, a descendant of the same `ai` process, is gone too.
#[test]
fn native_exec_signal_during_grading() {
    use std::os::unix::process::ExitStatusExt;

    let s = Scratch::with_ai_run(
        "if [ \"$n\" -ge 2 ]; then sleep 20 & echo $! > \"$d/sleep.pid\"; : > \"$d/started\"; wait; fi; \
         printf '## Summary\\ndone\\n\\nVERDICT: PASS\\n' > \"$5\"; : > \"$6\";",
    );
    s.put("tasks/run/t.md", TASK);
    let file = s.tasks().join("run/t.md");
    let mut child = s
        .ai(&["task:exec", file.to_str().unwrap(), "--runner", "stub"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let t0 = Instant::now();
    while !s.path("started").exists() {
        if t0.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            panic!("the grader's call never started");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let sleeper: i32 = fs::read_to_string(s.path("sleep.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let _reaper = Reaper(sleeper);
    assert!(s.tasks().join("run/t.state").exists());

    kill_process(Pid::from_child(&child), Signal::TERM).unwrap();
    let status = child.wait().unwrap();

    assert_eq!(status.signal(), Some(Signal::TERM.as_raw()), "{status:?}");
    assert!(!s.tasks().join("run/t.state").exists(), "state kept");
    assert!(file.exists(), "task moved");
    assert!(!s.tasks().join("DONE.md").exists(), "logged");
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(sleeper) {
        assert!(Instant::now() < deadline, "the grader's sleep survived");
        std::thread::sleep(Duration::from_millis(50));
    }
}
