//! G0 shared-project scenarios end to end (spec §7), on the harness in
//! `support/g0.rs`.
#[macro_use]
mod support;

use ai_core::run::{Deferral, Review, RunOutcome};
use ai_core::sweep::SweepOutcome;
use ai_core::taskfile::retries_from_task;
use support::g0::*;

#[test]
fn dependency_chain_runs_in_order() {
    let g = G0::new("", &[WORK, PASS, WORK, PASS, WORK, PASS]);
    // Oldest first would be c, then b: only the chain orders them.
    let a = g.task("a", "", 3_000);
    let b = g.task("b", "\n## Depends-on\na\n", 2_000);
    let c = g.task("c", "\n## Depends-on\nb\n", 1_000);

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events(),
        [
            ("a".into(), completed()),
            ("b".into(), completed()),
            ("c".into(), completed()),
        ]
    );
    let archived = g.archived();
    let order: Vec<&str> = archived.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(order, ["a", "b", "c"], "done/ pairs: {:?}", g.done());
    let stamps: std::collections::BTreeSet<_> = archived.iter().map(|(ts, _)| ts).collect();
    assert_eq!(stamps.len(), 3, "one minute per run: {archived:?}");
    for ((ts, name), body) in archived.iter().zip([&a, &b, &c]) {
        assert_eq!(g.read(&format!("done/{ts}_{name}.task.md")), *body);
        assert!(g.path(&format!("done/{ts}_{name}.md")).is_file());
    }
    let prompts = g.work_prompts();
    assert_eq!(prompts.len(), 3);
    for (p, name) in prompts.iter().zip(["a", "b", "c"]) {
        assert!(p.contains(&format!("Do {name}.")), "{name}: {p}");
    }
    let log = g.read("DONE.md");
    let at = |t: &str| log.find(&format!(" - {t}\n")).expect(t);
    assert!(at("a") < at("b") && at("b") < at("c"), "{log}");
    assert_eq!(log.matches("**Status:** completed\n").count(), 3);
    g.no_state_files();
}

#[test]
fn fail_retry_with_feedback_then_pass() {
    let g = G0::new("", &[WORK, FAIL, WORK, PASS]);
    let t = g.task("t", "", 1_000);

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events(),
        [
            ("t".into(), RunOutcome::Requeued { retry: 1 }),
            ("t".into(), completed()),
        ]
    );
    let feedback = format!("\n## Evaluator Feedback (Attempt 1)\n\n{FAIL_REPORT}\n");
    let prompts = g.work_prompts();
    assert_eq!(prompts.len(), 2);
    assert!(!prompts[0].contains("## Evaluator Feedback (Attempt 1)"));
    assert!(
        prompts[1].contains(&feedback),
        "second work prompt: {}",
        prompts[1]
    );
    // The archived task: the feedback, and the retry counted once.
    let archived = g.archived();
    assert_eq!(archived.len(), 1);
    let task = g.read(&format!("done/{}_t.task.md", archived[0].0));
    assert!(task.starts_with(&t), "{task}");
    assert!(task.contains(&feedback));
    assert_eq!(retries_from_task(&task), Some(1));
    let log = g.read("DONE.md");
    assert!(log.contains("**Status:** requeued (retry 1/3)\n"), "{log}");
    assert!(log.ends_with(&format!(
        "**Status:** completed\n**Result:** `{}`\n\n",
        g.path(&format!("done/{}_t.md", archived[0].0)).display()
    )));
    g.no_state_files();
}

#[test]
fn retries_spent_parks_in_review_and_blocks_dependent() {
    let g = G0::new("max_retries=1\n", &[WORK, FAIL, WORK, FAIL]);
    g.task("a", "", 2_000);
    let b = g.task("b", "\n## Depends-on\na\n", 1_000);

    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [
            ("a".into(), RunOutcome::Requeued { retry: 1 }),
            ("a".into(), RunOutcome::NeedsReview(Review::RetriesSpent)),
        ]
    );
    assert_eq!(g.fx.calls().len(), 4, "work and grading, twice; no more");
    let parked = g.read("review/a.md");
    assert!(
        parked.contains("## Evaluator Feedback (Attempt 1)"),
        "{parked}"
    );
    assert_eq!(retries_from_task(&parked), Some(1));
    // The final verdict goes to the last report, one per run.
    let reports = g.done();
    assert_eq!(reports.len(), 2, "{reports:?}");
    assert!(reports.iter().all(|f| f.ends_with("_a.md")));
    let last = g.read(&format!("done/{}", reports[1]));
    assert!(
        last.ends_with(&format!(
            "\n---\n\n## Evaluator Feedback (Final Attempt)\n\n{FAIL_REPORT}"
        )),
        "{last}"
    );
    assert_eq!(g.proposals.0.borrow().as_slice(), ["a"]);
    // The dependent never runs while its dependency waits in review/.
    assert_eq!(g.read("inbox/b.md"), b);
    assert!(g.archived().is_empty());
    assert!(!g.path("inbox/a.md").exists());
    assert!(
        g.read("DONE.md")
            .contains("**Status:** NEEDS REVIEW (failed after 1 retries)\n")
    );
    // Later sweeps change nothing.
    advance(60);
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(g.events().len(), 2);
    g.no_state_files();
}

#[test]
fn auth_failure_pauses_one_runner_only() {
    let g = G0::new("", &[AUTH_FAIL, WORK, PASS, WORK, PASS]);
    let a = g.task("a", "", 1_000);
    let b = g.task("b", "\n## Runner\nbeta\n", 2_000);
    let marker = g.path(".auth-cooldown-alpha");

    // alpha fails to authenticate; beta's task is claimed by the very next
    // sweep; then the queue idles while alpha is paused.
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    {
        let ev = g.events.borrow();
        assert_eq!(ev.len(), 2, "{ev:?}");
        assert_eq!((ev[0].task.as_str(), ev[0].runner.as_str()), ("a", "alpha"));
        assert_eq!(ev[0].outcome, RunOutcome::Deferred(Deferral::AuthFailure));
        assert_eq!((ev[1].task.as_str(), ev[1].runner.as_str()), ("b", "beta"));
        assert_eq!(ev[1].outcome, completed());
        assert_eq!(ev[1].sweep, ev[0].sweep + 1);
    }
    assert!(marker.is_file());
    assert!(!g.path(".auth-cooldown-beta").exists());
    assert_eq!(g.read("inbox/a.md"), a, "the deferral burns no retry");

    // The cooldown runs out on the fake clock: alpha resumes on its own.
    advance(COOLDOWN_MIN);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    let ev = g.events();
    assert_eq!(ev.len(), 3);
    assert_eq!(ev[2], ("a".into(), completed()));
    assert!(!marker.exists(), "a successful call clears the marker");
    assert_eq!(g.fx.calls().len(), 5);
    let archived = g.archived();
    let names: Vec<&str> = archived.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(names, ["b", "a"]);
    let a_ts = &archived[1].0;
    assert_eq!(g.read(&format!("done/{a_ts}_a.task.md")), a);
    let b_ts = &archived[0].0;
    assert_eq!(g.read(&format!("done/{b_ts}_b.task.md")), b);
    assert!(
        g.read("DONE.md")
            .contains("**Status:** DEFERRED (auth failure — not counted as retry)\n")
    );
    g.no_state_files();
}

#[test]
fn grader_down_then_grade_only_resume_never_reruns() {
    let g = G0::new("eval_runner=beta\n", &[WORK, AUTH_FAIL, PASS]);
    let t = g.task("t", "", 1_000);
    let marker = g.path(".auth-cooldown-beta");

    // The work is done, the grader cannot authenticate: the report waits.
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [("t".into(), RunOutcome::Deferred(Deferral::GraderAuth))]
    );
    assert!(marker.is_file());
    assert!(!g.path(".auth-cooldown-alpha").exists());
    let waiting = g.read("inbox/t.md");
    assert!(waiting.starts_with(&t));
    assert!(waiting.contains("\n## Awaiting-Eval\n"), "{waiting}");
    assert_eq!(retries_from_task(&waiting), None, "no retry burned");
    let reports: Vec<String> = g
        .done()
        .into_iter()
        .filter(|f| f.ends_with("_t.md"))
        .collect();
    assert_eq!(reports.len(), 1);

    // Once the grader's cooldown is over, the next claim grades only.
    advance(COOLDOWN_MIN);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events()[1],
        (
            "t".into(),
            RunOutcome::Completed {
                grade_only: true,
                agent_status: 0
            }
        )
    );
    assert_eq!(g.fx.calls().len(), 3, "two grading calls, one work call");
    let runners: Vec<String> = g.fx.calls().into_iter().map(|c| c.runner).collect();
    assert_eq!(
        runners,
        ["alpha", "beta", "beta"],
        "work on alpha, grading on beta"
    );
    assert_eq!(g.work_prompts().len(), 1, "the task never runs twice");
    // The pair keeps the first run's timestamp.
    let stem = reports[0].strip_suffix(".md").unwrap();
    assert_eq!(g.done(), [reports[0].clone(), format!("{stem}.task.md")]);
    // Stripping `## Awaiting-Eval` keeps the blank line before it, as bash.
    let archived = g.read(&format!("done/{stem}.task.md"));
    assert_eq!(archived, format!("{t}\n"));
    assert!(
        g.read(&format!("done/{}", reports[0]))
            .contains("execution was not repeated")
    );
    // Quirk: a successful grade never removes the grader's marker (bash
    // touches `EVAL_COOLDOWN_FILE` but has no `rm` for it); it only ages out.
    assert!(marker.is_file());
    g.no_state_files();
}
