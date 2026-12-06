//! G0 worktree scenarios end to end (spec §7), on the harness in
//! `support/g0.rs`: project `demo` is `## Isolation: worktree` on
//! `~/repo`, every sweep runs the real `prune_isolated_worktrees`, and each
//! work call writes `work-<call>.txt` in the worktree it was given. Commits
//! carry the fallback message `ai-task: <task>` (the stub's reports suggest
//! none). Rust only.
#[macro_use]
mod support;

use ai_core::run::{Deferral, Review, RunOutcome};
use ai_core::sweep::SweepOutcome;
use ai_core::taskfile::retries_from_task;
use ai_core::worktree::worktree_owner;
use std::fs;
use support::g0::*;
use support::gitrepo::add_ai_worktree;

fn brief(key: &str) -> String {
    format!("\n## Brief\n~/briefs/{key}.md\n")
}

/// The `**Branch:**` lines of `DONE.md`, `<SHA>` for the short hash.
fn branch_lines(g: &G0) -> Vec<String> {
    g.read("DONE.md")
        .lines()
        .filter(|l| l.starts_with("**Branch:**"))
        .map(support::run::mask_sha)
        .collect()
}

/// Three tasks of one brief, chained by `## Depends-on`, stack their
/// commits on `ai/<brief>` in order; the worktree stays for the tasks still
/// queued and goes with the last.
#[test]
fn g0_brief_stacks_on_one_branch() {
    let g = G0::isolated("", &[WORK, PASS, WORK, PASS, WORK, PASS], "");
    let b = brief("stack");
    // Oldest first would be s3, then s2: only the chain orders them.
    g.task("s1", &b, 3_000);
    g.task("s2", &format!("{b}\n## Depends-on\ns1\n"), 2_000);
    g.task("s3", &format!("{b}\n## Depends-on\ns2\n"), 1_000);

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events(),
        [
            ("s1".into(), completed()),
            ("s2".into(), completed()),
            ("s3".into(), completed()),
        ]
    );
    assert_eq!(
        g.commits("ai/stack"),
        ["ai-task: s1", "ai-task: s2", "ai-task: s3"]
    );
    // Calls 1, 3 and 5 are the work: each commit holds its own file.
    for (n, want) in [(1, "ai-task: s1"), (3, "ai-task: s2"), (5, "ai-task: s3")] {
        let rev = format!("ai/stack~{}", (5 - n) / 2);
        assert_eq!(g.git(&["log", "-1", "--format=%s", &rev]), want);
        let added = g.git(&["diff", "--name-only", &format!("{rev}~1"), &rev]);
        assert_eq!(added, format!("work-{n}.txt"), "{want}");
    }
    assert_eq!(
        branch_lines(&g),
        [
            "**Branch:** ai/stack at <SHA> (worktree kept for 2 more task(s) of the brief)",
            "**Branch:** ai/stack at <SHA> (worktree kept for 1 more task(s) of the brief)",
            "**Branch:** ai/stack at <SHA> (worktree removed)",
        ]
    );
    assert!(!g.worktree("stack").exists());
    assert_eq!(
        g.git(&["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
    // Branches are never deleted, and main is untouched.
    assert_eq!(g.files("main"), ["file.txt", "sub/inner.txt"]);
    g.no_state_files();
}

/// A FAIL leaves its work uncommitted in the worktree; the retry runs in
/// the same worktree, sees it, and the PASS lands both in one commit.
#[test]
fn g0_retry_reuses_worktree() {
    let g = G0::isolated("", &[WORK, FAIL, WORK, PASS], "");
    g.task("t", "", 1_000);

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events(),
        [
            ("t".into(), RunOutcome::Requeued { retry: 1 }),
            ("t".into(), completed()),
        ]
    );
    assert_eq!(g.commits("ai/t"), ["ai-task: t"]);
    assert_eq!(
        g.files("ai/t"),
        ["file.txt", "sub/inner.txt", "work-1.txt", "work-3.txt"]
    );
    let prompts = g.work_prompts();
    assert_eq!(prompts.len(), 2);
    let wt = g.fx.root().join("repo/.ai-worktrees/t");
    for p in &prompts {
        assert!(p.contains(&wt.display().to_string()), "{p}");
    }
    assert!(!g.worktree("t").exists());
    g.no_state_files();
}

/// Task 1 of brief A parks in `review/` with its work uncommitted: task 2
/// of A shares that worktree, so the picker skips it on every sweep. Brief
/// B's task and a shared-project task run all the same.
#[test]
fn g0_sibling_in_review_blocks_only_its_brief() {
    let g = G0::isolated("max_retries=1\n", &[WORK, FAIL, WORK, PASS, WORK, PASS], "");
    g.task("a1", &format!("{}\n## Retries\n1\n", brief("a")), 1_000);
    let a2 = g.task("a2", &brief("a"), 2_000);
    g.task("b1", &brief("b"), 3_000);
    g.task_in("shared", "s", "", 4_000);

    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [
            ("a1".into(), RunOutcome::NeedsReview(Review::RetriesSpent)),
            ("b1".into(), completed()),
            ("s".into(), completed()),
        ]
    );
    assert!(g.path("review/a1.md").is_file());
    assert_eq!(g.status("a"), "?? work-1.txt");
    assert_eq!(worktree_owner(&g.worktree("a")), "a1");
    assert_eq!(g.commits("ai/b"), ["ai-task: b1"]);
    assert!(!g.worktree("b").exists());
    assert!(g.commits("ai/a").is_empty());

    // Later sweeps change nothing: a2 waits, untouched, and prune keeps A's
    // worktree.
    advance(60);
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(g.events().len(), 3);
    assert_eq!(g.read("inbox/a2.md"), a2);
    assert_eq!(g.status("a"), "?? work-1.txt");
    for (out, err) in g.outputs.borrow().iter() {
        assert!(!out.contains("pruned worktree"), "{out}");
        assert!(err.is_empty(), "{err}");
    }
    g.no_state_files();
}

/// The grader is down for an isolated task: its work waits uncommitted
/// in the worktree through the idle sweeps' prunes; the grade-only resume
/// grades that worktree (its test command looks for the file), then lands.
#[test]
fn g0_grader_down_isolated() {
    let g = G0::isolated("eval_runner=beta\n", &[WORK, AUTH_FAIL, PASS], "");
    // The work line goes under `## Notes`: a section runs to the next
    // heading.
    g.task(
        "t",
        "\n## Test Command\ntest -f work-1.txt\n\n## Notes\n",
        1_000,
    );

    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [("t".into(), RunOutcome::Deferred(Deferral::GraderAuth))]
    );
    assert!(
        g.sweeps.get() >= 2,
        "an idle sweep pruned after the deferral"
    );
    assert_eq!(g.status("t"), "?? work-1.txt");
    let waiting = g.read("inbox/t.md");
    assert!(waiting.contains("\n## Awaiting-Eval\n"), "{waiting}");
    assert_eq!(retries_from_task(&waiting), None, "no retry burned");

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
    assert_eq!(g.work_prompts().len(), 1, "the task never runs twice");
    let runners: Vec<String> = g.fx.calls().into_iter().map(|c| c.runner).collect();
    assert_eq!(runners, ["alpha", "beta", "beta"]);
    assert_eq!(g.commits("ai/t"), ["ai-task: t"]);
    assert!(g.files("ai/t").contains(&"work-1.txt".to_owned()));
    assert!(!g.worktree("t").exists());
    assert_eq!(
        branch_lines(&g),
        ["**Branch:** ai/t at <SHA> (worktree removed)"]
    );
    g.no_state_files();
}

/// A `pre-commit` hook refuses the commit: the PASS stands and is
/// archived, the worktree is kept dirty with its owner, and the next
/// sweep's prune keeps it.
#[test]
fn g0_commit_refused() {
    use std::os::unix::fs::PermissionsExt;
    let g = G0::isolated("", &[WORK, PASS], "");
    let hook = g.repo().join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/bash\necho no >&2\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let t = g.task("t", "", 1_000);

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(g.events(), [("t".into(), completed())]);
    let archived = g.archived();
    assert_eq!(archived.len(), 1);
    assert_eq!(g.read(&format!("done/{}_t.task.md", archived[0].0)), t);
    let lines = branch_lines(&g);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].starts_with("**Branch:** ai/t NOT COMMITTED (commit refused); "),
        "{lines:?}"
    );
    assert!(
        g.notifications
            .0
            .borrow()
            .iter()
            .any(|n| n.contains("Commit Refused")),
        "{:?}",
        g.notifications.0.borrow()
    );
    assert!(g.commits("ai/t").is_empty());

    // The idle sweep after the run pruned, and so does one more: the dirty
    // worktree stays, silently.
    g.sweep_once();
    let sweeps = g.outputs.borrow().len();
    assert!(sweeps >= 3);
    for (out, err) in g.outputs.borrow().iter().skip(1) {
        assert!(!out.contains("pruned worktree"), "{out}");
        assert!(err.is_empty(), "{err}");
    }
    assert_eq!(
        g.status("t"),
        "A  work-1.txt",
        "staged by the refused commit"
    );
    assert_eq!(worktree_owner(&g.worktree("t")), "t");
    g.no_state_files();
}

/// `## Worktree Setup` fails on its first run (a counter outside the
/// repository): the task is deferred, no retry burned; the next claim runs
/// the setup again, which succeeds, and the task passes.
#[test]
fn g0_setup_failure_defers_then_runs() {
    let setup = "\n## Worktree Setup\n```\nn=$(cat \"$AI_MAIN_WORKDIR/../setup-count\" 2>/dev/null || echo 0)\necho $((n + 1)) > \"$AI_MAIN_WORKDIR/../setup-count\"\n[ \"$n\" -ge 1 ]\n```\n";
    let g = G0::isolated("", &[WORK, PASS], setup);
    let t = g.task("t", "", 1_000);

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events(),
        [
            (
                "t".into(),
                RunOutcome::Deferred(Deferral::WorktreeSetupFailed)
            ),
            ("t".into(), completed()),
        ]
    );
    assert_eq!(
        fs::read_to_string(g.fx.root().join("setup-count")).unwrap(),
        "2\n"
    );
    let archived = g.archived();
    assert_eq!(archived.len(), 1);
    assert_eq!(
        g.read(&format!("done/{}_t.task.md", archived[0].0)),
        t,
        "no retry burned"
    );
    assert!(
        g.read("DONE.md")
            .contains("**Status:** DEFERRED (## Worktree Setup failed in "),
        "{}",
        g.read("DONE.md")
    );
    assert_eq!(g.fx.calls().len(), 2, "no call for the deferred claim");
    assert_eq!(g.commits("ai/t"), ["ai-task: t"]);
    g.no_state_files();
}

/// A finished task's clean worktree, left behind by a crash before its
/// landing, goes at the next sweep; the worktree of a queued task stays,
/// and that task then runs in it.
#[test]
fn g0_prune_after_finish() {
    let g = G0::isolated("", &[WORK, PASS], "");
    let repo = g.repo();
    add_ai_worktree(&repo, "crashed");
    add_ai_worktree(&repo, "live");
    g.task("l", &brief("live"), 1_000);

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    let (out, err) = g.outputs.borrow()[0].clone();
    assert!(
        out.starts_with("ai-task: pruned worktree demo/crashed (branch ai/crashed kept)\n"),
        "{out}"
    );
    assert_eq!(out.matches("pruned worktree").count(), 1, "{out}");
    assert_eq!(err, "");
    assert!(!g.worktree("crashed").exists());
    assert_eq!(
        g.git(&["rev-parse", "--verify", "-q", "ai/crashed"]),
        g.git(&["rev-parse", "main"]),
        "the branch is kept"
    );
    assert_eq!(g.events(), [("l".into(), completed())]);
    assert_eq!(g.commits("ai/live"), ["ai-task: l"]);
    assert!(!g.worktree("live").exists());
    let list = g.git(&["worktree", "list", "--porcelain"]);
    assert_eq!(list.matches("worktree ").count(), 1, "{list}");
    g.no_state_files();
}
