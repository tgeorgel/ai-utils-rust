//! Synthetic git repositories for worktree tests.

use ai_core::tree::Tree;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn git(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success(), "git {args:?}");
}

pub struct Fixture {
    pub _dir: tempfile::TempDir,
    pub tree: Tree,
    pub home: PathBuf,
    pub top: PathBuf,
}

/// A repo with one commit and a tree whose project `iso` (isolation
/// `isolation`) works in it. `top` is the path git itself reports.
pub fn fixture(isolation: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let top = base.join("repo");
    fs::create_dir_all(&top).unwrap();
    git(&top, &["init", "-q"]);
    fs::write(top.join("a.txt"), "a").unwrap();
    git(&top, &["add", "."]);
    git(&top, &["commit", "-q", "-m", "init"]);
    let tree = Tree::new(base.join("tasks"));
    fs::create_dir_all(tree.projects()).unwrap();
    fs::create_dir_all(tree.inbox()).unwrap();
    fs::write(
        tree.projects().join("iso.md"),
        format!(
            "# iso\n\n## Working Directory\n{}\n\n## Isolation\n{isolation}\n",
            top.display()
        ),
    )
    .unwrap();
    Fixture {
        _dir: dir,
        tree,
        home: base.join("home"),
        top,
    }
}

pub fn task(f: &Fixture, name: &str, body: &str) -> PathBuf {
    let p = f.tree.inbox().join(name);
    fs::write(&p, body).unwrap();
    p
}

/// Registers `<top>/.ai-worktrees/<key>` and returns it.
pub fn add_worktree(f: &Fixture, key: &str) -> PathBuf {
    let wt = f.top.join(".ai-worktrees").join(key);
    git(
        &f.top,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &format!("ai/{key}"),
            wt.to_str().unwrap(),
        ],
    );
    wt
}

/// Branch `name` from `from` with one commit adding `<file>` = `text`, made in
/// a throwaway worktree under `scratch` that is removed again. The repo is a
/// `launcher::Fixture::git_repo`.
pub fn branch_with_commit(
    repo: &Path,
    scratch: &Path,
    name: &str,
    from: &str,
    file: &str,
    text: &str,
) {
    use super::launcher::git_in;
    let wt = scratch.join(format!("wt-{}", name.replace('/', "-")));
    git_in(repo, &["branch", "-q", name, from]);
    git_in(repo, &["worktree", "add", "-q", wt.to_str().unwrap(), name]);
    fs::write(wt.join(file), text).unwrap();
    git_in(&wt, &["add", "-A"]);
    git_in(&wt, &["commit", "-q", "-m", "task commit"]);
    git_in(
        repo,
        &["worktree", "remove", "--force", wt.to_str().unwrap()],
    );
}

/// One commit of `<file>` = `text` on the checked-out branch.
pub fn commit_file(repo: &Path, file: &str, text: &str, msg: &str) {
    use super::launcher::git_in;
    fs::write(repo.join(file), text).unwrap();
    git_in(repo, &["add", file]);
    git_in(repo, &["commit", "-q", "-m", msg]);
}

/// Registers `<repo>/.ai-worktrees/<key>` on a new `ai/<key>` from `main`,
/// with the exclude entry `worktree_ensure` writes.
pub fn add_ai_worktree(repo: &Path, key: &str) -> PathBuf {
    use super::launcher::git_in;
    let exclude = repo.join(".git/info/exclude");
    let mut text = fs::read_to_string(&exclude).unwrap_or_default();
    if !text.lines().any(|l| l == "/.ai-worktrees/") {
        text.push_str("/.ai-worktrees/\n");
        fs::write(&exclude, text).unwrap();
    }
    let wt = repo.join(".ai-worktrees").join(key);
    let branch = format!("ai/{key}");
    git_in(
        repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &branch,
            wt.to_str().unwrap(),
            "main",
        ],
    );
    wt
}

/// The tree of `test_worktree.sh`'s `task_base_branch` block: project `based`
/// (base `main`), no project `plain`, briefs with and without a base, a gone
/// brief, `~/home-brief.md`, and one inbox task per case. Returns the inbox.
pub fn base_branch_tree(fx: &super::launcher::Fixture) -> PathBuf {
    let t = fx.tasks();
    fs::create_dir_all(t.join("projects")).unwrap();
    fs::create_dir_all(t.join("briefs/done")).unwrap();
    fs::write(
        t.join("projects/based.md"),
        "## Isolation: worktree\n\n## Base Branch: main\n",
    )
    .unwrap();
    let based = t.join("briefs/done/based-brief.md");
    fs::write(&based, "# brief\n\n## Base Branch: `feature/x`\n").unwrap();
    let plain = t.join("briefs/done/plain-brief.md");
    fs::write(&plain, "# brief without a base\n").unwrap();
    let gone = t.join("briefs/done/gone-brief.md");
    fs::copy(&based, fx.root().join("home-brief.md")).unwrap();
    let bt = t.join("inbox");
    let w = |name: &str, body: String| fs::write(bt.join(name), body).unwrap();
    let with_brief = |b: &Path| format!("## Project\nbased\n\n## Brief\n{}\n", b.display());
    w(
        "2026-10-30_own.md",
        format!(
            "## Project\nbased\n\n## Base Branch\nfeature/task\n\n## Brief\n{}\n",
            based.display()
        ),
    );
    w("2026-10-30_from-brief.md", with_brief(&based));
    w(
        "2026-10-30_tilde.md",
        "## Project\nbased\n\n## Brief\n`~/home-brief.md`\n".into(),
    );
    w("2026-10-30_plain.md", with_brief(&plain));
    w("2026-10-30_gone.md", with_brief(&gone));
    w("2026-10-30_none.md", "## Project\nbased\n".into());
    w("2026-10-30_unset.md", "## Project\nplain\n".into());
    bt
}
