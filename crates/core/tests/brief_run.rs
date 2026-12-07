//! `brief::decompose::decompose`, the run cases of
//! `reference/ai-utils/tests/test_brief_criteria.py`, named after them, on
//! the `script.sh` provider with a recording notifier. Rust only: these run
//! wherever the tests do.
#[macro_use]
mod support;

use ai_core::brief::decompose::{BriefFailure, DecomposeOutcome};
use std::time::Duration;
use support::briefrun::{
    BAD, CONFIG, Case, NAME, RUNNER, Side, assert_inbox_absent, assert_rejected, case, draft,
    draft_named, fixed_clock, ok, raw, rust_side, rust_side_at, setup,
};
use support::launcher::Fixture;

fn run(c: &Case) -> (Side, DecomposeOutcome, Fixture) {
    let (fx, cfg, path) = setup(c);
    let (side, outcome) = rust_side(&fx, &cfg, &path, c.runner_flag);
    (side, outcome, fx)
}

fn rejected(c: &Case) -> (Side, DecomposeOutcome) {
    let (side, outcome, _) = run(c);
    assert_rejected(&side);
    assert_eq!(
        outcome,
        DecomposeOutcome::Failed(BriefFailure::CriteriaRejected)
    );
    (side, outcome)
}

#[test]
fn test_valid_draft_uses_one_call() {
    let (side, outcome, _) = run(&case(vec![ok(draft("- `test -f report.md` succeeds"))]));
    assert_eq!(side.status, 0, "{side:#?}");
    assert_eq!(side.calls.len(), 1);
    assert!(side.tree.contains_key("briefs/done/example.md"));
    assert_eq!(
        outcome,
        DecomposeOutcome::Published {
            tasks: 1,
            warned: 0,
            stripped: false
        }
    );
    assert_inbox_absent(&side);
    // The `.raw` file is removed on success.
    assert!(!side.tree.keys().any(|k| k.ends_with(".raw")));
}

#[test]
fn test_repair_publishes_only_corrected_tasks() {
    let (side, _, _) = run(&case(vec![
        ok(draft(BAD)),
        ok(draft(
            "- Record matching execution-time fingerprints for config",
        )),
    ]));
    assert_eq!(side.status, 0, "{side:#?}");
    assert_eq!(side.calls.len(), 2);
    let output = &side.tree[&format!("backlog-for-review/{NAME}")];
    assert!(!output.contains("git diff"), "{output}");
    assert!(output.contains(&format!("## Runner\n{RUNNER}")), "{output}");
    let prompt = &side.calls[1].prompt;
    assert!(prompt.contains("SOURCE BRIEF:"));
    assert!(prompt.contains("git working-tree assertion"));
    assert_inbox_absent(&side);
}

#[test]
fn test_failed_validation_restores_brief_and_retains_diagnostics() {
    let (side, _) = rejected(&case(vec![ok(draft(BAD)), ok(draft(BAD))]));
    assert_eq!(side.calls.len(), 2);
    let raw = raw(&side);
    assert!(raw.contains("Initial criteria validation"), "{raw}");
    assert!(raw.contains("Repair output"), "{raw}");
}

#[test]
fn test_empty_repair_is_rejected() {
    rejected(&case(vec![ok(draft(BAD)), ok(String::new())]));
}

#[test]
fn test_renamed_repair_is_rejected() {
    rejected(&case(vec![
        ok(draft(BAD)),
        ok(draft_named("- Report exists", "different.md")),
    ]));
}

#[test]
fn test_repair_timeout_does_not_publish_partial_output() {
    rejected(&case(vec![
        ok(draft(BAD)),
        (124, None, draft("- Report exists")),
    ]));
}

#[test]
fn test_exhausted_budget_does_not_start_repair() {
    let c = Case {
        config: "default_runner=fake\nbrief_timeout_min=0\n",
        ..case(vec![ok(draft(BAD))])
    };
    let (side, _) = rejected(&c);
    assert_eq!(side.calls.len(), 1);
}

#[test]
fn test_repair_auth_sets_cooldown() {
    let (side, _) = rejected(&case(vec![
        ok(draft(BAD)),
        (0, Some("STUB-AUTH-FAIL"), draft("- Report exists")),
    ]));
    assert!(side.tree.contains_key(&format!(".auth-cooldown-{RUNNER}")));
}

/// The first call spends the whole budget: the clock steps past the
/// deadline once call 1 is recorded. No second call, and the `.raw` file
/// says the repair "failed" with bash's 124.
#[test]
fn repair_budget_spent_by_first_call() {
    let c = case(vec![ok(draft(BAD)), ok(draft("- Report exists"))]);
    assert_eq!(c.config, CONFIG);
    let (fx, cfg, path) = setup(&c);
    let first = fx.root().join("script/calls/1.prompt");
    let clock = move || {
        let (sys, local) = fixed_clock();
        if first.exists() {
            let step = Duration::from_secs(61);
            (sys + step, local + step)
        } else {
            (sys, local)
        }
    };
    let (side, outcome) = rust_side_at(&fx, &cfg, &path, None, &clock);
    assert_rejected(&side);
    assert_eq!(
        outcome,
        DecomposeOutcome::Failed(BriefFailure::CriteriaRejected)
    );
    assert_eq!(side.calls.len(), 1);
    let raw = raw(&side);
    assert!(
        raw.contains(
            "## Criteria repair validation\nCriteria repair failed (exit 124, auth failure 0).\n"
        ),
        "{raw}"
    );
    assert!(!side.tree.keys().any(|k| k.starts_with(".auth-cooldown")));
}

/// The review gate: nothing in `src/brief/` names `inbox` except the four
/// printed lines that tell the human where tasks go (`REVIEW GATE: …` here;
/// in the launcher `Result  : …`, the usage's `Never to inbox/.`, and the
/// fan-out's `Review gate   : …`). A mention must be on the line of
/// one of those literals or on the next one (where `rustfmt` puts the
/// argument of a long `writeln!`); each literal covers one mention.
#[test]
fn brief_module_never_names_inbox() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/brief");
    let mut allowed = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let is_anchor = |i: usize| {
            lines.get(i).is_some_and(|l| {
                [
                    "\"REVIEW GATE: ",
                    "\"Result  : ",
                    "\"Review gate   : ",
                    "Never to inbox/.\"",
                ]
                .iter()
                .any(|a| l.contains(a))
            })
        };
        let mut used = std::collections::HashSet::new();
        for (i, line) in lines.iter().enumerate() {
            if !line.to_ascii_lowercase().contains("inbox") {
                continue;
            }
            let anchor = [i, i.wrapping_sub(1)]
                .into_iter()
                .find(|&a| is_anchor(a))
                .unwrap_or_else(|| panic!("{}:{}: names inbox: {line}", path.display(), i + 1));
            assert!(
                used.insert(anchor),
                "{}:{}: a second inbox mention at one printed line",
                path.display(),
                i + 1
            );
            allowed += 1;
        }
    }
    assert!(allowed <= 4, "{allowed}");
}

/// The repair call gets what is left of the budget: the first call took
/// 20 s of 60.
#[test]
fn repair_timeout_is_remaining_budget() {
    let c = case(vec![ok(draft(BAD)), ok(draft(BAD))]);
    let (fx, cfg, path) = setup(&c);
    let first = fx.root().join("script/calls/1.prompt");
    let clock = move || {
        let (sys, local) = fixed_clock();
        if first.exists() {
            let step = Duration::from_secs(20);
            (sys + step, local + step)
        } else {
            (sys, local)
        }
    };
    let (side, _) = rust_side_at(&fx, &cfg, &path, None, &clock);
    assert_eq!(side.calls.len(), 2);
    assert_eq!(side.calls[0].args[2], "60");
    assert_eq!(side.calls[1].args[2], "40");
}
