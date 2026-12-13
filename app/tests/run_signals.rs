//! The run guard (decision D7), driven through `examples/run_guard.rs`: a
//! process that installs the guard on a state file and runs
//! `sh -c 'sleep 30 & timeout 30 sleep 31'`, as `ai-task --run` runs an
//! agent behind GNU `timeout` (which moves itself into its own group).
//!
//! The end-to-end twins through `shims/ai-task --run` are Task 4's.

use std::io::{BufRead, BufReader};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use ai_app::run::descendants;
use rustix::process::{Pid, Signal, kill_process, kill_process_group, test_kill_process};

const AGENT_LINE: &str = "sleep 30 & timeout 30 sleep 31";
const PLAIN_LINE: &str = "sleep 30 & sleep 31";
/// The agent line with a builtin after it, so no shell (dash execs the last
/// command of `-c`) replaces itself with `timeout`: the shell stays between.
const SHELL_KEPT_LINE: &str = "sleep 30 & timeout 30 sleep 31; exit $?";

/// `target/<profile>/examples/run_guard`, built by `cargo test` next to the
/// test binary (`target/<profile>/deps/`).
fn example() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let bin = exe
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("examples/run_guard");
    assert!(
        bin.is_file(),
        "{} missing: run `cargo test -p ai-app` (it builds the examples)",
        bin.display()
    );
    bin
}

/// Whether GNU `timeout` is on `PATH`. Linux always has it; on macOS it is
/// Homebrew's coreutils, and without it the agent runs bare.
fn has_timeout() -> bool {
    Command::new("sh")
        .args(["-c", "command -v timeout"])
        .stdout(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// The basename of `pid`'s command, `None` once it is gone.
fn comm(pid: u32) -> Option<String> {
    if cfg!(target_os = "linux") {
        let s = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        Some(s.trim_end().to_string())
    } else {
        let out = Command::new("ps")
            .args(["-o", "comm=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let base = s.rsplit('/').next().unwrap_or("").to_string();
        (!base.is_empty()).then_some(base)
    }
}

/// Whether `pid` still runs: `kill(pid, 0)` succeeds and, on Linux, it is
/// not a zombie (an orphan the container's init has not reaped yet).
fn alive(pid: u32) -> bool {
    if test_kill_process(pid_of(pid)).is_err() {
        return false;
    }
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => !matches!(stat.rsplit_once(") "), Some((_, rest)) if rest.starts_with('Z')),
        Err(_) => !cfg!(target_os = "linux"),
    }
}

fn pid_of(pid: u32) -> Pid {
    Pid::from_raw(pid as i32).unwrap()
}

/// The example, with SIGINT at its default disposition whatever this test
/// process inherited (a runner started as a background job has it ignored,
/// and the guard would then rightly leave it so).
fn example_command() -> Command {
    let mut command = Command::new(example());
    // SAFETY: `signal(2)` is async-signal-safe and touches no parent memory.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
    command
}

/// The example, its pids of interest, and a KILL for all of them on drop,
/// so a failing test leaves no sleeper behind.
struct Run {
    child: Child,
    /// The example's descendants once complete, the shell first.
    tree: Vec<u32>,
    sleeps: Vec<u32>,
    timeout: Option<u32>,
    /// The `--detached` sleep, in a session of its own.
    detached: Option<u32>,
}

impl Run {
    /// Starts the example in its own process group (a group signal must not
    /// reach the test runner) and waits until its tree is complete: both
    /// `sleep`s and, when it is installed, `timeout`.
    fn start(state: &Path, extra: &[&str]) -> Run {
        let with_timeout = has_timeout();
        if !with_timeout {
            println!("note: no GNU timeout on PATH; the agent runs without it");
        }
        let line = if with_timeout { AGENT_LINE } else { PLAIN_LINE };
        Run::start_line(state, extra, line, with_timeout)
    }

    fn start_line(state: &Path, extra: &[&str], line: &str, with_timeout: bool) -> Run {
        Run::spawn(example_command(), state, extra, line, with_timeout)
    }

    fn spawn(
        mut command: Command,
        state: &Path,
        extra: &[&str],
        line: &str,
        with_timeout: bool,
    ) -> Run {
        let mut child = command
            .arg(state)
            .args(extra)
            .args(["--line", line])
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn run_guard");
        let mut detached = None;
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        loop {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            if let Some(pid) = line.strip_prefix("detached ") {
                detached = Some(pid.trim().parse().unwrap());
                continue;
            }
            assert_eq!(line, "ready\n");
            break;
        }

        let mut run = Run {
            child,
            tree: Vec::new(),
            sleeps: Vec::new(),
            timeout: None,
            detached,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let tree = descendants(run.child.id());
            run.sleeps = tree
                .iter()
                .copied()
                .filter(|&p| comm(p).as_deref() == Some("sleep") && Some(p) != run.detached)
                .collect();
            run.timeout = tree
                .iter()
                .copied()
                .find(|&p| comm(p).as_deref() == Some("timeout"));
            if run.sleeps.len() == 2 && (run.timeout.is_some() || !with_timeout) {
                // macOS has no subreaper: the guard signals the orphans of a
                // group signal from a snapshot of the tree it takes every
                // 50 ms. Let it see this tree once.
                if cfg!(target_os = "macos") {
                    std::thread::sleep(Duration::from_millis(150));
                }
                run.tree = tree;
                return run;
            }
            assert!(
                Instant::now() < deadline,
                "tree never complete: {tree:?} sleeps={:?} timeout={:?}",
                run.sleeps,
                run.timeout
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn pid(&self) -> Pid {
        pid_of(self.child.id())
    }

    /// The example's status, waiting at most until `deadline`.
    fn wait(&mut self, deadline: Instant) -> ExitStatus {
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the example did not die");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Run {
    /// KILLs the shell first (so it reports no killed job), then the rest of
    /// the tree, then the example.
    fn drop(&mut self) {
        let mut pids = self.tree.clone();
        pids.extend(self.detached);
        pids.extend(descendants(self.child.id()));
        pids.push(self.child.id());
        for pid in pids {
            let _ = kill_process(pid_of(pid), Signal::KILL);
        }
        let _ = self.child.wait();
    }
}

#[test]
fn descendants_finds_grandchildren() {
    let dir = tempfile::tempdir().unwrap();
    let run = Run::start(&dir.path().join("t.state"), &[]);

    let tree = descendants(run.child.id());
    for pid in run.sleeps.iter().chain(&run.timeout) {
        assert!(tree.contains(pid), "{pid} missing from {tree:?}");
    }
    assert!(!tree.contains(&run.child.id()), "the root is no descendant");
    assert!(
        descendants(run.sleeps[0]).is_empty(),
        "a sleep has no children"
    );
}

#[test]
fn guard_removes_state_and_dies_by_signal() {
    for sig in [Signal::HUP, Signal::TERM, Signal::INT] {
        for group in [false, true] {
            let what = format!(
                "{sig:?} to the {}",
                if group { "group" } else { "pid only" }
            );
            let dir = tempfile::tempdir().unwrap();
            let state = dir.path().join("t.state");
            std::fs::write(&state, "1\n").unwrap();
            let mut run = Run::start(&state, &[]);

            let start = Instant::now();
            let deadline = start + Duration::from_secs(5);
            if group {
                kill_process_group(run.pid(), sig).unwrap();
            } else {
                kill_process(run.pid(), sig).unwrap();
            }
            let status = run.wait(deadline);
            assert_eq!(status.signal(), Some(sig.as_raw()), "{what}: {status:?}");
            assert!(!state.exists(), "{what}: state kept");
            for &pid in run.sleeps.iter().chain(&run.timeout) {
                while alive(pid) {
                    assert!(
                        Instant::now() < deadline,
                        "{what}: {pid} ({:?}) still alive",
                        comm(pid)
                    );
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{what}: too slow");
        }
    }
}

/// The race of a group signal: it kills the shell between the guard and
/// `timeout` at delivery, so `timeout` (in a group of its own, out of the
/// signal's reach) is orphaned before the guard walks the tree. The guard
/// must still kill it and its `sleep`: the Linux subreaper keeps the orphan
/// a descendant, the macOS snapshot remembers it.
#[test]
fn group_signal_kills_timeout_orphaned_by_the_shell() {
    if !has_timeout() {
        println!("note: no GNU timeout on PATH; nothing to orphan, skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("t.state");
    std::fs::write(&state, "1\n").unwrap();
    let mut run = Run::start_line(&state, &[], SHELL_KEPT_LINE, true);
    let timeout = run.timeout.unwrap();
    let shell = run.tree[0];
    assert_eq!(comm(shell).as_deref(), Some("sh"), "{:?}", run.tree);
    let group = rustix::process::getpgid(Some(run.pid())).unwrap();
    assert_eq!(
        rustix::process::getpgid(Some(pid_of(shell))).unwrap(),
        group
    );
    assert_ne!(
        rustix::process::getpgid(Some(pid_of(timeout))).unwrap(),
        group,
        "timeout must sit outside the signalled group"
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    kill_process_group(run.pid(), Signal::TERM).unwrap();
    let status = run.wait(deadline);
    assert_eq!(status.signal(), Some(Signal::TERM.as_raw()), "{status:?}");
    for &pid in run.sleeps.iter().chain([&timeout, &shell]) {
        while alive(pid) {
            assert!(Instant::now() < deadline, "{pid} ({:?}) alive", comm(pid));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Once dropped, the guard no longer acts: the signal kills the process as
/// by default, the state stays, the agent is not touched.
#[test]
fn dropped_guard_dies_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("t.state");
    std::fs::write(&state, "1\n").unwrap();
    let mut run = Run::start(&state, &["--disarmed"]);

    kill_process(run.pid(), Signal::TERM).unwrap();
    let status = run.wait(Instant::now() + Duration::from_secs(5));
    assert_eq!(status.signal(), Some(Signal::TERM.as_raw()), "{status:?}");
    assert!(state.exists(), "state removed by a dropped guard");
    assert!(
        run.sleeps.iter().all(|&p| alive(p)),
        "agent killed by a dropped guard"
    );
}

/// A child in another session (a `setsid` proposal) outlives the guard; the
/// agent, in this session, does not.
#[test]
fn guard_spares_another_session() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("t.state");
    std::fs::write(&state, "1\n").unwrap();
    let mut run = Run::start(&state, &["--detached"]);
    let detached = run.detached.expect("detached pid");

    let deadline = Instant::now() + Duration::from_secs(5);
    kill_process(run.pid(), Signal::TERM).unwrap();
    let status = run.wait(deadline);
    assert_eq!(status.signal(), Some(Signal::TERM.as_raw()), "{status:?}");
    for &pid in &run.sleeps {
        while alive(pid) {
            assert!(Instant::now() < deadline, "agent sleep {pid} alive");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    std::thread::sleep(Duration::from_millis(200));
    assert!(alive(detached), "the detached sleep was killed");
}

/// The run's main thread sees the agent die (a group signal kills it at
/// once) before the guard thread kills the process: [`checkpoint`] after
/// the wait parks it, so it never goes on to write anything.
#[test]
fn checkpoint_stops_the_main_thread() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("t.state");
    let marker = dir.path().join("went-on");
    std::fs::write(&state, "1\n").unwrap();
    let mut run = Run::start(&state, &["--main-checkpoint", marker.to_str().unwrap()]);

    kill_process_group(run.pid(), Signal::TERM).unwrap();
    let status = run.wait(Instant::now() + Duration::from_secs(5));
    assert_eq!(status.signal(), Some(Signal::TERM.as_raw()), "{status:?}");
    assert!(
        !marker.exists(),
        "the main thread went on past checkpoint()"
    );
    assert!(!state.exists(), "state kept");
}

/// Under `nohup` SIGHUP arrives ignored, and a background job of a
/// non-interactive shell starts with SIGINT ignored; the guard leaves either
/// so, as bash cannot trap an ignored signal: it does nothing, TERM still
/// works.
fn inherited_ignored_stays_ignored(sig: Signal) {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("t.state");
    std::fs::write(&state, "1\n").unwrap();
    let mut command = example_command();
    let raw = sig.as_raw();
    // SAFETY: `signal(2)` is async-signal-safe and touches no parent memory.
    unsafe {
        command.pre_exec(move || {
            libc::signal(raw, libc::SIG_IGN);
            Ok(())
        });
    }
    let with_timeout = has_timeout();
    let line = if with_timeout { AGENT_LINE } else { PLAIN_LINE };
    let mut run = Run::spawn(command, &state, &[], line, with_timeout);

    kill_process(run.pid(), sig).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(run.child.try_wait().unwrap().is_none(), "{sig:?} killed it");
    assert!(state.exists(), "{sig:?} removed the state");

    kill_process(run.pid(), Signal::TERM).unwrap();
    let status = run.wait(Instant::now() + Duration::from_secs(5));
    assert_eq!(status.signal(), Some(Signal::TERM.as_raw()), "{status:?}");
    assert!(!state.exists(), "TERM kept the state");
}

#[test]
fn inherited_ignored_hup_stays_ignored() {
    inherited_ignored_stays_ignored(Signal::HUP);
}

#[test]
fn inherited_ignored_int_stays_ignored() {
    inherited_ignored_stays_ignored(Signal::INT);
}
