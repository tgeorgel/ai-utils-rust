//! `run::run` == bash `ai-task --run`, from the evaluation to the end of
//! the run: every grading outcome, the retry counter, the strategy pass,
//! the archive and the proposal launch.
//!
//! Each case builds twin fixtures, as in `run_work_diff`. On top of what
//! that test compares, the proposal launches are compared: the Rust side
//! records them with a fake launcher, the bash side runs a stub `ai-propose`
//! (in the app dir, where bash's `launch_proposal` looks) that appends its
//! argument to a file. bash starts it detached; `bash_side` waits for it.
#[macro_use]
mod support;

use ai_core::run::{Deferral, Review, RunOutcome};
use ai_core::taskfile::retries_from_task;
use pretty_assertions::assert_eq;
use std::path::Path;
use support::launcher::Fixture;
use support::run::{Case, Side, assert_retries_unchanged, bash_side, case, rust_side, setup};

type Response = (i32, Option<&'static str>, &'static str);

/// The agent's report.
const WORK: Response = (0, None, "## Summary\ndone\n");
const PASS: Response = (0, None, "- [PASS] it works: yes\n\nVERDICT: PASS\n");
const FAIL: Response = (
    0,
    None,
    "- [FAIL] it works: no\n## Issues\n- x\nVERDICT: FAIL\n",
);
const UNSAT: Response = (
    0,
    None,
    "- [UNSATISFIABLE] it works: no\n\n## Unsatisfiable Criteria\n- it works: `x` -> 1\n\nVERDICT: UNSATISFIABLE\n",
);
/// The report `ai-eval` writes for `FAIL`.
const FAIL_REPORT: &str = "- [FAIL] it works: no\n## Issues\n- x\nVERDICT: FAIL\n";

const TASK_R0: &str = "# t\n\n## Retries\n0\n\nDo it.\n\n## Acceptance Criteria\n- it works\n";
const TASK_R1: &str = "# t\n\n## Retries\n1\n\nDo it.\n\n## Acceptance Criteria\n- it works\n";
const TASK_R3: &str = "# t\n\n## Retries\n3\n\nDo it.\n\n## Acceptance Criteria\n- it works\n";

const SPLIT: &str = "default_runner=alpha\nsuggest_enabled=0\neval_runner=beta\n";

/// The `ai-propose` stub: appends its argument to `<root>/proposals`.
const PROPOSE_STUB: &str = "#!/bin/bash\nprintf '%s\\n' \"$1\" >> \"$HOME/proposals\"\n";

fn with_propose_stub(fx: &Fixture) {
    let bin = fx.root().join("app/ai-propose");
    std::fs::write(&bin, PROPOSE_STUB).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The bash side's launches. `bash_side` returns once every process bash
/// started has exited, the detached stub included, so the file is final.
fn bash_proposals(fx: &Fixture) -> Vec<String> {
    std::fs::read_to_string(fx.root().join("proposals"))
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

struct Both {
    bash: Side,
    rust: Side,
    outcome: RunOutcome,
    bash_proposals: Vec<String>,
    rust_proposals: Vec<String>,
    bx: Fixture,
    rx: Fixture,
}

fn prepared(c: &Case) -> (Fixture, String, std::path::PathBuf) {
    let (fx, cfg, task) = setup(c);
    with_propose_stub(&fx);
    (fx, cfg, task)
}

fn sides(c: &Case) -> Both {
    let (bx, _, btask) = prepared(c);
    let bash = bash_side(&bx, &btask, None);
    let (rx, cfg, rtask) = prepared(c);
    let (rust, outcome, rust_proposals) = rust_side(&rx, &cfg, &rtask, None, None);
    let bash_proposals = bash_proposals(&bx);
    if matches!(
        outcome,
        RunOutcome::Deferred(_) | RunOutcome::NeedsReview(_)
    ) {
        assert_retries_unchanged(&rust, c);
    }
    Both {
        bash,
        rust,
        outcome,
        bash_proposals,
        rust_proposals,
        bx,
        rx,
    }
}

/// Both sides agree on everything, proposals included.
fn compare(name: &str, c: &Case) -> Both {
    let b = sides(c);
    assert_eq!(b.rust, b.bash, "{name}");
    assert_eq!(b.rust_proposals, b.bash_proposals, "{name}");
    b
}

/// Both sides stop where bash's `set -e` stops: equal but for stderr, which
/// names `needle` on both sides.
fn compare_abort(name: &str, c: &Case, needle: &str) -> Both {
    let mut b = sides(c);
    assert!(
        b.bash.stderr.contains(needle),
        "{name}: bash: {}",
        b.bash.stderr
    );
    assert!(
        b.rust.stderr.contains(needle),
        "{name}: rust: {}",
        b.rust.stderr
    );
    assert!(
        b.rust.stderr.starts_with("ai-task: "),
        "{name}: {}",
        b.rust.stderr
    );
    b.bash.stderr.clear();
    b.rust.stderr.clear();
    assert_eq!(b.rust, b.bash, "{name}");
    assert_eq!(b.rust_proposals, b.bash_proposals, "{name}");
    assert!(
        matches!(b.outcome, RunOutcome::Aborted { .. }),
        "{name}: {:?}",
        b.outcome
    );
    assert_eq!(b.rust.status, 1, "{name}");
    assert!(b.rust.notifications.is_empty(), "{name}");
    b
}

/// The last `DONE.md` entry's status line.
fn last_status(side: &Side) -> &str {
    side.tree["DONE.md"]
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("**Status:** "))
        .expect("a status line")
}

/// The provider of each recorded call, in order.
fn runners(side: &Side) -> Vec<&str> {
    side.calls.iter().map(|c| c.runner.as_str()).collect()
}

fn install_beta(fx: &Fixture) {
    fx.script_provider("beta");
}

#[test]
fn pass_archives_pair_and_logs_completed() {
    bashref_test!();
    let b = compare("pass", &case(TASK_R1, vec![WORK, PASS]));
    assert_eq!(
        b.outcome,
        RunOutcome::Completed {
            grade_only: false,
            agent_status: 0
        }
    );
    let r = &b.rust;
    assert_eq!(r.status, 0);
    assert_eq!(r.calls.len(), 2);
    assert!(r.tree.contains_key("done/<TS>_t.md"));
    assert_eq!(r.tree["done/<TS>_t.task.md"], TASK_R1);
    assert!(!r.tree.contains_key("run/t.md"));
    assert!(!r.tree.contains_key("run/t.state"));
    assert!(r.tree["DONE.md"].ends_with(
        "## <TS> - t\n\n**Runner:** alpha\n**Status:** completed\n**Result:** `<TREE>/tasks/done/<TS>_t.md`\n\n"
    ));
    assert_eq!(
        r.notifications,
        ["ai-task [alpha]: Task Done t completed successfully."]
    );
    assert!(b.rust_proposals.is_empty());
    // The grader's call: the executor is the grader, with its model.
    assert_eq!(r.calls[1].args, ["", "", "2700"]);
}

#[test]
fn pass_with_agent_exit_nonzero_logs_eval_pass() {
    bashref_test!();
    let b = compare(
        "agent_exit_nonzero",
        &case(TASK_R1, vec![(3, None, "## Summary\npartial\n"), PASS]),
    );
    assert_eq!(
        b.outcome,
        RunOutcome::Completed {
            grade_only: false,
            agent_status: 3
        }
    );
    assert_eq!(
        last_status(&b.rust),
        "completed with agent exit 3 (eval PASS)"
    );
    assert!(b.rust.tree.contains_key("done/<TS>_t.task.md"));
}

#[test]
fn nothing_to_grade_counts_as_pass() {
    bashref_test!();
    let b = compare(
        "nothing_to_grade",
        &case("# t\n\n## Retries\n1\n\nDo it.\n", vec![WORK]),
    );
    assert!(matches!(b.outcome, RunOutcome::Completed { .. }));
    assert_eq!(b.rust.calls.len(), 1, "the grader is never called");
    assert_eq!(last_status(&b.rust), "completed");
    assert!(b.rust.tree.contains_key("done/<TS>_t.task.md"));
}

#[test]
fn fail_first_appends_feedback_requeues_retry_1() {
    bashref_test!();
    let b = compare("fail_first", &case(TASK_R0, vec![WORK, FAIL]));
    assert_eq!(b.outcome, RunOutcome::Requeued { retry: 1 });
    let r = &b.rust;
    assert_eq!(r.status, 0);
    assert_eq!(r.calls.len(), 2, "no strategy call");
    let task = &r.tree["inbox/t.md"];
    assert_eq!(
        *task,
        format!(
            "{}\n## Evaluator Feedback (Attempt 1)\n\n{FAIL_REPORT}\n",
            TASK_R0.replace("## Retries\n0", "## Retries\n1")
        )
    );
    assert_eq!(last_status(r), "requeued (retry 1/3)");
    assert_eq!(
        r.notifications,
        ["ai-task [alpha]: Task Requeued t failed evaluation (retry 1/3). Requeued."]
    );
    assert!(b.rust_proposals.is_empty());
}

#[test]
fn fail_second_runs_strategy_and_appends_it() {
    bashref_test!();
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=0\ndefault_model=big\ntask_timeout_min=7\n",
        ..case(
            TASK_R1,
            vec![
                WORK,
                FAIL,
                (0, None, "## Retry Strategy (Attempt 2)\n- try y\n\n"),
            ],
        )
    };
    let b = compare("fail_second", &c);
    assert_eq!(b.outcome, RunOutcome::Requeued { retry: 2 });
    let r = &b.rust;
    assert_eq!(r.calls.len(), 3);
    // The executor's provider and model, no workdir, the task timeout.
    assert_eq!(r.calls[2].args, ["stub-large", "", "420"]);
    assert!(
        r.calls[2]
            .prompt
            .starts_with("STRATEGY MODE: This task has failed evaluation 2 times.")
    );
    assert!(r.tree["inbox/t.md"].ends_with(&format!(
        "## Evaluator Feedback (Attempt 2)\n\n{FAIL_REPORT}\n\n## Retry Strategy (Attempt 2)\n- try y\n"
    )));
    assert_eq!(retries_from_task(&r.tree["inbox/t.md"]), Some(2));
}

#[test]
fn fail_second_empty_strategy_appends_nothing() {
    bashref_test!();
    let b = compare(
        "fail_second_empty",
        &case(TASK_R1, vec![WORK, FAIL, (0, None, "")]),
    );
    assert_eq!(b.outcome, RunOutcome::Requeued { retry: 2 });
    assert_eq!(b.rust.calls.len(), 3);
    assert!(b.rust.tree["inbox/t.md"].ends_with(&format!(
        "## Evaluator Feedback (Attempt 2)\n\n{FAIL_REPORT}\n"
    )));
}

#[test]
fn fail_with_retries_spent_to_review_and_launches_proposal() {
    bashref_test!();
    let b = compare("retries_spent", &case(TASK_R3, vec![WORK, FAIL]));
    assert_eq!(b.outcome, RunOutcome::NeedsReview(Review::RetriesSpent));
    let r = &b.rust;
    assert_eq!(r.status, 1);
    assert_eq!(r.tree["review/t.md"], TASK_R3);
    assert!(r.tree["done/<TS>_t.md"].ends_with(&format!(
        "\n---\n\n## Evaluator Feedback (Final Attempt)\n\n{FAIL_REPORT}"
    )));
    assert_eq!(last_status(r), "NEEDS REVIEW (failed after 3 retries)");
    assert_eq!(
        r.notifications,
        ["-u critical ai-task [alpha]: Needs Review t failed evaluation after 3 retries."]
    );
    assert_eq!(b.rust_proposals, ["t"]);
}

#[test]
fn unsatisfiable_to_review_no_retry_change_launches_proposal() {
    bashref_test!();
    let b = compare("unsatisfiable", &case(TASK_R1, vec![WORK, UNSAT]));
    assert_eq!(b.outcome, RunOutcome::NeedsReview(Review::Unsatisfiable));
    let r = &b.rust;
    assert_eq!(r.status, 1);
    assert_eq!(r.tree["review/t.md"], TASK_R1);
    assert!(r.tree["done/<TS>_t.md"].ends_with(&format!(
        "\n---\n\n## Evaluator (unsatisfiable acceptance criteria)\n\n{}",
        UNSAT.2
    )));
    assert_eq!(
        last_status(r),
        "NEEDS REVIEW (unsatisfiable acceptance criteria — no retry burned)"
    );
    assert_eq!(r.notifications.len(), 1);
    assert!(r.notifications[0].starts_with(
        "-u critical ai-task [alpha]: Unsatisfiable Criteria t cannot pass as written."
    ));
    assert_eq!(b.rust_proposals, ["t"]);
}

#[test]
fn proposals_off_launches_nothing() {
    bashref_test!();
    for (name, task, grader) in [
        ("off_spent", TASK_R3, FAIL),
        ("off_unsatisfiable", TASK_R1, UNSAT),
    ] {
        let c = Case {
            config: "default_runner=alpha\nsuggest_enabled=0\nreview_proposals=0\n",
            ..case(task, vec![WORK, grader])
        };
        let b = compare(name, &c);
        assert!(matches!(b.outcome, RunOutcome::NeedsReview(_)), "{name}");
        assert!(b.rust_proposals.is_empty(), "{name}");
        assert!(b.bash_proposals.is_empty(), "{name}");
    }
}

/// The bash side waits for the detached launch however late it writes:
/// a slow `ai-propose` is still seen, so an empty list means none ran.
#[test]
fn slow_detached_proposal_is_waited_for() {
    bashref_test!();
    let c = case(TASK_R3, vec![WORK, FAIL]);
    let (bx, _, btask) = prepared(&c);
    let slow = format!(
        "#!/bin/bash\nsleep 1\n{}",
        &PROPOSE_STUB["#!/bin/bash\n".len()..]
    );
    std::fs::write(bx.root().join("app/ai-propose"), slow).unwrap();
    let bash = bash_side(&bx, &btask, None);
    assert_eq!(bash.status, 1);
    assert_eq!(bash_proposals(&bx), ["t"]);
}

#[test]
fn test_timeout_defers_no_retry_normal_notify() {
    bashref_test!();
    let task =
        "# t\n\n## Retries\n1\n\n## Test Command\nexit 124\n\n## Acceptance Criteria\n- it works\n";
    let b = compare("test_timeout", &case(task, vec![WORK]));
    assert_eq!(b.outcome, RunOutcome::Deferred(Deferral::TestTimeout));
    let r = &b.rust;
    assert_eq!(r.status, 0);
    assert_eq!(r.calls.len(), 1, "the grader is never called");
    assert_eq!(r.tree["inbox/t.md"], task);
    assert!(
        r.tree["done/<TS>_t.md"].contains(
            "\n---\n\n## Evaluator (inconclusive)\n\n## Test Results\n\nCommand timed out"
        )
    );
    assert_eq!(
        last_status(r),
        "DEFERRED (test command timed out — not counted as retry)"
    );
    assert_eq!(
        r.notifications,
        ["ai-task [alpha]: Eval Timed Out t verification timed out — requeued, no retry burned."]
    );
    assert!(!r.tree.keys().any(|k| k.starts_with(".auth-cooldown")));
}

/// Between the two steps: the report gets an older timestamp (the
/// `## Awaiting-Eval` pointer follows), and the task goes back to `run/`
/// as the launcher would move it.
fn age_the_report(fx: &Fixture) {
    let done = fx.tasks().join("done");
    std::fs::rename(
        done.join("2026-12-06_09-41_t.md"),
        done.join("2026-01-01_00-00_t.md"),
    )
    .unwrap();
    let inbox = fx.tasks().join("inbox/t.md");
    let text = std::fs::read_to_string(&inbox)
        .unwrap()
        .replace("2026-12-06_09-41_t.md", "2026-01-01_00-00_t.md");
    std::fs::write(fx.tasks().join("run/t.md"), text).unwrap();
    std::fs::remove_file(inbox).unwrap();
}

#[test]
fn grader_auth_failure_then_grade_only_resume() {
    bashref_test!();
    let c = Case {
        config: SPLIT,
        prepare: install_beta,
        ..case(TASK_R1, vec![WORK, (0, None, "STUB-AUTH-FAIL"), PASS])
    };
    // Step 1: the grader cannot authenticate.
    let b = compare("grader_auth", &c);
    assert_eq!(b.outcome, RunOutcome::Deferred(Deferral::GraderAuth));
    let r = &b.rust;
    assert_eq!(r.status, 0);
    assert_eq!(
        r.tree["inbox/t.md"],
        format!("{TASK_R1}\n## Awaiting-Eval\n<TS>_t.md\n")
    );
    assert!(r.tree.contains_key(".auth-cooldown-beta"));
    assert!(!r.tree.contains_key(".auth-cooldown-alpha"));
    assert_eq!(runners(r), ["alpha", "beta"]);
    assert!(r.tree["DONE.md"].contains("**Runner:** alpha\n**Graded by:** beta\n"));
    assert_eq!(
        last_status(r),
        "DEFERRED (evaluator auth failure on 'beta' — not counted as retry)"
    );
    assert_eq!(
        r.notifications,
        [
            "-u critical ai-task [beta]: Evaluator Auth Failure t ran fine but could not be graded (auth on 'beta'). Work kept; grading deferred."
        ]
    );

    // Step 2: the next claim grades the report; no work call.
    let (bx, rx) = (b.bx, b.rx);
    age_the_report(&bx);
    age_the_report(&rx);
    let task = |fx: &Fixture| fx.tasks().join("run/t.md");
    let bash = bash_side(&bx, &task(&bx), None);
    let cfg = bx.config(SPLIT);
    let (rust, outcome, proposals) = rust_side(&rx, &cfg, &task(&rx), None, None);
    assert_eq!(rust, bash);
    assert!(proposals.is_empty());
    assert_eq!(
        outcome,
        RunOutcome::Completed {
            grade_only: true,
            agent_status: 0
        }
    );
    assert_eq!(rust.calls.len(), 3, "one grading call, no work call");
    assert_eq!(runners(&rust), ["alpha", "beta", "beta"]);
    assert!(rust.stdout.starts_with("Grade-only resume:"));
    assert!(
        rust.tree["done/<TS>_t.md"].contains("**Re-graded:** <TS> — execution was not repeated")
    );
    assert_eq!(
        last_status(&rust),
        "completed (graded on a later pass; execution not repeated)"
    );
    // The original timestamp names the archived pair.
    let done = |fx: &Fixture| fx.tasks().join("done");
    assert!(done(&rx).join("2026-01-01_00-00_t.task.md").is_file());
    assert!(done(&rx).join("2026-01-01_00-00_t.md").is_file());
    assert!(!done(&rx).join("2026-12-06_09-41_t.task.md").exists());
    let task_md = std::fs::read_to_string(done(&rx).join("2026-01-01_00-00_t.task.md")).unwrap();
    assert!(!task_md.contains("Awaiting-Eval"));
}

#[test]
fn graded_by_line_only_when_runners_differ() {
    bashref_test!();
    let c = Case {
        config: SPLIT,
        prepare: install_beta,
        ..case(TASK_R1, vec![WORK, PASS])
    };
    let b = compare("split", &c);
    assert!(
        b.rust.tree["DONE.md"]
            .contains("**Runner:** alpha\n**Graded by:** beta\n**Status:** completed\n")
    );
    assert_eq!(runners(&b.rust), ["alpha", "beta"]);
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=0\neval_runner=alpha\n",
        ..case(TASK_R1, vec![WORK, PASS])
    };
    let b = compare("same", &c);
    assert!(!b.rust.tree["DONE.md"].contains("Graded by"));
    assert_eq!(runners(&b.rust), ["alpha", "alpha"]);
}

/// The feedback section is the header, the report as `ai-eval` wrote it,
/// and one more newline: the response's trailing blank lines are gone
/// (`$(ai_json_text)`), the report's own final newline is kept.
#[test]
fn feedback_section_bytes() {
    bashref_test!();
    let b = compare(
        "feedback_bytes",
        &case(
            TASK_R0,
            vec![WORK, (0, None, "  x  \n\nVERDICT: FAIL\n\n\n")],
        ),
    );
    assert_eq!(b.outcome, RunOutcome::Requeued { retry: 1 });
    assert!(b.rust.tree["inbox/t.md"].ends_with(
        "- it works\n\n## Evaluator Feedback (Attempt 1)\n\n  x  \n\nVERDICT: FAIL\n\n"
    ));
}

/// Quirk: `2\r` is not a count to awk's `/^[0-9]+$/`, so bash reads none,
/// the retry is 1, and `set_retries` rewrites the line under the heading.
#[test]
fn crlf_retries_reads_zero() {
    bashref_test!();
    let b = compare(
        "crlf_retries",
        &case(
            "# t\n\n## Retries\n2\r\n\nDo it.\n\n## Acceptance Criteria\n- it works\n",
            vec![WORK, FAIL],
        ),
    );
    assert_eq!(b.outcome, RunOutcome::Requeued { retry: 1 });
    assert_eq!(b.rust.calls.len(), 2, "retry 1: no strategy");
    assert!(b.rust.tree["inbox/t.md"].starts_with("# t\n\n## Retries\n1\n\nDo it.\n"));
}

/// Quirk: `$((RETRIES + 1))` reads a leading zero as octal while `-lt`
/// compares in decimal: `010` (10 < 20) becomes retry 9.
#[test]
fn leading_zero_retries_bump_in_octal() {
    bashref_test!();
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=0\nmax_retries=20\n",
        ..case(
            "# t\n\n## Retries\n010\n\nDo it.\n\n## Acceptance Criteria\n- it works\n",
            vec![WORK, FAIL, (0, None, "")],
        )
    };
    let b = compare("octal_retries", &c);
    assert_eq!(b.outcome, RunOutcome::Requeued { retry: 9 });
    assert_eq!(last_status(&b.rust), "requeued (retry 9/20)");
}

/// `08` is no octal number. Departure: bash's arithmetic error does not
/// exit the script, it discards the whole top-level `--run` block and
/// carries on into launcher mode (which starts the task in a new tmux
/// session, exit 0). The Rust run stops there instead, as `set -e` would:
/// `Aborted`, nothing appended, the task left in `run/`. Both sides leave
/// the same tree but for the launcher's `inbox.lock`.
#[test]
fn invalid_octal_retries_aborts() {
    bashref_test!();
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=0\nmax_retries=20\n",
        ..case(
            "# t\n\n## Retries\n08\n\nDo it.\n\n## Acceptance Criteria\n- it works\n",
            vec![WORK, FAIL],
        )
    };
    let mut b = sides(&c);
    assert!(
        b.bash.stderr.contains("08: value too great for base"),
        "{}",
        b.bash.stderr
    );
    assert_eq!(b.bash.status, 0);
    assert!(
        b.bash
            .stdout
            .starts_with("Task 't' started in tmux session"),
        "{}",
        b.bash.stdout
    );
    assert!(
        matches!(b.outcome, RunOutcome::Aborted { .. }),
        "{:?}",
        b.outcome
    );
    assert_eq!(
        b.rust.stderr,
        "ai-task: 08: value too great for base (error token is \"08\")\n"
    );
    assert_eq!(b.rust.status, 1);
    assert_eq!(b.rust.stdout, "");
    b.bash.tree.remove(".locks/inbox.lock");
    assert_eq!(b.rust.tree, b.bash.tree);
    assert_eq!(b.rust.calls, b.bash.calls);
    assert!(b.rust.notifications.is_empty());
    assert!(!b.rust.tree["run/t.md"].contains("Evaluator Feedback"));
    assert!(!b.rust.tree.contains_key("DONE.md"));
}

/// The archive `mv` fails (its destination holds a directory named like
/// the task): bash stops after the `completed` entry, before notifying.
#[test]
fn archive_move_failure_aborts_like_bash() {
    bashref_test!();
    let c = Case {
        prepare: |fx| {
            std::fs::create_dir_all(fx.tasks().join("done/2026-12-06_09-41_t.task.md/t.md"))
                .unwrap()
        },
        ..case(TASK_R1, vec![WORK, PASS])
    };
    let b = compare_abort("archive_move", &c, "t.task.md");
    let r = &b.rust;
    assert_eq!(r.tree["run/t.md"], TASK_R1);
    assert!(!r.tree.contains_key("run/t.state"));
    assert_eq!(last_status(r), "completed");
    assert!(Path::new(&b.rx.tasks().join("done/2026-12-06_09-41_t.task.md/t.md")).is_dir());
}

/// The `review/` move fails (`review/t.md/t.md` is a directory): bash
/// stops after the log entry, before notifying or launching a proposal.
#[test]
fn review_move_failure_aborts_like_bash() {
    bashref_test!();
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join("review/t.md/t.md")).unwrap(),
        ..case(TASK_R1, vec![WORK, UNSAT])
    };
    let b = compare_abort("review_move", &c, "review/t.md");
    assert_eq!(b.rust.tree["run/t.md"], TASK_R1);
    assert!(b.rust_proposals.is_empty());
    assert_eq!(
        last_status(&b.rust),
        "NEEDS REVIEW (unsatisfiable acceptance criteria — no retry burned)"
    );
}

/// `DONE.md` is a directory: the verdict's log entry fails and bash stops
/// there, before the archive.
#[test]
fn verdict_log_failure_aborts_like_bash() {
    bashref_test!();
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join("DONE.md")).unwrap(),
        ..case(TASK_R1, vec![WORK, PASS])
    };
    let b = compare_abort("verdict_log", &c, "DONE.md: Is a directory");
    assert_eq!(b.rust.tree["run/t.md"], TASK_R1);
    assert!(!b.rust.tree.contains_key("done/<TS>_t.task.md"));
}

/// The grader cannot authenticate (same runner): exit 3.
const GRADER_AUTH: Response = (0, None, "STUB-AUTH-FAIL");

/// `DONE.md` is a directory on every other verdict: each stops at its log
/// entry, before the marker, the stamp, the requeue, the move, the
/// notification and the proposal.
#[test]
fn every_verdict_log_failure_aborts_like_bash() {
    bashref_test!();
    let timeout_task: &'static str =
        "# t\n\n## Retries\n1\n\n## Test Command\nexit 124\n\n## Acceptance Criteria\n- it works\n";
    for (name, task, responses) in [
        ("grader_auth", TASK_R1, vec![WORK, GRADER_AUTH]),
        ("test_timeout", timeout_task, vec![WORK]),
        ("unsatisfiable", TASK_R1, vec![WORK, UNSAT]),
        ("requeue", TASK_R0, vec![WORK, FAIL]),
        ("spent", TASK_R3, vec![WORK, FAIL]),
    ] {
        let c = Case {
            prepare: |fx| std::fs::create_dir_all(fx.tasks().join("DONE.md")).unwrap(),
            ..case(task, responses)
        };
        let b = compare_abort(name, &c, "DONE.md: Is a directory");
        let r = &b.rust;
        assert!(r.tree.contains_key("run/t.md"), "{name}");
        assert!(!r.tree["run/t.md"].contains("Awaiting-Eval"), "{name}");
        assert!(
            !r.tree.keys().any(|k| k.starts_with(".auth-cooldown")),
            "{name}"
        );
        assert!(b.rust_proposals.is_empty(), "{name}");
    }
}

/// A dangling symlink into a missing directory: `touch` cannot create it.
fn dangling_marker(fx: &Fixture, runner: &str) {
    std::os::unix::fs::symlink(
        fx.root().join("missing/marker"),
        fx.tasks().join(format!(".auth-cooldown-{runner}")),
    )
    .unwrap();
}

/// The grader's cooldown marker cannot be touched (a dangling symlink into
/// a missing directory): bash stops after the log entry, before the
/// `## Awaiting-Eval` stamp and the requeue.
#[test]
fn grader_cooldown_touch_failure_aborts_like_bash() {
    bashref_test!();
    let c = Case {
        config: SPLIT,
        prepare: |fx| {
            install_beta(fx);
            dangling_marker(fx, "beta");
        },
        ..case(TASK_R1, vec![WORK, GRADER_AUTH])
    };
    let b = compare_abort("grader_cooldown_touch", &c, ".auth-cooldown-beta");
    let r = &b.rust;
    assert_eq!(r.tree["run/t.md"], TASK_R1);
    assert!(!r.tree.contains_key("inbox/t.md"));
    assert!(!r.tree.contains_key("run/t.state"));
    assert_eq!(
        last_status(r),
        "DEFERRED (evaluator auth failure on 'beta' — not counted as retry)"
    );
    assert!(!b.rx.root().join("missing").exists());
}

/// Rust only: `set_awaiting_eval` fails in the grader-auth branch
/// (`run/t.md.tmp` is a directory, where the Rust rewrite stages the file).
/// bash's `strip_awaiting_eval_section` stages in `$(mktemp)`, so the same
/// tree does not make bash fail: with `AIU_BASHREF` set, the bash side is
/// run too and shown to complete the deferral. The run aborts after the
/// marker, before the requeue, and the task keeps no stale state.
#[test]
fn set_awaiting_eval_failure_aborts_before_the_requeue() {
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join("run/t.md.tmp")).unwrap(),
        ..case(TASK_R1, vec![WORK, GRADER_AUTH])
    };
    let (rx, cfg, rtask) = prepared(&c);
    let (r, outcome, proposals) = rust_side(&rx, &cfg, &rtask, None, None);
    assert!(matches!(outcome, RunOutcome::Aborted { .. }), "{outcome:?}");
    assert_eq!(r.status, 1);
    assert!(
        r.stderr.starts_with("ai-task: <TREE>/tasks/run/t.md"),
        "{}",
        r.stderr
    );
    assert_eq!(r.tree["run/t.md"], TASK_R1, "no Awaiting-Eval stamp");
    assert!(!r.tree.contains_key("inbox/t.md"), "not requeued");
    assert!(!r.tree.contains_key("run/t.state"));
    assert!(
        r.tree.contains_key(".auth-cooldown-alpha"),
        "marker touched first"
    );
    assert_eq!(
        last_status(&r),
        "DEFERRED (evaluator auth failure on 'alpha' — not counted as retry)"
    );
    assert!(r.notifications.is_empty());
    assert!(proposals.is_empty());
    if support::bashref::enabled() {
        let (bx, _, btask) = prepared(&c);
        let bash = bash_side(&bx, &btask, None);
        assert_eq!(bash.status, 0, "{}", bash.stderr);
        assert!(bash.tree["inbox/t.md"].contains("\n## Awaiting-Eval\n"));
    }
}

/// `set_retries` cannot write `run/t.md.tmp` (a directory): bash stops
/// after the feedback was appended, before the bump.
#[test]
fn set_retries_failure_aborts_like_bash() {
    bashref_test!();
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join("run/t.md.tmp")).unwrap(),
        ..case(TASK_R0, vec![WORK, FAIL])
    };
    let b = compare_abort("set_retries", &c, "Is a directory");
    let task = &b.rust.tree["run/t.md"];
    assert!(task.contains("## Evaluator Feedback (Attempt 1)"));
    assert_eq!(retries_from_task(task), Some(0));
    assert!(!b.rust.tree.contains_key("DONE.md"));
}

/// The requeue after a FAIL cannot move the task (`inbox/t.md/t.md` is a
/// directory): bash stops after the log entry, before notifying.
#[test]
fn requeue_failure_after_grading_aborts_like_bash() {
    bashref_test!();
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join("inbox/t.md/t.md")).unwrap(),
        ..case(TASK_R0, vec![WORK, FAIL])
    };
    let b = compare_abort("requeue_after_grading", &c, "t.md");
    assert!(b.rust.tree.contains_key("run/t.md"));
    assert_eq!(last_status(&b.rust), "requeued (retry 1/3)");
}

/// A blank `eval_runner` (`' '`): `cooldown_path` fails inside bash's
/// assignment and `set -e` stops before the grader runs.
#[test]
fn blank_eval_runner_aborts_before_grading() {
    bashref_test!();
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=0\neval_runner=' '\n",
        ..case(TASK_R1, vec![WORK, PASS])
    };
    let mut b = sides(&c);
    assert!(
        matches!(b.outcome, RunOutcome::Aborted { .. }),
        "{:?}",
        b.outcome
    );
    assert!(b.rust.stderr.starts_with("ai-task: "), "{}", b.rust.stderr);
    b.bash.stderr.clear();
    b.rust.stderr.clear();
    assert_eq!(b.rust, b.bash);
    assert_eq!(b.rust.status, 1);
    assert_eq!(b.rust.calls.len(), 1, "no grading call");
    assert!(b.rust.tree.contains_key("run/t.md"));
    assert!(!b.rust.tree.contains_key("DONE.md"));
}

/// The first FAIL on a task with no `## Retries`: the feedback is
/// appended, then the section after it.
#[test]
fn fail_without_retries_section_appends_it_after_the_feedback() {
    bashref_test!();
    let task: &'static str = "# t\n\nDo it.\n\n## Acceptance Criteria\n- it works\n";
    let b = compare("no_retries_section", &case(task, vec![WORK, FAIL]));
    assert_eq!(b.outcome, RunOutcome::Requeued { retry: 1 });
    assert_eq!(
        b.rust.tree["inbox/t.md"],
        format!("{task}\n## Evaluator Feedback (Attempt 1)\n\n{FAIL_REPORT}\n\n## Retries\n1\n")
    );
}

/// `done/<ts>_t.task.md` is a plain directory: `mv` moves the task inside
/// it, and the run completes.
#[test]
fn archive_into_a_directory_moves_inside() {
    bashref_test!();
    let c = Case {
        prepare: |fx| {
            std::fs::create_dir_all(fx.tasks().join("done/2026-12-06_09-41_t.task.md")).unwrap()
        },
        ..case(TASK_R1, vec![WORK, PASS])
    };
    let b = compare("archive_into_directory", &c);
    assert!(matches!(b.outcome, RunOutcome::Completed { .. }));
    assert_eq!(b.rust.tree["done/<TS>_t.task.md/t.md"], TASK_R1);
    assert_eq!(b.rust.notifications.len(), 1);
}

/// With split grading the strategy pass still runs on the executor, with
/// the executor's model; the grader uses `eval_model`.
#[test]
fn strategy_runs_on_the_executor_under_split_grading() {
    bashref_test!();
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=0\neval_runner=beta\neval_model=small\ndefault_model=big\n",
        prepare: install_beta,
        ..case(
            TASK_R1,
            vec![
                WORK,
                FAIL,
                (0, None, "## Retry Strategy (Attempt 2)\n- y\n"),
            ],
        )
    };
    let b = compare("split_strategy", &c);
    assert_eq!(b.outcome, RunOutcome::Requeued { retry: 2 });
    let calls = &b.rust.calls;
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].args[0], "stub-large");
    assert_eq!(calls[1].args[0], "small");
    assert_eq!(calls[2].args, ["stub-large", "", "2700"]);
    assert_eq!(runners(&b.rust), ["alpha", "beta", "alpha"]);
    assert!(
        b.rust.tree["DONE.md"].contains("**Graded by:** beta\n**Status:** requeued (retry 2/3)\n")
    );
}
