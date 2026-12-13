//! The seams the `ai` binary plugs into: the grader, the exit-status
//! reading, and the spawner's announcement.
#[macro_use]
mod support;

use ai_core::ctx::Ctx;
use ai_core::eval::{EvalArgs, EvalCode, Evaluation};
use ai_core::run::grader::Grader;
use ai_core::run::{Review, RunArgs, RunDeps, RunOutcome, run};
use ai_core::sweep::{Claimed, Spawner};
use pretty_assertions::assert_eq;
use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};
use support::launcher::Fixture;
use support::run::{LogNotifier, Proposals, fixed_now};

#[test]
fn from_status_table() {
    use EvalCode::*;
    for (status, want) in [
        (0, Pass),
        (1, Fail),
        (2, NothingToGrade),
        (3, Inconclusive),
        (4, TestTimeout),
        (5, Unsatisfiable),
        (6, Pass),
        (7, Pass),
        (127, Pass),
        (-1, Pass),
    ] {
        assert_eq!(EvalCode::from_status(status), want, "status {status}");
    }
}

/// Always answers the same verdict, and counts its calls.
struct Fake(Cell<u32>);

impl Grader for Fake {
    fn grade(&self, _: &Ctx, _: &EvalArgs, _: &mut dyn Write) -> Evaluation {
        self.0.set(self.0.get() + 1);
        Evaluation {
            code: EvalCode::Unsatisfiable,
            report: Some("## Unsatisfiable Criteria\n- x\n\nVERDICT: UNSATISFIABLE\n".into()),
            limit: None,
        }
    }
}

/// A run on the stub provider graded by [`Fake`]: the outcome, the
/// fixture, the grader's calls and the proposals launched.
fn graded_run(config: &str) -> (RunOutcome, Fixture, u32, Vec<String>) {
    let fx = Fixture::new();
    let cfg = fx.config(config);
    fx.script_provider("alpha");
    fx.respond(1, 0, None, "done");
    let inbox = fx.task("t", "# t\n", 1_000);
    std::fs::create_dir_all(fx.tasks().join("run")).unwrap();
    let task = fx.tasks().join("run/t.md");
    std::fs::rename(inbox, &task).unwrap();

    let ctx = support::eval::ctx(&fx, &cfg);
    let (notifier, proposals, grader) = (
        LogNotifier::default(),
        Proposals::default(),
        Fake(Cell::new(0)),
    );
    let deps = RunDeps {
        notifier: &notifier,
        proposals: &proposals,
        grader: &grader,
        now: &fixed_now,
        local_time: &support::utc_local,
        project_lock_wait: None,
        checkpoint: &|| {},
    };
    let args = RunArgs {
        task_file: &task,
        runner_flag: None,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let o = run(&ctx, &args, &deps, &mut out, &mut err);
    let calls = grader.0.get();
    let launched = proposals.0.take();
    (o, fx, calls, launched)
}

#[test]
fn run_grades_through_the_injected_grader() {
    let (o, fx, calls, launched) = graded_run("default_runner=alpha\nsuggest_enabled=0\n");
    assert_eq!(o, RunOutcome::NeedsReview(Review::Unsatisfiable));
    assert_eq!(calls, 1);
    assert!(fx.tasks().join("review/t.md").is_file());
    assert_eq!(launched, ["t"]);

    let (o, fx, calls, launched) =
        graded_run("default_runner=alpha\nsuggest_enabled=0\nreview_proposals=0\n");
    assert_eq!(o, RunOutcome::NeedsReview(Review::Unsatisfiable));
    assert_eq!(calls, 1);
    assert!(fx.tasks().join("review/t.md").is_file());
    assert!(launched.is_empty());
}

struct Tmux;

impl Spawner for Tmux {
    fn spawn(&self, _: &Claimed) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn announce_default_is_bash() {
    let tree = Path::new("/t/tasks");
    let c = Claimed {
        task_file: tree.join("run/first.md"),
        runner: "beta".into(),
        session: "ai-beta-first".into(),
    };
    let mut out = Vec::new();
    Tmux.announce(&c, &tree.join("done"), &mut out);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Task 'first' started in tmux session 'ai-beta-first' (runner: beta).\n\
         Monitor : tmux attach -t ai-beta-first\n\
         Result  : /t/tasks/done/*_first.md\n"
    );
    let _: PathBuf = c.task_file;
}

/// A run on the stub provider, graded in-process, with a checkpoint that
/// records at each call whether `DONE.md` exists and whether the task is
/// still in `run/`: the outcome and those snapshots.
fn checkpointed_run(
    config: &str,
    task: &str,
    responses: &[&str],
) -> (RunOutcome, Vec<(bool, bool)>) {
    let fx = Fixture::new();
    let cfg = fx.config(config);
    fx.script_provider("alpha");
    for (n, text) in responses.iter().enumerate() {
        fx.respond(n + 1, 0, None, text);
    }
    let inbox = fx.task("t", task, 1_000);
    std::fs::create_dir_all(fx.tasks().join("run")).unwrap();
    let file = fx.tasks().join("run/t.md");
    std::fs::rename(inbox, &file).unwrap();

    let ctx = support::eval::ctx(&fx, &cfg);
    let (notifier, proposals) = (LogNotifier::default(), Proposals::default());
    let seen = std::cell::RefCell::new(Vec::new());
    let checkpoint = || {
        seen.borrow_mut()
            .push((fx.tasks().join("DONE.md").exists(), file.exists()));
    };
    let deps = RunDeps {
        notifier: &notifier,
        proposals: &proposals,
        grader: &ai_core::run::grader::InProcess,
        now: &fixed_now,
        local_time: &support::utc_local,
        project_lock_wait: None,
        checkpoint: &checkpoint,
    };
    let args = RunArgs {
        task_file: &file,
        runner_flag: None,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let o = run(&ctx, &args, &deps, &mut out, &mut err);
    (o, seen.take())
}

const CHECKED_TASK: &str =
    "# t\n\n## Project\ndemo\n\n## Test Command\ntrue\n\n## Acceptance Criteria\n- x\n";

/// The checkpoints before the work phase: the provider's load and its
/// model alias (each a child of a shell provider).
const PRELUDE: usize = 2;

/// The checkpoints of the work phase: the prompt (the provider's preamble),
/// the call, each reading of its captures (auth, usage limit, empty
/// response), and the report body (its usage table).
const WORK: usize = 6;

/// The checkpoint follows every child wait, and every one before the run
/// writes `DONE.md` or moves the task comes before those writes: the
/// provider's load and model alias, the work phase, the test command, the grader's call, the grading's return, then
/// (after the log line, before the archive) the suggester's call and its
/// reading.
#[test]
fn checkpoint_follows_every_child_wait_on_a_pass() {
    let (o, seen) = checkpointed_run(
        "default_runner=alpha\n",
        CHECKED_TASK,
        &["done", "- [PASS] x: yes\n\nVERDICT: PASS\n", "NONE"],
    );
    assert_eq!(
        o,
        RunOutcome::Completed {
            grade_only: false,
            agent_status: 0
        }
    );
    // The suggester's two, then the closing notification's, after the
    // archive.
    let mut want = vec![(false, true); PRELUDE + WORK + 3];
    want.extend([(true, true), (true, true), (true, false)]);
    assert_eq!(seen, want);
}

/// A second failure: the load and alias, the work phase, the test command, the grader's call,
/// the grading's return, and the strategy pass and its reading, all before
/// the requeue.
#[test]
fn checkpoint_follows_every_child_wait_on_a_failure() {
    let task = format!("{CHECKED_TASK}\n## Retries\n1\n");
    let (o, seen) = checkpointed_run(
        "default_runner=alpha\nsuggest_enabled=0\n",
        &task,
        &["done", "- [FAIL] x: no\n\nVERDICT: FAIL\n", "another way"],
    );
    assert_eq!(o, RunOutcome::Requeued { retry: 2 });
    // Then the notification's, after the log line and the requeue.
    let mut want = vec![(false, true); PRELUDE + WORK + 5];
    want.push((true, false));
    assert_eq!(seen, want);
}

/// The deferral branches of the work phase: each reading of the captures
/// the run makes before it writes is followed by a checkpoint (the auth and
/// limit branches read the response text again for the report), and so is
/// the closing notification, after the requeue.
#[test]
fn checkpoint_pins_the_work_deferrals() {
    use support::run::{before_then, case, checkpoints};
    let task = "# t\n";
    let after = [(true, false)];
    // Load, alias, prompt, call, auth; the text for the report.
    let (o, seen) = checkpoints(&case(task, vec![(1, Some("STUB-AUTH-FAIL"), "")]));
    assert_eq!(o, RunOutcome::Deferred(ai_core::run::Deferral::AuthFailure));
    assert_eq!(seen, before_then(PRELUDE + 3 + 1, &after), "auth");
    // ... then the limit; the text for the report.
    let (o, seen) = checkpoints(&case(task, vec![(1, None, "limit=\n")]));
    assert_eq!(
        o,
        RunOutcome::Deferred(ai_core::run::Deferral::UsageLimit { reset: None })
    );
    assert_eq!(seen, before_then(PRELUDE + 4 + 1, &after), "limit");
    // ... then the empty-response check.
    let (o, seen) = checkpoints(&case(task, vec![(1, None, "")]));
    assert_eq!(
        o,
        RunOutcome::Deferred(ai_core::run::Deferral::Interrupted { status: 1 })
    );
    assert_eq!(seen, before_then(PRELUDE + 5, &after), "silent");
}
