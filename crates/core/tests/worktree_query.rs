//! Read-only worktree queries over real throwaway git repos.
mod support;

use ai_core::worktree::*;
use std::fs;
use std::path::Path;
use support::gitrepo::*;

#[test]
fn slug_rules() {
    assert_eq!(
        worktree_slug("2026-10-29_step-2.md").as_deref(),
        Some("step-2")
    );
    assert_eq!(worktree_slug(".hidden").as_deref(), Some("hidden"));
    assert_eq!(worktree_slug("a..b"), None);
    assert_eq!(worktree_slug("x.lock"), None);
    assert_eq!(worktree_slug("///"), None);
}

#[test]
fn key_from_brief_basename() {
    let c = "# t\n\n## Brief\n~/tasks/briefs/done/2026-09-12_08-15_big-refactor.md\n";
    assert_eq!(
        worktree_key(Path::new("/x/2026-10-29_step-2.md"), c).as_deref(),
        Some("08-15_big-refactor")
    );
    assert_eq!(
        worktree_key(Path::new("/x/2026-10-29_step-2.md"), "# t\n").as_deref(),
        Some("step-2")
    );
}

const BRIEF: &str = "# t\n\n## Project\niso\n\n## Brief\n`~/b/2026-09-12_big.md`\n";

#[test]
fn shared_project_spawns_no_git() {
    let f = fixture("shared");
    fs::remove_dir_all(&f.top).unwrap(); // any git call would now fail anyway
    let t = task(&f, "2026-10-29_one.md", BRIEF);
    assert_eq!(worktree_blocker(&f.tree, &t, &f.home), None);
}

#[test]
fn blocker_cases() {
    let f = fixture("worktree");
    let t = task(&f, "2026-10-29_one.md", BRIEF);
    // Unregistered worktree: nothing to wait for.
    assert_eq!(worktree_blocker(&f.tree, &t, &f.home), None);

    let wt = add_worktree(&f, "big");
    let gitdir = worktree_gitdir(&wt).unwrap();
    assert!(worktree_registered(&f.top, &wt));
    // No owner yet.
    fs::write(wt.join("new.txt"), "x").unwrap();
    assert_eq!(worktree_blocker(&f.tree, &t, &f.home), None);

    fs::write(gitdir.join("ai-owner"), "other-task\n").unwrap();
    assert_eq!(worktree_owner(&wt), "other-task");
    assert_eq!(
        worktree_blocker(&f.tree, &t, &f.home).as_deref(),
        Some("other-task")
    );
    assert_eq!(worktree_dirty(&wt).as_deref(), Some("?? new.txt"));

    // Setup artefacts do not count.
    fs::write(gitdir.join("ai-setup-paths"), "new.txt\n").unwrap();
    assert_eq!(worktree_dirty(&wt), None);
    assert_eq!(worktree_blocker(&f.tree, &t, &f.home), None);

    // Owner is the task itself.
    fs::remove_file(gitdir.join("ai-setup-paths")).unwrap();
    fs::write(gitdir.join("ai-owner"), "one\n").unwrap();
    assert_eq!(worktree_blocker(&f.tree, &t, &f.home), None);
}

#[test]
fn unreadable_status_is_dirty() {
    let d = tempfile::tempdir().unwrap();
    assert!(worktree_dirty(d.path()).is_some());
}
