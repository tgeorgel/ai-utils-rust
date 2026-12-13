//! `run`: the state guard, the log entry, the exit codes, the clock reads,
//! and the aborts that need no bash reference.
#[macro_use]
mod support;

use ai_core::run::log::entry;
use ai_core::run::{Deferral, Review, RunOutcome, StateGuard, exit_code};
use ai_core::tree::Tree;
use chrono::{Duration as Minutes, NaiveDateTime};
use pretty_assertions::assert_eq;
use std::cell::Cell;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use support::launcher::Fixture;
use support::run::{LogNotifier, Proposals, fixed_now};

#[test]
fn state_guard_removes_on_panic() {
    let tmp = tempfile::tempdir().unwrap();
    let tree = Tree::new(tmp.path());
    std::fs::create_dir_all(tree.run()).unwrap();
    let state = tree.run().join("t.state");
    let r = std::panic::catch_unwind(|| {
        let guard = StateGuard::new(&tree, "t");
        std::fs::write(guard.path(), "task=t\n").unwrap();
        assert!(state.exists());
        panic!("mid-run");
    });
    assert!(r.is_err());
    assert!(!state.exists());
}

#[test]
fn state_guard_tolerates_a_missing_file() {
    let tmp = tempfile::tempdir().unwrap();
    drop(StateGuard::new(&Tree::new(tmp.path()), "t"));
}

#[test]
fn log_entry_shapes() {
    let now = fixed_now();
    assert_eq!(
        entry(now, "t", "alpha", None, None, "DEFERRED (x)", None),
        "## 2026-12-06 09:41 - t\n\n**Runner:** alpha\n**Status:** DEFERRED (x)\n\n"
    );
    assert_eq!(
        entry(
            now,
            "t",
            "alpha",
            Some("beta"),
            Some("ai/t"),
            "completed",
            Some(Path::new("/d/x.md"))
        ),
        "## 2026-12-06 09:41 - t\n\n**Runner:** alpha\n**Graded by:** beta\n**Branch:** ai/t\n**Status:** completed\n**Result:** `/d/x.md`\n\n"
    );
}

#[test]
fn exit_codes() {
    let zero = [
        RunOutcome::Completed {
            grade_only: false,
            agent_status: 3,
        },
        RunOutcome::Requeued { retry: 1 },
        RunOutcome::Deferred(Deferral::ProjectBusy),
        RunOutcome::Deferred(Deferral::AuthFailure),
        RunOutcome::Deferred(Deferral::Interrupted { status: 124 }),
        RunOutcome::Deferred(Deferral::GraderAuth),
        RunOutcome::Deferred(Deferral::TestTimeout),
        RunOutcome::Deferred(Deferral::UsageLimit { reset: None }),
        RunOutcome::Deferred(Deferral::GraderUsageLimit { reset: None }),
    ];
    for o in zero {
        assert_eq!(exit_code(&o), 0, "{o:?}");
    }
    let one = [
        RunOutcome::NeedsReview(Review::IsolationRefused("x".into())),
        RunOutcome::NeedsReview(Review::Unsatisfiable),
        RunOutcome::NeedsReview(Review::RetriesSpent),
        RunOutcome::NotFound,
        RunOutcome::NoRunner,
        RunOutcome::ProviderLoad("x".into()),
        RunOutcome::Aborted {
            message: "x".into(),
            status: 1,
        },
    ];
    for o in one {
        assert_eq!(exit_code(&o), 1, "{o:?}");
    }
    // A stop exits with the failing command's status, as bash's `set -e`.
    let git = RunOutcome::Aborted {
        message: "x".into(),
        status: 128,
    };
    assert_eq!(exit_code(&git), 128);
}

const CONFIG: &str = "default_runner=alpha\nsuggest_enabled=0\n";

/// A tree with the `script.sh` provider and `t.md` in `run/`.
fn fixture(task: &str, provider_extra: &str) -> (Fixture, String, PathBuf) {
    let fx = Fixture::new();
    let cfg = fx.config(CONFIG);
    fx.script_provider("alpha");
    let pf = fx.root().join("app/providers/alpha.sh");
    let mut text = std::fs::read_to_string(&pf).unwrap();
    text.push_str(provider_extra);
    std::fs::write(&pf, text).unwrap();
    let inbox = fx.task("t", task, 1_000);
    std::fs::create_dir_all(fx.tasks().join("run")).unwrap();
    let task = fx.tasks().join("run/t.md");
    std::fs::rename(inbox, &task).unwrap();
    (fx, cfg, task)
}

fn run_with(
    fx: &Fixture,
    cfg: &str,
    task: &Path,
    now: &dyn Fn() -> NaiveDateTime,
) -> (RunOutcome, String, String) {
    let ctx = support::eval::ctx(fx, cfg);
    let notifier = LogNotifier::default();
    let proposals = Proposals::default();
    let deps = ai_core::run::RunDeps {
        notifier: &notifier,
        proposals: &proposals,
        grader: &ai_core::run::grader::InProcess,
        now,
        local_time: &support::utc_local,
        project_lock_wait: None,
        checkpoint: &|| {},
    };
    let args = ai_core::run::RunArgs {
        task_file: task,
        runner_flag: None,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let o = ai_core::run::run(&ctx, &args, &deps, &mut out, &mut err);
    (
        o,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// Each bash `date` call is its own clock read: the result file's name
/// (first), `started=` (second), `**Started:**`, `**Deferred:**`, and the
/// `DONE.md` heading.
#[test]
fn clock_read_at_every_date_call() {
    let see_state = r#"
eval "script_$(declare -f ai_run)"
ai_run() { cp "$stub_dir/../tasks/run/t.state" "$stub_dir/state.seen"; script_ai_run "$@"; }
"#;
    let (fx, cfg, task) = fixture("# t\n", see_state);
    fx.respond(1, 137, None, "");
    let n = Cell::new(0i64);
    let now = || {
        let t = fixed_now() + Minutes::minutes(n.get());
        n.set(n.get() + 1);
        t
    };
    let (o, _, _) = run_with(&fx, &cfg, &task, &now);
    assert_eq!(
        o,
        RunOutcome::Deferred(Deferral::Interrupted { status: 137 })
    );
    let result = std::fs::read_to_string(fx.tasks().join("done/2026-12-06_09-41_t.md")).unwrap();
    assert!(
        result.contains("**Started:** 2026-12-06 09:43\n"),
        "{result}"
    );
    assert!(
        result.contains("**Deferred:** 2026-12-06 09:44 "),
        "{result}"
    );
    let state = std::fs::read_to_string(fx.root().join("script/state.seen")).unwrap();
    assert!(state.ends_with("started=2026-12-06 09:42:00\n"), "{state}");
    let log = std::fs::read_to_string(fx.tasks().join("DONE.md")).unwrap();
    assert!(log.starts_with("## 2026-12-06 09:45 - t\n"), "{log}");
    assert_eq!(n.get(), 5);
}

/// The clock reads through grading, in bash order: the result file's name,
/// `started=`, `**Started:**`, `**Finished:**`, then the `DONE.md` heading
/// of the verdict. The archive reuses the first read (`TIMESTAMP`).
#[test]
fn clock_read_at_every_date_call_through_grading() {
    let (fx, cfg, task) = fixture("# t\n", "");
    fx.respond(1, 0, None, "done\n");
    let n = Cell::new(0i64);
    let now = || {
        let t = fixed_now() + Minutes::minutes(n.get());
        n.set(n.get() + 1);
        t
    };
    let (o, _, _) = run_with(&fx, &cfg, &task, &now);
    assert!(matches!(o, RunOutcome::Completed { .. }), "{o:?}");
    let done = fx.tasks().join("done");
    let result = std::fs::read_to_string(done.join("2026-12-06_09-41_t.md")).unwrap();
    assert!(
        result.contains("**Started:** 2026-12-06 09:43\n"),
        "{result}"
    );
    assert!(
        result.ends_with("**Finished:** 2026-12-06 09:44\n"),
        "{result}"
    );
    let log = std::fs::read_to_string(fx.tasks().join("DONE.md")).unwrap();
    assert!(log.starts_with("## 2026-12-06 09:45 - t\n"), "{log}");
    assert!(done.join("2026-12-06_09-41_t.task.md").is_file());
    assert_eq!(n.get(), 5);

    // A grade-only resume: the name read, `started=`, `**Re-graded:**`,
    // then the verdict's heading.
    let (fx, cfg, task) = fixture("# t\n\n## Awaiting-Eval\n2026-01-02_03-04_t.md\n", "");
    let done = fx.tasks().join("done");
    std::fs::create_dir_all(&done).unwrap();
    std::fs::write(done.join("2026-01-02_03-04_t.md"), "# t\n").unwrap();
    n.set(0);
    let (o, _, _) = run_with(&fx, &cfg, &task, &now);
    assert!(matches!(o, RunOutcome::Completed { .. }), "{o:?}");
    let report = std::fs::read_to_string(done.join("2026-01-02_03-04_t.md")).unwrap();
    assert!(
        report.contains("**Re-graded:** 2026-12-06 09:43 "),
        "{report}"
    );
    let log = std::fs::read_to_string(fx.tasks().join("DONE.md")).unwrap();
    assert!(log.starts_with("## 2026-12-06 09:44 - t\n"), "{log}");
    assert_eq!(n.get(), 4);
}

/// An unreadable task file: bash's `PROJECT=$(project_from_task …)` fails
/// (awk cannot open it) and `set -e` stops the run there, after the state
/// file was written. Needs a non-root user: root reads it anyway.
#[test]
fn unreadable_task_file_aborts_before_the_agent() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: running as root, the file stays readable");
        return;
    }
    let (fx, cfg, task) = fixture("# t\n", "");
    fx.respond(1, 0, None, "done\n");
    std::fs::set_permissions(&task, std::fs::Permissions::from_mode(0o000)).unwrap();
    let (o, _, err) = run_with(&fx, &cfg, &task, &fixed_now);
    std::fs::set_permissions(&task, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(o, RunOutcome::Aborted { .. }), "{o:?}");
    assert!(err.starts_with("ai-task: "), "{err}");
    assert!(fx.calls().is_empty());
    assert!(task.exists());
    assert!(!fx.tasks().join("run/t.state").exists());
    assert!(!fx.tasks().join("done").read_dir().unwrap().any(|_| true));
}

/// What a signal does to bash's state file (`trap 'rm -f "$STATE_FILE"'
/// EXIT`), measured with the agent call sleeping. 1c matches this.
///
/// Measured on Linux (`scripts/test-linux`, bash 5), SIGHUP and SIGTERM,
/// each sent to the `ai-task` pid alone and to its process group:
/// - bash exits at once, without waiting for the agent call to end;
/// - its EXIT trap runs: `run/<task>.state` is removed;
/// - it then dies by the signal itself (wait status: killed by HUP/TERM);
/// - the task file stays in `run/`: no requeue, no log line, no
///   notification;
/// - signalled alone, its agent child is left running (orphaned); the
///   group signal ends it too.
#[test]
fn bash_state_file_on_sighup_and_sigterm() {
    bashref_test!();
    use rustix::process::{Signal, kill_process, kill_process_group};
    use std::os::unix::process::ExitStatusExt;
    let sleeper = r#"
ai_run() { : > "$stub_dir/started"; sleep 20; }
"#;
    for sig in [Signal::HUP, Signal::TERM] {
        for group in [false, true] {
            let what = format!("{sig:?} group={group}");
            let (fx, _, task) = fixture("# t\n", sleeper);
            let mut cmd = fx.command("ai-task", &["--run", task.to_str().unwrap()], &[]);
            cmd.process_group(0)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let mut child = spawn_retrying(&mut cmd);
            let pid = rustix::process::Pid::from_child(&child);
            let started = fx.root().join("script/started");
            let t0 = Instant::now();
            while !started.exists() {
                assert!(
                    t0.elapsed() < Duration::from_secs(10),
                    "agent never started"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(fx.tasks().join("run/t.state").exists());
            let t1 = Instant::now();
            if group {
                kill_process_group(pid, sig).unwrap();
            } else {
                kill_process(pid, sig).unwrap();
            }
            let status = child.wait().unwrap();
            let waited = t1.elapsed();
            // Let a group signal reach every member before looking.
            std::thread::sleep(Duration::from_millis(200));
            let orphan = live_members(pid.as_raw_nonzero().get()) > 0;
            let _ = kill_process_group(pid, Signal::KILL);

            assert!(
                waited < Duration::from_secs(15),
                "{what}: waited for the agent"
            );
            assert_eq!(status.signal(), Some(sig.as_raw()), "{what}: {status:?}");
            assert!(
                !fx.tasks().join("run/t.state").exists(),
                "{what}: state kept"
            );
            assert!(task.exists(), "{what}: task moved");
            assert!(!fx.tasks().join("DONE.md").exists(), "{what}: logged");
            assert_eq!(orphan, !group, "{what}: agent child still running");
        }
    }
}

/// Processes of group `pgid` that are not zombies, from `/proc` (Linux).
fn live_members(pgid: i32) -> usize {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("stat")).ok())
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

/// `cmd.spawn()`, retried on ETXTBSY like `launcher::output_retrying`.
fn spawn_retrying(cmd: &mut std::process::Command) -> std::process::Child {
    const ETXTBSY: i32 = 26;
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) && tries < 50 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            r => return r.expect("spawn ai-task"),
        }
    }
}

/// A grade-only resume: the report named by `## Awaiting-Eval` exists, so
/// the work phase is skipped. The report gets the `Re-graded` note, the
/// section is stripped, and the provider is not called. With nothing to
/// grade it passes, and the task is archived under the report's timestamp.
#[test]
fn grade_only_resume_skips_the_work_phase() {
    let (fx, cfg, task) = fixture(
        "# t\n\n## Awaiting-Eval\n2026-01-02_03-04_t.md\n\n## Notes\nx\n",
        "",
    );
    let done = fx.tasks().join("done");
    std::fs::create_dir_all(&done).unwrap();
    let report = done.join("2026-01-02_03-04_t.md");
    std::fs::write(&report, "# t\n\nold report\n").unwrap();
    let (o, out, err) = run_with(&fx, &cfg, &task, &fixed_now);
    assert_eq!(
        o,
        RunOutcome::Completed {
            grade_only: true,
            agent_status: 0
        }
    );
    assert_eq!(
        out,
        format!(
            "Grade-only resume: report already exists, skipping execution ({})\n",
            report.display()
        )
    );
    assert_eq!(err, "");
    assert_eq!(
        std::fs::read_to_string(&report).unwrap(),
        "# t\n\nold report\n\n---\n\n**Re-graded:** 2026-12-06 09:41 — execution was not repeated (grading had been deferred).\n"
    );
    assert!(!task.exists());
    assert_eq!(
        std::fs::read_to_string(done.join("2026-01-02_03-04_t.task.md")).unwrap(),
        "# t\n\n## Notes\nx\n"
    );
    assert!(fx.calls().is_empty());
    let mut names: Vec<_> = std::fs::read_dir(&done)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["2026-01-02_03-04_t.md", "2026-01-02_03-04_t.task.md"]
    );
    assert!(!fx.tasks().join("run/t.state").exists());
}

/// The model is read after the project lock wait, as bash's
/// `model_from_task` reads the file then: a `## Model` written while the
/// run waits is the one used.
#[test]
fn model_read_after_the_lock_wait() {
    let (fx, cfg, task) = fixture("# t\n\n## Project\ndemo\n", "");
    std::fs::create_dir_all(fx.tasks().join("projects")).unwrap();
    std::fs::write(fx.tasks().join("projects/demo.md"), "# demo\n").unwrap();
    fx.respond(1, 137, None, "");
    let lock = fx.tasks().join(".locks/demo.lock");
    let held = ai_core::locks::lock_exclusive(&lock, Duration::ZERO).unwrap();
    let file = task.clone();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(&file, "# t\n\n## Project\ndemo\n\n## Model\nbig\n").unwrap();
        drop(held);
    });
    let ctx = support::eval::ctx(&fx, &cfg);
    let notifier = LogNotifier::default();
    let proposals = Proposals::default();
    let deps = ai_core::run::RunDeps {
        notifier: &notifier,
        proposals: &proposals,
        grader: &ai_core::run::grader::InProcess,
        now: &fixed_now,
        local_time: &support::utc_local,
        project_lock_wait: Some(Duration::from_secs(10)),
        checkpoint: &|| {},
    };
    let args = ai_core::run::RunArgs {
        task_file: &task,
        runner_flag: None,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let o = ai_core::run::run(&ctx, &args, &deps, &mut out, &mut err);
    writer.join().unwrap();
    assert_eq!(
        o,
        RunOutcome::Deferred(Deferral::Interrupted { status: 137 })
    );
    let calls = fx.calls();
    assert_eq!(calls.len(), 1);
    // script.sh's alias table: `big` is `stub-large`.
    assert_eq!(calls[0].args[0], "stub-large");
}

/// Two report names that differ only by timestamp mask to one key: the
/// masked tree refuses to drop one of them silently.
#[test]
#[should_panic(expected = "masked tree key collision: done/<TS>_t.md")]
fn masked_tree_panics_on_key_collision() {
    let fx = Fixture::new();
    let done = fx.tasks().join("done");
    std::fs::create_dir_all(&done).unwrap();
    std::fs::write(done.join("2026-01-01_00-00_t.md"), "a").unwrap();
    std::fs::write(done.join("2026-12-06_09-41_t.md"), "b").unwrap();
    support::run::masked_tree(&fx);
}
