//! The worktree lifecycle of `worktree.rs` over real throwaway repos: the
//! `test_worktree.sh` cases 3, 4, 5, 6, 8, 10, 12, 14 and the teardown block
//! "10" (a-e), each named after its bash block, plus the sweep's
//! `prune_isolated_worktrees`.
mod support;

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::locks::try_lock;
use ai_core::tree::Tree;
use ai_core::worktree::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use support::launcher::{Fixture, git_in};

const SETUP: &str =
    "```sh\nln -s ../../vendor-src vendor\necho run >> \"$AI_MAIN_WORKDIR/../setup-count\"\n```";

/// `test_worktree.sh`'s `$TEARDOWN`, appending one line per run to `marks`.
fn teardown_script(marks: &Path) -> String {
    format!(
        "```bash\necho \"td $(basename \"$AI_WORKTREE\") main=$AI_MAIN_WORKDIR cwt=${{AI_CONTAINER_WORKTREE:-none}} pwd=$(basename \"$PWD\") gitfile=$([ -e .git ] && echo yes || echo no)\" >> {}\n```",
        marks.display()
    )
}

fn repo(fx: &Fixture) -> PathBuf {
    fx.git_repo("Projects/demo")
}

fn tree(fx: &Fixture) -> Tree {
    let t = Tree::new(fx.tasks());
    for d in [t.inbox(), t.run(), t.review(), t.projects()] {
        fs::create_dir_all(d).unwrap();
    }
    t
}

fn ensure(repo: &Path, name: &str) -> PathBuf {
    let mut err = Vec::new();
    worktree_ensure(repo, name, "", &mut err)
        .unwrap_or_else(|e| panic!("ensure {name}: {e:?}: {}", String::from_utf8_lossy(&err)))
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn wt_of(repo: &Path, key: &str) -> PathBuf {
    repo.join(".ai-worktrees").join(key)
}

fn has_branch(repo: &Path, branch: &str) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .status()
        .unwrap()
        .success()
}

fn gitdir(wt: &Path) -> PathBuf {
    worktree_gitdir(wt).expect("git dir")
}

#[test]
fn case_3_ensure() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let mut err = Vec::new();
    let slashed = PathBuf::from(format!("{}/", repo.display()));
    let wt = worktree_ensure(&slashed, "2026-10-29_alpha.md", "", &mut err).unwrap();
    assert_eq!(wt, wt_of(&repo, "alpha"));
    assert!(
        text(&err).starts_with("Preparing worktree (new branch 'ai/alpha')\n"),
        "git's own output goes to err: {}",
        text(&err)
    );
    assert_eq!(
        git_in(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "ai/alpha"
    );
    let exclude = repo.join(".git/info/exclude");
    let count = || {
        fs::read_to_string(&exclude)
            .unwrap()
            .lines()
            .filter(|l| *l == "/.ai-worktrees/")
            .count()
    };
    assert_eq!(count(), 1, "exclude entry");
    assert_eq!(
        git_in(&repo, &["status", "--porcelain"]),
        "",
        "main tree clean"
    );

    fs::write(wt.join("file.txt"), "one\nchanged\n").unwrap();
    let wt2 = ensure(&repo, "alpha");
    assert_eq!(wt2, wt, "reuse returns the same path");
    assert!(
        fs::read_to_string(wt.join("file.txt"))
            .unwrap()
            .contains("changed")
    );
    assert_eq!(count(), 1, "exclude entry not duplicated");
    assert!(
        fs::read_to_string(wt.join(".git"))
            .unwrap()
            .starts_with("gitdir: .."),
        "relative .git link"
    );

    let squatter = wt_of(&repo, "squatter");
    fs::create_dir_all(&squatter).unwrap();
    let mut err = Vec::new();
    let msg = format!(
        "refusing: {} exists but is not a registered worktree",
        squatter.display()
    );
    assert_eq!(
        worktree_ensure(&repo, "squatter", "", &mut err),
        Err(EnsureError {
            code: 3,
            message: msg.clone()
        })
    );
    assert_eq!(text(&err), format!("{msg}\n"));
    assert!(squatter.is_dir(), "refused directory kept");
    fs::remove_dir(&squatter).unwrap();

    let norepo = fx.root().join("norepo");
    fs::create_dir_all(&norepo).unwrap();
    let mut err = Vec::new();
    let msg = format!("{} is not inside a git repository", norepo.display());
    assert_eq!(
        worktree_ensure(&norepo, "x", "", &mut err),
        Err(EnsureError {
            code: 1,
            message: msg.clone()
        })
    );
    assert_eq!(text(&err), format!("{msg}\n"));

    let mut err = Vec::new();
    assert_eq!(
        worktree_ensure(&repo, "@@@", "", &mut err),
        Err(EnsureError {
            code: 1,
            message: "no usable worktree slug for '@@@'".into()
        })
    );

    // A named base starts the new branch there.
    git_in(&repo, &["branch", "-q", "feature/x", "main"]);
    let mut err = Vec::new();
    let wt = worktree_ensure(&repo, "based", "feature/x", &mut err).unwrap();
    assert_eq!(
        git_in(&wt, &["rev-parse", "HEAD"]),
        git_in(&repo, &["rev-parse", "feature/x"])
    );
}

#[test]
fn case_4_setup() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let wt = ensure(&repo, "alpha");
    fs::create_dir_all(repo.join("vendor-src")).unwrap();
    let mut err = Vec::new();
    assert!(worktree_setup(&wt, &repo, SETUP, 600, &mut err), "setup");
    assert!(
        fs::symlink_metadata(wt.join("vendor"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        worktree_setup(&wt, &repo, SETUP, 600, &mut err),
        "second call"
    );
    let count = fs::read_to_string(fx.root().join("Projects/setup-count")).unwrap();
    assert_eq!(count, "run\n", "setup ran once");
    assert_eq!(
        fs::read_to_string(gitdir(&wt).join("ai-setup-paths")).unwrap(),
        "vendor\n"
    );
    assert!(gitdir(&wt).join("ai-setup-done").is_file());

    let wtf = ensure(&repo, "failing");
    let mut err = Vec::new();
    assert!(!worktree_setup(&wtf, &repo, "false", 600, &mut err));
    assert_eq!(
        text(&err),
        format!("worktree setup failed (exit 1) in {}\n", wtf.display())
    );
    assert!(!gitdir(&wtf).join("ai-setup-done").exists(), "no marker");

    // Only fences and blanks: nothing to run, marker written, no paths file.
    let wte = ensure(&repo, "empty");
    let mut err = Vec::new();
    assert!(worktree_setup(&wte, &repo, "```\n  \n```\n", 600, &mut err));
    assert!(gitdir(&wte).join("ai-setup-done").is_file());
    assert!(!gitdir(&wte).join("ai-setup-paths").exists());
    assert!(err.is_empty());

    // The hook's output goes to err; a timeout is exit 124.
    let wtt = ensure(&repo, "timing");
    let mut err = Vec::new();
    assert!(!worktree_setup(
        &wtt,
        &repo,
        "echo out; echo e >&2; sleep 5",
        1,
        &mut err
    ));
    assert_eq!(
        text(&err),
        format!(
            "out\ne\nworktree setup failed (exit 124) in {}\n",
            wtt.display()
        )
    );
}

#[test]
fn hook_script() {
    assert_eq!(worktree_hook_script(""), None);
    assert_eq!(worktree_hook_script("```sh\n \t\n~~~\n"), None);
    assert_eq!(
        worktree_hook_script("```sh\necho a\n  ```\n\necho b \n\n\n").as_deref(),
        Some("echo a\n\necho b ")
    );
}

#[test]
fn case_5_dirty_commit() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let wt = ensure(&repo, "alpha");
    fs::create_dir_all(repo.join("vendor-src")).unwrap();
    assert!(worktree_setup(&wt, &repo, SETUP, 600, &mut Vec::new()));
    fs::write(wt.join("file.txt"), "one\nchanged\n").unwrap();
    worktree_claim(&wt, "alpha").unwrap();
    let dirty = worktree_dirty(&wt).expect("modified worktree is dirty");
    assert!(
        !dirty.contains("vendor"),
        "setup symlink not dirty: {dirty}"
    );
    let msg = fx.root().join("msg");
    fs::write(&msg, "Add change\n\nbody\n").unwrap();
    assert!(worktree_commit(&wt, &msg, &[]), "commit");
    assert_eq!(
        git_in(&repo, &["log", "-1", "--format=%s", "ai/alpha"]),
        "Add change"
    );
    let stat = git_in(&repo, &["show", "--stat", "--format=", "ai/alpha"]);
    assert!(!stat.contains("vendor"), "setup artefact committed: {stat}");
    assert_eq!(worktree_dirty(&wt), None, "clean after commit");
    assert_eq!(worktree_owner(&wt), "", "commit clears the owner");
    assert!(
        worktree_commit(&wt, &msg, &[]),
        "nothing to commit is success"
    );
    assert_eq!(
        git_in(&repo, &["rev-list", "--count", "main..ai/alpha"]),
        "1",
        "no empty commit"
    );
}

#[test]
fn case_6_remove_recheckout() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let wt = ensure(&repo, "alpha");
    fs::write(wt.join("file.txt"), "one\nchanged\n").unwrap();
    let msg = fx.root().join("msg");
    fs::write(&msg, "Add change\n").unwrap();
    assert!(worktree_commit(&wt, &msg, &[]));

    fs::write(wt.join("new.txt"), "wip\n").unwrap();
    let mut err = Vec::new();
    assert!(
        !worktree_remove(&repo, "alpha", "", "", "", &[], &mut err),
        "dirty kept"
    );
    assert_eq!(
        text(&err),
        format!("keeping {}: it holds uncommitted changes\n", wt.display())
    );
    assert!(
        wt.join("new.txt").is_file(),
        "dirty worktree keeps its file"
    );
    fs::remove_file(wt.join("new.txt")).unwrap();
    let mut err = Vec::new();
    assert!(
        worktree_remove(&repo, "alpha", "", "", "", &[], &mut err),
        "clean removed"
    );
    assert!(err.is_empty(), "{}", text(&err));
    assert!(!wt.exists());
    assert!(has_branch(&repo, "ai/alpha"), "branch kept");
    assert!(
        worktree_remove(&repo, "alpha", "", "", "", &[], &mut err),
        "not registered: nothing to do"
    );
    assert!(
        !worktree_remove(&repo, "@@@", "", "", "", &[], &mut err),
        "bad slug"
    );
    let wt = ensure(&repo, "alpha");
    assert!(
        fs::read_to_string(wt.join("file.txt"))
            .unwrap()
            .contains("changed"),
        "re-ensure checks the branch out again"
    );
}

#[test]
fn case_8_prune() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let t = tree(&fx);
    ensure(&repo, "alpha");
    let wtf = ensure(&repo, "failing");
    assert!(!worktree_setup(&wtf, &repo, "false", 600, &mut Vec::new()));
    fs::write(t.review().join("2026-10-29_alpha.md"), "").unwrap();
    ensure(&repo, "beta");
    let gamma = ensure(&repo, "gamma");
    fs::write(gamma.join("wip.txt"), "wip\n").unwrap();
    let mut err = Vec::new();
    let pruned = worktree_prune(&t, &repo, "", "", "", &mut err);
    assert_eq!(pruned, ["beta", "failing"]);
    assert!(
        err.is_empty(),
        "a kept dirty worktree is silent: {}",
        text(&err)
    );
    assert!(wt_of(&repo, "alpha").is_dir(), "in-flight kept");
    assert!(gamma.is_dir(), "dirty kept");
    assert!(!wt_of(&repo, "beta").exists());
    assert!(has_branch(&repo, "ai/beta"), "branch kept");

    // No .ai-worktrees, or not a repository: nothing.
    let other = Fixture::new();
    let bare = repo_of(&other);
    assert!(worktree_prune(&t, &bare, "", "", "", &mut err).is_empty());
    assert!(worktree_prune(&t, other.root(), "", "", "", &mut err).is_empty());
}

fn repo_of(fx: &Fixture) -> PathBuf {
    fx.git_repo("Projects/other")
}

#[test]
fn case_10_subdirectory_ensure() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let wts = ensure(&repo.join("sub"), "delta");
    assert_eq!(wts, repo.join(".ai-worktrees/delta/sub"));
    assert!(wts.join("inner.txt").is_file());
    assert_eq!(
        worktree_container_path(&repo.join("sub"), "/var/www/demo"),
        ""
    );
    assert_eq!(
        worktree_container_path(&repo, "/var/www/demo/"),
        "/var/www/demo"
    );
    assert_eq!(worktree_container_path(&repo, ""), "");
    assert_eq!(worktree_container_path(fx.root(), "/var/www/demo"), "");
}

#[test]
fn case_12_claim_owner() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let wb = ensure(&repo, "my-refactor-brief");
    worktree_claim(&wb, "step-1").expect("first claim");
    assert_eq!(worktree_owner(&wb), "step-1");
    assert_eq!(
        fs::read_to_string(gitdir(&wb).join("ai-owner")).unwrap(),
        "step-1\n"
    );
    fs::write(wb.join("step1.txt"), "step1\n").unwrap();
    worktree_claim(&wb, "step-1").expect("owner's own retry");
    assert_eq!(
        worktree_claim(&wb, "step-2"),
        Err(ClaimError::Held("step-1".into()))
    );
    assert!(wb.join("step1.txt").is_file());
    let msg1 = fx.root().join("msg1");
    fs::write(&msg1, "Step 1\n").unwrap();
    assert!(worktree_commit(&wb, &msg1, &[]));
    assert_eq!(worktree_owner(&wb), "");
    worktree_claim(&wb, "step-2").expect("claim after the owner landed");
    fs::write(wb.join("step2.txt"), "step2\n").unwrap();
    let msg2 = fx.root().join("msg2");
    fs::write(&msg2, "Step 2\n").unwrap();
    assert!(worktree_commit(&wb, &msg2, &[]));
    assert_eq!(
        git_in(&repo, &["log", "--format=%s", "main..ai/my-refactor-brief"]),
        "Step 2\nStep 1"
    );
    worktree_claim(&wb, "step-3").unwrap();
    worktree_claim(&wb, "step-4").expect("stale owner over a clean tree");
    assert_eq!(
        worktree_claim(&fx.root().join("nowhere"), "x"),
        Err(ClaimError::NoGitDir)
    );
}

#[test]
fn case_14_blocker() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let t = tree(&fx);
    fs::write(
        t.projects().join("iso.md"),
        format!(
            "## Working Directory\n`{}/`\n\n## Isolation: worktree\n",
            repo.display()
        ),
    )
    .unwrap();
    fs::write(
        t.projects().join("plain.md"),
        format!("## Working Directory\n`{}/`\n", repo.display()),
    )
    .unwrap();
    let step = "## Project\niso\n\n## Brief\n/x/briefs/done/my-refactor-brief.md\n";
    let s1 = t.inbox().join("2026-10-30_step-1.md");
    let s2 = t.inbox().join("2026-10-30_step-2.md");
    let shared = t.inbox().join("2026-10-30_shared.md");
    let hand = t.inbox().join("2026-10-30_hand-written.md");
    fs::write(&s1, step).unwrap();
    fs::write(&s2, step).unwrap();
    fs::write(
        &shared,
        "## Project\nplain\n\n## Brief\n/x/my-refactor-brief.md\n",
    )
    .unwrap();
    fs::write(&hand, "## Project\niso\n").unwrap();
    let home = fx.root();
    assert_eq!(worktree_blocker(&t, &s2, home), None, "no worktree yet");
    let wb = ensure(&repo, "my-refactor-brief");
    worktree_claim(&wb, "step-1").unwrap();
    assert_eq!(worktree_blocker(&t, &s2, home), None, "clean worktree");
    fs::write(wb.join("wip.txt"), "wip\n").unwrap();
    assert_eq!(worktree_blocker(&t, &s2, home).as_deref(), Some("step-1"));
    assert_eq!(worktree_blocker(&t, &s1, home), None, "owner not blocked");
    assert_eq!(worktree_blocker(&t, &shared, home), None, "shared project");
    assert_eq!(worktree_blocker(&t, &hand, home), None, "no ## Brief");
}

#[test]
fn case_10_teardown_a() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let marks = fx.root().join("teardown-marks");
    let td = teardown_script(&marks);
    let lines = || fs::read_to_string(&marks).unwrap_or_default();

    ensure(&repo, "td-a");
    let mut err = Vec::new();
    assert!(worktree_remove(
        &repo,
        "td-a",
        &td,
        "/srv/demo",
        "iso",
        &[],
        &mut err
    ));
    assert_eq!(
        lines(),
        format!(
            "td td-a main={} cwt=/srv/demo/.ai-worktrees/td-a pwd=td-a gitfile=yes\n",
            repo.display()
        ),
        "teardown ran from inside the worktree, before removal"
    );
    assert!(!wt_of(&repo, "td-a").exists());

    // No container worktree from a subdirectory working dir.
    ensure(&repo, "td-sub");
    assert!(worktree_remove(
        &repo.join("sub"),
        "td-sub",
        &td,
        "/srv/demo",
        "",
        &[],
        &mut err
    ));
    assert!(
        lines().ends_with(&format!(
            "td td-sub main={}/sub cwt=none pwd=td-sub gitfile=yes\n",
            repo.display()
        )),
        "{}",
        lines()
    );

    // A dirty worktree is kept and its teardown not run.
    let dirty = ensure(&repo, "td-dirty");
    fs::write(dirty.join("td-uncommitted.txt"), "wip\n").unwrap();
    assert!(!worktree_remove(
        &repo,
        "td-dirty",
        &td,
        "",
        "",
        &[],
        &mut err
    ));
    assert!(
        !lines().contains("td td-dirty "),
        "teardown ran on a dirty worktree"
    );
    assert!(err.is_empty() || text(&err).starts_with("keeping "));
}

#[test]
fn case_10_teardown_b() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let wt = ensure(&repo, "td-b");
    let mut err = Vec::new();
    assert!(worktree_remove(
        &repo,
        "td-b",
        "echo trying; exit 7",
        "",
        "iso",
        &[],
        &mut err
    ));
    assert!(!wt.exists(), "removed after a failing teardown");
    assert_eq!(
        text(&err),
        format!(
            "trying\nwarning: ## Worktree Teardown of project 'iso' failed (exit 7) in {}; removing it anyway\n",
            wt.display()
        )
    );
    // No label: no "of project" part.
    let wt = ensure(&repo, "td-b2");
    let mut err = Vec::new();
    assert!(worktree_remove(
        &repo,
        "td-b2",
        "exit 3",
        "",
        "",
        &[],
        &mut err
    ));
    assert_eq!(
        text(&err),
        format!(
            "warning: ## Worktree Teardown failed (exit 3) in {}; removing it anyway\n",
            wt.display()
        )
    );
}

#[test]
fn case_10_teardown_c() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let t = tree(&fx);
    let marks = fx.root().join("teardown-marks");
    let td = teardown_script(&marks);
    ensure(&repo, "gamma");
    fs::write(wt_of(&repo, "gamma").join("wip.txt"), "wip\n").unwrap();
    let left = wt_of(&repo, "td-left");
    fs::create_dir_all(left.join("storage")).unwrap();
    fs::write(left.join("storage/laravel.log"), "log\n").unwrap();
    let mut err = Vec::new();
    let pruned = worktree_prune(&t, &repo, &td, "/srv/demo", "iso", &mut err);
    assert_eq!(pruned, ["td-left"]);
    assert!(!left.exists(), "leftover removed");
    assert_eq!(
        fs::read_to_string(&marks).unwrap(),
        format!(
            "td td-left main={} cwt=/srv/demo/.ai-worktrees/td-left pwd=td-left gitfile=no\n",
            repo.display()
        )
    );
    assert!(
        wt_of(&repo, "gamma").is_dir(),
        "dirty registered worktree kept"
    );
}

#[test]
fn case_10_teardown_d() {
    let fx = Fixture::new();
    let repo = repo(&fx);
    let t = tree(&fx);
    let base = repo.join(".ai-worktrees");
    fs::create_dir_all(base.join("td-clone")).unwrap();
    git_in(&base.join("td-clone"), &["init", "-q"]);
    fs::create_dir_all(base.join("td-gitfile")).unwrap();
    fs::write(base.join("td-gitfile/.git"), "gitdir: /nowhere\n").unwrap();
    fs::create_dir_all(base.join("td-gitlink")).unwrap();
    std::os::unix::fs::symlink("/nowhere", base.join("td-gitlink/.git")).unwrap();
    fs::create_dir_all(base.join("td-active")).unwrap();
    fs::write(t.inbox().join("2026-11-25_td-active.md"), "").unwrap();
    let outside = fx.root().join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, base.join("td-symlink")).unwrap();
    fs::create_dir_all(base.join(".hidden")).unwrap();
    let mut err = Vec::new();
    let pruned = worktree_prune(&t, &repo, "", "", "", &mut err);
    assert!(pruned.is_empty(), "{pruned:?}");
    assert!(base.join("td-clone/.git").is_dir());
    assert!(base.join("td-gitfile/.git").is_file());
    assert!(base.join("td-gitlink").is_dir());
    assert!(base.join("td-active").is_dir());
    assert!(base.join("td-symlink").exists() && outside.is_dir());
    assert!(
        base.join(".hidden").is_dir(),
        "dot directories are not globbed"
    );
}

fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

#[test]
fn case_10_teardown_e() {
    if is_root() {
        eprintln!("skipped: root ignores mode bits (as test_worktree.sh)");
        return;
    }
    let fx = Fixture::new();
    let repo = repo(&fx);
    let t = tree(&fx);
    let wt = ensure(&repo, "td-e");
    fs::create_dir_all(wt.join("cache")).unwrap();
    fs::write(wt.join("cache/services.php"), "x\n").unwrap();
    git_in(&wt, &["add", "-A"]);
    git_in(&wt, &["commit", "-qm", "cache"]);
    let mode = |p: &Path, m: u32| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    mode(&wt.join("cache"), 0o555);
    let mut err = Vec::new();
    assert!(
        !worktree_remove(&repo, "td-e", "", "", "", &[], &mut err),
        "failed removal"
    );
    let prefix = format!("could not remove worktree {} (git exit ", wt.display());
    assert!(text(&err).starts_with(&prefix), "{}", text(&err));
    assert!(!worktree_registered(&repo, &wt), "registration gone");
    mode(&wt.join("cache"), 0o755);
    if fs::symlink_metadata(wt.join(".git")).is_ok() {
        worktree_prune(&t, &repo, "", "", "", &mut Vec::new());
        assert!(wt.is_dir(), "leftover with a .git link kept");
        fs::remove_dir_all(&wt).unwrap();
    } else {
        let pruned = worktree_prune(&t, &repo, "", "", "", &mut Vec::new());
        assert!(pruned.contains(&"td-e".to_owned()));
    }

    let e2 = wt_of(&repo, "td-e2");
    fs::create_dir_all(e2.join("cache")).unwrap();
    fs::write(e2.join("cache/packages.php"), "x\n").unwrap();
    mode(&e2.join("cache"), 0o555);
    let mut err = Vec::new();
    let pruned = worktree_prune(&t, &repo, "", "", "", &mut err);
    assert!(!pruned.contains(&"td-e2".to_owned()));
    assert_eq!(
        text(&err),
        format!(
            "could not remove leftover worktree directory {} (permission denied?)\n",
            e2.display()
        )
    );
    mode(&e2.join("cache"), 0o755);
    let pruned = worktree_prune(&t, &repo, "", "", "", &mut Vec::new());
    assert_eq!(pruned, ["td-e2"]);
    assert!(!e2.exists());
}

/// Projects `iso-a` and `iso-b` (worktree) and `plain` (shared), each on
/// its own repo with one finished, clean worktree `done-<n>`.
fn prune_projects(fx: &Fixture) -> (Ctx, Vec<PathBuf>) {
    let t = tree(fx);
    let mut repos = Vec::new();
    for (proj, iso) in [("iso-a", true), ("iso-b", true), ("plain", false)] {
        let repo = fx.git_repo(&format!("Projects/{proj}"));
        ensure(&repo, &format!("done-{proj}"));
        let mut body = format!("## Working Directory\n`~/Projects/{proj}/`\n");
        if iso {
            body.push_str("\n## Isolation: worktree\n");
        }
        fs::write(t.projects().join(format!("{proj}.md")), body).unwrap();
        repos.push(repo);
    }
    let ctx = Ctx {
        tree: t,
        cfg: Config::default(),
        providers_dir: None,
        cli_path: None,
        home: fx.root().to_path_buf(),
    };
    (ctx, repos)
}

#[test]
fn prune_isolated_worktrees_prefixes() {
    let fx = Fixture::new();
    let (ctx, repos) = prune_projects(&fx);
    fs::write(
        ctx.tree.projects().join("iso-b.md"),
        "## Working Directory\n`~/Projects/iso-b`\n\n## Isolation: worktree\n\n## Container Path\n`/srv/b/`\n\n## Worktree Teardown\n```\necho \"bye $AI_CONTAINER_WORKTREE\"\nexit 4\n```\n",
    )
    .unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    prune_isolated_worktrees(&ctx, &mut out, &mut err);
    assert_eq!(
        text(&out),
        "ai-task: pruned worktree iso-a/done-iso-a (branch ai/done-iso-a kept)\n\
         ai-task: pruned worktree iso-b/done-iso-b (branch ai/done-iso-b kept)\n"
    );
    assert_eq!(
        text(&err),
        format!(
            "ai-task: worktree prune iso-b: bye /srv/b/.ai-worktrees/done-iso-b\n\
             ai-task: worktree prune iso-b: warning: ## Worktree Teardown of project 'iso-b' failed (exit 4) in {}; removing it anyway\n",
            wt_of(&repos[1], "done-iso-b").display()
        )
    );
    assert!(
        wt_of(&repos[2], "done-plain").is_dir(),
        "shared project untouched"
    );
    assert!(ctx.tree.locks().join("iso-a.lock").is_file());
}

#[test]
fn prune_isolated_worktrees_skips_busy_project() {
    let fx = Fixture::new();
    let (ctx, repos) = prune_projects(&fx);
    let _held = try_lock(&ctx.tree.project_lock("iso-a")).unwrap().unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    prune_isolated_worktrees(&ctx, &mut out, &mut err);
    assert_eq!(
        text(&out),
        "ai-task: pruned worktree iso-b/done-iso-b (branch ai/done-iso-b kept)\n"
    );
    assert!(err.is_empty(), "{}", text(&err));
    assert!(
        wt_of(&repos[0], "done-iso-a").is_dir(),
        "busy project untouched"
    );
}

#[test]
fn prune_isolated_worktrees_without_projects() {
    let fx = Fixture::new();
    let ctx = Ctx {
        tree: Tree::new(fx.root().join("missing")),
        cfg: Config::default(),
        providers_dir: None,
        cli_path: None,
        home: fx.root().to_path_buf(),
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    prune_isolated_worktrees(&ctx, &mut out, &mut err);
    assert!(out.is_empty() && err.is_empty());
    assert!(!ctx.tree.locks().exists(), "no lock dir without projects/");
}

/// `ai-task --prune-worktrees` (l.505): the pruned lines, or one line
/// saying there was nothing; status 0 either way, stderr as prune's.
#[test]
fn prune_command_prints_or_says_nothing() {
    let fx = Fixture::new();
    let (ctx, _repos) = prune_projects(&fx);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(prune_command(&ctx, &mut out, &mut err), 0);
    assert_eq!(
        text(&out),
        "ai-task: pruned worktree iso-a/done-iso-a (branch ai/done-iso-a kept)\n\
         ai-task: pruned worktree iso-b/done-iso-b (branch ai/done-iso-b kept)\n"
    );
    assert!(err.is_empty(), "{}", text(&err));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(prune_command(&ctx, &mut out, &mut err), 0);
    assert_eq!(text(&out), "No finished worktree to prune.\n");
    assert!(err.is_empty(), "{}", text(&err));
}
