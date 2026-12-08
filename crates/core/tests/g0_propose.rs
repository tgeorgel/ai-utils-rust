//! G0 fix-proposal scenario end to end (spec §7, roadmap 1b-6), on the
//! harness in `support/g0.rs`: a task whose criterion no run can pass
//! spends its retries into `review/`; the run's launcher drafts a proposal
//! in-process; the human applies it (`propose::run(Apply)`) and unblocks
//! the task (`unblock::unblock`); the next sweep runs it to PASS and
//! `done/`.
#[macro_use]
mod support;

use ai_core::propose::Mode;
use ai_core::run::{Review, RunOutcome};
use ai_core::sweep::SweepOutcome;
use ai_core::taskfile::retries_from_task;
use ai_core::unblock::UnblockOutcome;
use support::g0::*;

/// The criterion as decomposed (wrong) and as the proposal fixes it.
const WRONG: &str = "- wc -l out.txt prints 42";
const FIXED: &str = "- wc -l out.txt prints 41";

/// The proposal agent's answer: one edit to the task's own criterion.
const ANSWER: &str = "===CAUSE===
category: bad-criterion
out.txt has 41 lines by construction; the criterion counted the header.
===EDIT t.md===
---OLD---
- wc -l out.txt prints 42
---NEW---
- wc -l out.txt prints 41
===END EDIT===
===COMMANDS===
none
===END===
";

const DRAFT: (i32, Option<&str>, &str) = (0, None, ANSWER);

#[test]
fn review_to_done_through_a_proposal() {
    let g = G0::new(
        "max_retries=1\n",
        &[WORK, FAIL, WORK, FAIL, DRAFT, WORK, PASS],
    );
    g.drafts.set(true);
    let body = format!("# t\n\n## Project\ndemo\n\nDo t.\n\n## Acceptance Criteria\n{WRONG}\n");
    g.fx.task("t", &body, 1_000);

    // Two failed attempts: retries spent, parked in review/, one draft.
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events(),
        [
            ("t".into(), RunOutcome::Requeued { retry: 1 }),
            ("t".into(), RunOutcome::NeedsReview(Review::RetriesSpent)),
        ]
    );
    assert_eq!(g.proposals.0.borrow().as_slice(), ["t"]);
    let drafts = g.draft_outputs.borrow().clone();
    assert_eq!(drafts.len(), 1);
    let (rc, out, err) = &drafts[0];
    assert_eq!(*rc, 0, "draft: {out}{err}");
    assert_eq!(
        out,
        &format!(
            "ai-propose: t: proposal written to {} (1 edit(s) kept, 0 rejected)\n",
            g.path("review/t.proposal").display()
        )
    );
    let calls = g.fx.calls();
    assert_eq!(calls.len(), 5, "work and grading twice, then the draft");
    let draft_prompt = String::from_utf8_lossy(&calls[4].prompt).into_owned();
    assert!(
        draft_prompt.starts_with("FIX PROPOSAL MODE."),
        "{draft_prompt}"
    );
    assert!(draft_prompt.contains(WRONG), "{draft_prompt}");

    // The proposal: header, cause, the checked edit as a diff; the task is
    // untouched by the draft.
    let proposal = g.read("review/t.proposal");
    let (head, rest) = proposal.split_once("\nDrafted ").expect(&proposal);
    assert_eq!(head, "# Fix proposal: t\n");
    let rest = rest.split_once('\n').map(|(stamp, r)| {
        assert!(
            stamp.ends_with(" by runner alpha. Nothing has been applied."),
            "{stamp}"
        );
        r
    });
    let rest = rest.expect(&proposal);
    assert!(
        rest.starts_with("Read the edits, then: ai-propose --apply t && ai-task --unblock t\n"),
        "{rest}"
    );
    assert!(rest.contains("\ncategory: bad-criterion\n"), "{rest}");
    assert!(rest.contains(&format!("\n-{WRONG}\n+{FIXED}\n")), "{rest}");
    let parked = g.read("review/t.md");
    assert!(
        parked.contains(WRONG) && !parked.contains(FIXED),
        "{parked}"
    );
    assert_eq!(retries_from_task(&parked), Some(1));
    assert!(g.path("review/t.proposal.json").is_file());

    // The human applies: the criterion is edited, history kept, JSON gone.
    let (rc, out, err) = g.propose(Mode::Apply, "t");
    assert_eq!(rc, 0, "apply: {out}{err}");
    assert!(out.ends_with("Next: ai-task --unblock t\n"), "{out}");
    let edited = g.read("review/t.md");
    assert_eq!(edited, parked.replace(WRONG, FIXED));
    assert!(
        edited.contains("## Evaluator Feedback (Attempt 1)"),
        "{edited}"
    );
    assert!(!g.path("review/t.proposal.json").exists());
    let applied = g.read("review/t.proposal");
    assert!(applied.starts_with(&proposal), "{applied}");
    let tail = &applied[proposal.len()..];
    assert!(
        tail.starts_with("\n_Applied ") && tail.ends_with("._\n") && tail.lines().count() == 2,
        "{tail:?}"
    );

    // Unblock: back to inbox/, retries reset.
    let (o, out) = g.unblock("t");
    assert!(
        matches!(&o, UnblockOutcome::Unblocked { old_retries: 1, also, .. } if also.is_empty()),
        "{o:?}"
    );
    assert!(out.contains("## Retries reset: 1 → 0"), "{out}");
    let requeued = g.read("inbox/t.md");
    assert_eq!(retries_from_task(&requeued), Some(0));
    assert!(requeued.contains(FIXED), "{requeued}");

    // The next sweep runs it to PASS and done/.
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    let events = g.events();
    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(events[2], ("t".into(), completed()));
    let calls = g.fx.calls();
    assert_eq!(calls.len(), 7, "one more work call and one grading");
    for c in &calls[5..] {
        let p = String::from_utf8_lossy(&c.prompt);
        assert!(p.contains(FIXED) && !p.contains(WRONG), "{p}");
    }
    let archived = g.archived();
    assert_eq!(archived.len(), 1, "{:?}", g.done());
    let ts = &archived[0].0;
    let task = g.read(&format!("done/{ts}_t.task.md"));
    assert!(task.contains(FIXED), "{task}");
    assert_eq!(retries_from_task(&task), Some(0));
    assert!(!g.path("review/t.md").exists());
    let log = g.read("DONE.md");
    assert!(
        log.ends_with(&format!(
            "**Status:** completed\n**Result:** `{}`\n\n",
            g.path(&format!("done/{ts}_t.md")).display()
        )),
        "{log}"
    );
    // One proposal in all: the PASS sends nothing to review/.
    assert_eq!(g.proposals.0.borrow().len(), 1);
    g.no_state_files();
}
