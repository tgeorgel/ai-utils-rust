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
