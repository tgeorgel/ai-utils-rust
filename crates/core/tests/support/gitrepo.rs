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
