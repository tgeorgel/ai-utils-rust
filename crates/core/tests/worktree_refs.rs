//! Base and branch helpers of `worktree.rs` over real throwaway repos: the
//! `test_worktree.sh` cases 7, 7b, 13, `task_base_branch`, `worktree_action`
//! and `branch_base`, each named after its bash block.
mod support;

use ai_core::tree::Tree;
use ai_core::worktree::*;
use std::fs;
use std::path::Path;
use support::gitrepo::{self, add_ai_worktree, base_branch_tree, commit_file};
use support::launcher::{Fixture, git_in};
use support::run::mask_sha;

fn branch_with_commit(fx: &Fixture, repo: &Path, name: &str, from: &str, file: &str, text: &str) {
    gitrepo::branch_with_commit(repo, fx.root(), name, from, file, text);
}

#[test]
fn case_7_base_ref() {
    let fx = Fixture::new();
    let repo = fx.git_repo("Projects/demo");
    branch_with_commit(&fx, &repo, "ai/alpha", "main", "file.txt", "changed\n");
    assert_eq!(
        worktree_base_ref(&repo, "alpha", "main").as_deref(),
        Ok("ai/alpha"),
        "unmerged parent branch"
    );
    assert_eq!(worktree_base_ref(&repo, "", "main").as_deref(), Ok("main"));
    assert_eq!(
        worktree_base_ref(&repo, "never-ran", "").as_deref(),
        Ok("HEAD")
    );
    assert_eq!(
        worktree_base_ref(&repo, "", "no-such-branch"),
        Err(format!(
            "base branch 'no-such-branch' does not resolve in {}",
            repo.display()
        ))
    );
    git_in(&repo, &["merge", "-q", "--ff-only", "ai/alpha"]);
    assert_eq!(
        worktree_base_ref(&repo, "alpha", "main").as_deref(),
        Ok("main"),
        "merged parent falls back to the base"
    );
    assert!(!branch_unmerged(&repo, "ai/alpha", "main"));
}

#[test]
fn case_7b_merged_by_patch() {
    let fx = Fixture::new();
    let repo = fx.git_repo("Projects/demo");
    branch_with_commit(&fx, &repo, "ai/rebased", "main", "rebased.txt", "rebased\n");
    assert!(branch_unmerged(&repo, "ai/rebased", "main"));
    commit_file(&repo, "upstream.txt", "upstream\n", "someone else's commit");
    git_in(&repo, &["cherry-pick", "ai/rebased"]);
    assert!(
        !branch_unmerged(&repo, "ai/rebased", "main"),
        "rebased copy counts as merged"
    );
    assert_eq!(
        worktree_base_ref(&repo, "rebased", "main").as_deref(),
        Ok("main")
    );

    let two_back = git_in(&repo, &["rev-parse", "main~2"]);
    branch_with_commit(
        &fx,
        &repo,
        "ai/altered",
        &two_back,
        "altered.txt",
        "original\n",
    );
    commit_file(
        &repo,
        "altered.txt",
        "edited-while-merging\n",
        "task commit",
    );
    assert!(
        branch_unmerged(&repo, "ai/altered", "main"),
        "altered patch is unmerged"
    );
    assert_eq!(
        worktree_base_ref(&repo, "altered", "main").as_deref(),
        Ok("ai/altered")
    );
    assert!(
        branch_unmerged(&repo, "no/such/branch", "main"),
        "a git error reads as unmerged"
    );
}

#[test]
fn case_task_base_branch() {
    let fx = Fixture::new();
    let bt = base_branch_tree(&fx);
    let tree = Tree::new(fx.tasks());
    let base = |name: &str, proj: &str| {
        let p = bt.join(name);
        let c = fs::read_to_string(&p).unwrap();
        task_base_branch(&p, &c, &tree, proj, fx.root())
    };
    assert_eq!(base("2026-10-30_own.md", "based"), "feature/task");
    assert_eq!(base("2026-10-30_from-brief.md", "based"), "feature/x");
    assert_eq!(base("2026-10-30_tilde.md", "based"), "feature/x");
    assert_eq!(base("2026-10-30_plain.md", "based"), "main");
    assert_eq!(base("2026-10-30_gone.md", "based"), "main");
    assert_eq!(base("2026-10-30_none.md", "based"), "main");
    assert_eq!(base("2026-10-30_unset.md", "plain"), "");
    // A brief naming a branch the repository lacks is refused downstream.
    let repo = fx.git_repo("Projects/demo");
    assert!(worktree_base_ref(&repo, "", &base("2026-10-30_from-brief.md", "based")).is_err());
}

#[test]
fn case_worktree_action() {
    let fx = Fixture::new();
    let repo = fx.git_repo("Projects/demo");
    let wa = add_ai_worktree(&repo, "act-open");
    let act = |live, review| worktree_action(&repo, "act-open", "main", live, review);
    assert_eq!(act(0, 1), "fix");
    assert_eq!(act(2, 1), "fix");
    assert_eq!(act(2, 0), "wait");
    assert_eq!(act(0, 0), "prune");
    fs::write(wa.join("wip.txt"), "wip\n").unwrap();
    assert_eq!(act(0, 0), "commit");
    assert_eq!(act(1, 0), "wait");
    git_in(&wa, &["add", "wip.txt"]);
    git_in(&wa, &["commit", "-q", "-m", "wip"]);
    git_in(&repo, &["worktree", "remove", wa.to_str().unwrap()]);
    assert_eq!(act(0, 0), "merge");
    git_in(&repo, &["cherry-pick", "ai/act-open"]);
    assert_eq!(act(0, 0), "done");
    assert_eq!(worktree_action(&repo, "no-such-key", "main", 0, 0), "done");
    // An empty base is bash's `${3:-HEAD}`.
    assert_eq!(worktree_action(&repo, "act-open", "", 0, 0), "done");
}

#[test]
fn case_branch_base() {
    let fx = Fixture::new();
    let repo = fx.git_repo("Projects/demo");
    assert_eq!(branch_base(&repo, "bb-key", "main"), "main");
    assert_eq!(branch_base(&repo, "bb-key", "HEAD"), "HEAD");
    assert!(
        branch_base_record(&repo, "bb-key", ""),
        "empty base is a no-op"
    );
    assert_eq!(branch_base(&repo, "bb-key", "main"), "main");
    git_in(&repo, &["branch", "-q", "feature/x", "main"]);
    git_in(&repo, &["branch", "-q", "ai/bb-key", "main"]);
    assert!(branch_base_record(&repo, "bb-key", "feature/x"));
    assert!(branch_base_record(&repo, "bb-key", "other"));
    assert_eq!(branch_base(&repo, "bb-key", "main"), "feature/x");
    // Survives the worktree.
    let wt = repo.join(WORKTREE_DIRNAME).join("bb-key");
    git_in(
        &repo,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "ai/bb-key"],
    );
    fs::write(wt.join("b.txt"), "b\n").unwrap();
    git_in(&wt, &["add", "b.txt"]);
    git_in(&wt, &["commit", "-q", "-m", "b"]);
    git_in(&repo, &["worktree", "remove", wt.to_str().unwrap()]);
    assert_eq!(branch_base(&repo, "bb-key", "main"), "feature/x");
    // Merged into its own base, not the project's.
    git_in(&repo, &["checkout", "-q", "feature/x"]);
    git_in(&repo, &["merge", "-q", "ai/bb-key"]);
    git_in(&repo, &["checkout", "-q", "main"]);
    let recorded = branch_base(&repo, "bb-key", "main");
    assert_eq!(worktree_action(&repo, "bb-key", &recorded, 0, 0), "done");
    assert_eq!(worktree_action(&repo, "bb-key", "main", 0, 0), "merge");
    git_in(&repo, &["branch", "-q", "-D", "ai/bb-key"]);
    assert_eq!(
        branch_base(&repo, "bb-key", "main"),
        "main",
        "deleting the branch drops the record"
    );
    // An empty fallback is bash's `${3:-HEAD}`.
    assert_eq!(branch_base(&repo, "bb-key", ""), "HEAD");
}

const STEP: &str = "## Project\niso\n\n## Brief\n/x/briefs/done/my-refactor-brief.md\n";

#[test]
fn case_13_active_task_keys() {
    let fx = Fixture::new();
    let tree = Tree::new(fx.tasks());
    for d in ["run", "review"] {
        fs::create_dir_all(fx.tasks().join(d)).unwrap();
    }
    let inbox = fx.tasks().join("inbox/2026-10-30_step-2.md");
    let run = fx.tasks().join("run/2026-10-30_step-1.md");
    fs::write(&inbox, STEP).unwrap();
    fs::write(&run, STEP).unwrap();
    fs::write(fx.tasks().join("review/2026-10-29_alpha.md"), "").unwrap();
    fs::write(fx.tasks().join("inbox/2026-10-30_b-own.md"), "# t\n").unwrap();
    fs::write(fx.tasks().join("inbox/notes.txt"), "").unwrap();
    assert_eq!(
        active_task_keys(&tree, None),
        ["b-own", "my-refactor-brief", "my-refactor-brief", "alpha"]
    );
    // The same file by another spelling is still excluded.
    let other = fx.tasks().join("run/../run/2026-10-30_step-1.md");
    assert_eq!(
        active_task_keys(&tree, Some(&other)),
        ["b-own", "my-refactor-brief", "alpha"],
        "excluding one task keeps its in-flight sibling"
    );
    fs::remove_file(&inbox).unwrap();
    assert!(
        !active_task_keys(&tree, Some(&run)).contains(&"my-refactor-brief".to_owned()),
        "excluded task still counted"
    );
}

#[test]
fn sha_mask_only_on_branch_and_ai_task_lines() {
    let text = "**Branch:** `ai/x` at 0123abc\n\
                ai-task: landed deadbeefcafe0123 on ai/x\n\
                epoch 1796550060 stays\n\
                ai-task: 012345 short, x0123abcd glued, 0123abcd_x glued\n";
    assert_eq!(
        mask_sha(text),
        "**Branch:** `ai/x` at <SHA>\n\
         ai-task: landed <SHA> on ai/x\n\
         epoch 1796550060 stays\n\
         ai-task: 012345 short, x0123abcd glued, 0123abcd_x glued\n"
    );
}
