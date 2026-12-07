//! G0 brief scenarios end to end (spec §7), on the harness in
//! `support/g0.rs`: a brief in `briefs/` is launched and decomposed
//! in-process (`G0::decompose_once`), the human promotes the emitted tasks
//! from `backlog-for-review/` to `inbox/` (`G0::promote`), and unattended
//! sweeps run them. The decomposition call takes the next scripted stub
//! response, like every other call. Rust only.
#[macro_use]
mod support;

use ai_core::brief::decompose::{BriefFailure, DecomposeOutcome};
use ai_core::brief::launch::LaunchOutcome;
use ai_core::sweep::SweepOutcome;
use std::fs;
use support::g0::*;

/// The chain the drafts emit: `a-ui` depends on `b-api`, which depends on
/// the root `c-schema`. Written in this order, so both age and name order
/// put the chain backwards: only `## Depends-on` makes it run c, b, a.
const CHAIN: [(&str, Option<&str>); 3] = [
    ("2026-12-07_a-ui", Some("b-api")),
    ("2026-12-07_b-api", Some("c-schema")),
    ("2026-12-07_c-schema", None),
];

/// The three task names in chain (run) order.
const RUN_ORDER: [&str; 3] = ["2026-12-07_c-schema", "2026-12-07_b-api", "2026-12-07_a-ui"];

/// A draft of the `CHAIN` blocks, each naming `archive` under `## Brief`
/// (what the prompt asks the model to copy) and carrying `criterion`.
fn draft(archive: &str, criterion: &str) -> String {
    CHAIN
        .iter()
        .map(|(name, dep)| {
            let dep = dep
                .map(|d| format!("\n## Depends-on\n{d}\n"))
                .unwrap_or_default();
            format!(
                "===TASK_FILE_BEGIN: {name}.md===\n## Project\ndemo\n\n## Brief\n{archive}\n{dep}\n## Tasks\n1. Do {name}.\n\n## Acceptance Criteria\n{criterion}\n===TASK_FILE_END===\n"
            )
        })
        .collect()
}

const GOOD: &str = "- it works";
/// A criterion the validator rejects (a git working-tree count).
const BAD: &str = "- `git diff | wc -l` returns 0";

/// `## Project`, a goal: the brief as the human writes it.
const BRIEF: &str = "## Project\ndemo\n\n## Goal\nShip the feature.\n";

/// The archive path of brief `name`, as the run names it.
fn archive(g: &G0, name: &str) -> String {
    g.ctx
        .tree
        .briefs_done()
        .join(format!("{name}.md"))
        .display()
        .to_string()
}

/// Scripts call `n` (1-based) to return `text`.
fn respond(g: &G0, n: usize, text: &str) {
    g.fx.respond(n, 0, None, text);
}

/// Scripts calls `from`.. as WORK, PASS for each of the three tasks.
fn script_runs(g: &G0, from: usize) {
    for i in 0..3 {
        respond(g, from + 2 * i, WORK.2);
        respond(g, from + 2 * i + 1, PASS.2);
    }
}

fn published() -> DecomposeOutcome {
    DecomposeOutcome::Published {
        tasks: 3,
        warned: 0,
        stripped: false,
    }
}

/// Files in `dir` (under `tasks/`), sorted; empty when it does not exist.
fn ls(g: &G0, dir: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(g.path(dir))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Promotes the three emitted tasks.
fn promote_all(g: &G0) {
    for (name, _) in CHAIN {
        g.promote(&format!("{name}.md"));
    }
}

/// The three tasks ran in chain order and were archived; the brief is in
/// `briefs/done/`; nothing is left in `backlog-for-review/`.
fn ran_in_chain_order(g: &G0) {
    assert_eq!(
        g.events(),
        RUN_ORDER
            .iter()
            .map(|t| (t.to_string(), completed()))
            .collect::<Vec<_>>()
    );
    let mut archived: Vec<String> = g.archived().into_iter().map(|(_, t)| t).collect();
    archived.sort();
    let mut want: Vec<String> = RUN_ORDER.iter().map(|s| s.to_string()).collect();
    want.sort();
    assert_eq!(archived, want);
    assert!(ls(g, "backlog-for-review").is_empty());
    assert!(!g.path("inbox").join("feature.md").exists());
}

/// A brief decomposes into three chained tasks. Nothing runs until they
/// are promoted; then the sweeps run them in chain order, and the brief is
/// archived. Each emitted task carries `## Runner` and `## Brief`.
#[test]
fn g0_brief_to_done() {
    let g = G0::new("", &[]);
    let arch = archive(&g, "feature");
    respond(&g, 1, &draft(&arch, GOOD));
    script_runs(&g, 2);
    g.brief("feature", BRIEF, 1_000);

    let o = g.decompose_once();
    assert!(matches!(o, LaunchOutcome::Started(_)), "{o:?}");
    assert_eq!(g.decompositions(), [published()]);
    assert!(g.path("briefs/done/feature.md").is_file());
    assert!(ls(&g, "briefs").iter().all(|f| f == "done"));
    let mut names: Vec<String> = CHAIN.iter().map(|(n, _)| format!("{n}.md")).collect();
    names.sort();
    assert_eq!(ls(&g, "backlog-for-review"), names);
    for n in &names {
        let text = g.read(&format!("backlog-for-review/{n}"));
        assert!(text.contains("\n## Runner\nalpha\n"), "{n}: {text}");
        assert!(
            text.contains(&format!("\n## Brief\n{arch}\n")),
            "{n}: {text}"
        );
    }
    // The prompt told the model which archive path to copy.
    let calls = g.fx.calls();
    let prompt = String::from_utf8_lossy(&calls[0].prompt).into_owned();
    assert!(prompt.contains(&format!("## Brief\n{arch}\n")), "{prompt}");
    assert_eq!(calls[0].runner, "alpha");
    let (out, err) = g.brief_outputs.borrow()[0].clone();
    assert_eq!(err, "");
    assert!(out.contains("\nREVIEW GATE: "), "{out}");

    // The review gate: nothing runs before the human promotes.
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert!(g.events().is_empty());
    assert_eq!(g.fx.calls().len(), 1);

    promote_all(&g);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    ran_in_chain_order(&g);
    assert_eq!(g.fx.calls().len(), 7);
    assert!(
        g.notifications
            .0
            .borrow()
            .iter()
            .any(|n| n == "ai-brief [alpha]: Brief Decomposed feature → 3 task(s) in backlog-for-review/ for runner alpha"),
        "{:?}",
        g.notifications.0.borrow()
    );
    g.no_state_files();
}

/// The same against an isolated project: the three tasks share one
/// `ai/<brief>` branch with three commits, because `## Brief` names the
/// archive and the worktree key is its file name (1b-3's per-brief key).
#[test]
fn g0_brief_isolated_stacks() {
    let g = G0::isolated("", &[], "");
    let arch = archive(&g, "feature");
    respond(&g, 1, &draft(&arch, GOOD));
    script_runs(&g, 2);
    g.brief("feature", BRIEF, 1_000);

    assert!(matches!(g.decompose_once(), LaunchOutcome::Started(_)));
    assert_eq!(g.decompositions(), [published()]);
    // The decomposition ran in the project's working directory with the
    // WORKTREE PROJECT paragraph (1b-3's hand-off to this slice).
    let calls = g.fx.calls();
    let prompt = String::from_utf8_lossy(&calls[0].prompt).into_owned();
    assert!(prompt.contains("\nWORKTREE PROJECT: "), "{prompt}");
    assert_eq!(
        calls[0].args[1],
        g.fx.root().join("repo").display().to_string()
    );

    promote_all(&g);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    ran_in_chain_order(&g);
    assert_eq!(
        g.commits("ai/feature"),
        RUN_ORDER
            .iter()
            .map(|t| format!("ai-task: {t}"))
            .collect::<Vec<_>>()
    );
    // Calls 2, 4 and 6 are the work (call 1 decomposed): one file each.
    assert_eq!(
        g.files("ai/feature"),
        [
            "file.txt",
            "sub/inner.txt",
            "work-2.txt",
            "work-4.txt",
            "work-6.txt"
        ]
    );
    assert!(!g.worktree("feature").exists());
    assert_eq!(g.files("main"), ["file.txt", "sub/inner.txt"]);
    g.no_state_files();
}

/// An auth failure on the decomposing runner restores the brief and sets
/// that runner's cooldown. The next unattended launch skips; after the
/// cooldown it decomposes, and the batch runs.
#[test]
fn g0_brief_auth_then_retry() {
    let g = G0::new("", &[]);
    let arch = archive(&g, "feature");
    respond(&g, 1, AUTH_FAIL.2);
    respond(&g, 2, &draft(&arch, GOOD));
    script_runs(&g, 3);
    g.brief("feature", BRIEF, 1_000);

    assert!(matches!(g.decompose_once(), LaunchOutcome::Started(_)));
    assert_eq!(g.decompositions(), [DecomposeOutcome::AuthDeferred]);
    assert_eq!(g.read("briefs/feature.md"), BRIEF);
    let marker = g.path(".auth-cooldown-alpha");
    assert!(marker.is_file());
    assert!(ls(&g, "backlog-for-review").is_empty());

    // Within the cooldown: skipped, no call, the brief stays queued.
    advance(1);
    assert_eq!(g.decompose_once(), LaunchOutcome::CooldownSkip);
    assert_eq!(g.decompositions().len(), 1);
    assert_eq!(g.fx.calls().len(), 1);
    assert_eq!(g.read("briefs/feature.md"), BRIEF);

    // After it: decomposed, the marker cleared.
    advance(COOLDOWN_MIN + 1);
    assert!(matches!(g.decompose_once(), LaunchOutcome::Started(_)));
    assert_eq!(
        g.decompositions(),
        [DecomposeOutcome::AuthDeferred, published()]
    );
    assert!(!marker.exists());
    assert!(g.path("briefs/done/feature.md").is_file());

    promote_all(&g);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    ran_in_chain_order(&g);
    // The auth attempt's debug capture stays in run/, as in bash.
    let raw: Vec<String> = ls(&g, "run");
    assert_eq!(raw.len(), 1, "{raw:?}");
    assert!(raw[0].ends_with("_feature.raw"), "{raw:?}");
    assert!(
        fs::read_to_string(g.path(&format!("run/{}", raw[0])))
            .unwrap()
            .contains("STUB-AUTH-FAIL")
    );
}

/// A draft whose repair still fails validation publishes nothing, on every
/// launch, and nothing ever runs; once the human edits the brief, the next
/// launch publishes and the batch runs.
#[test]
fn g0_brief_rejected_draft_stays_out() {
    let g = G0::new("", &[]);
    let arch = archive(&g, "feature");
    // Two launches, each a bad draft and a bad repair.
    for n in 1..=4 {
        respond(&g, n, &draft(&arch, BAD));
    }
    respond(&g, 5, &draft(&arch, GOOD));
    script_runs(&g, 6);
    g.brief("feature", BRIEF, 1_000);

    let rejected = DecomposeOutcome::Failed(BriefFailure::CriteriaRejected);
    for launch in 1..=2 {
        assert!(matches!(g.decompose_once(), LaunchOutcome::Started(_)));
        assert_eq!(g.decompositions().len(), launch);
        assert_eq!(g.decompositions()[launch - 1], rejected);
        assert_eq!(g.fx.calls().len(), 2 * launch);
        assert_eq!(g.read("briefs/feature.md"), BRIEF);
        assert!(ls(&g, "backlog-for-review").is_empty());
        assert!(!g.path("inbox").join("2026-12-07_c-schema.md").exists());
        assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
        assert!(g.events().is_empty());
        advance(1);
    }
    // Each rejection left its own debug capture (one fake minute apart).
    let raws = ls(&g, "run");
    assert_eq!(raws.len(), 2, "{raws:?}");
    for r in &raws {
        let text = fs::read_to_string(g.path(&format!("run/{r}"))).unwrap();
        assert!(text.contains("## Criteria repair validation\n"), "{text}");
    }

    // The human edits the brief; the next launch publishes.
    let edited = format!("{BRIEF}\nNo git state criteria.\n");
    fs::write(g.path("briefs/feature.md"), &edited).unwrap();
    assert!(matches!(g.decompose_once(), LaunchOutcome::Started(_)));
    assert_eq!(g.decompositions().last(), Some(&published()));
    assert_eq!(g.read("briefs/done/feature.md"), edited);
    let prompt = String::from_utf8_lossy(&g.fx.calls()[4].prompt).into_owned();
    assert!(prompt.contains("No git state criteria."), "{prompt}");

    promote_all(&g);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    ran_in_chain_order(&g);
    assert_eq!(ls(&g, "run"), raws);
}
