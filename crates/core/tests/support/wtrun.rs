//! Worktree run cases: the git state both sides compare, and the
//! environment the `script.sh` stub records for each call.

use super::launcher::{Fixture, GIT_ENV};
use std::path::Path;
use std::process::{Command, Stdio};

/// The isolated project the cases use: `~/repo`, base `main`.
pub const PROJECT: &str =
    "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Base Branch\nmain\n";

/// `git -C <dir> <args>` in the `GIT_ENV` environment; stdout, empty when
/// git fails.
fn git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (k, v) in GIT_ENV {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Every run of exactly 40 hex digits becomes `<SHA>`: commit hashes differ
/// between the twin fixtures (commit times). Trees are printed abbreviated
/// (`%t`), which survives: they depend on content only.
fn mask_full_sha(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
    let mut out = String::with_capacity(s.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        let n = b[i..].iter().take_while(|&&c| hex(c)).count();
        if n == 40 {
            out.push_str(&s[copied..i]);
            out.push_str("<SHA>");
            copied = i + n;
        }
        i += n.max(1);
    }
    out.push_str(&s[copied..]);
    out
}

/// The git-visible state of `$HOME/repo`, masked: the registered worktrees,
/// each branch's commits (`tree subject`, so a branch's base shows without
/// hashes), the `branch.*` config, `info/exclude`, and for each directory
/// under `.ai-worktrees/` its status and its `ai-owner`, `ai-setup-done` and
/// `ai-setup-paths`. Empty when there is no repository.
pub fn git_state(fx: &Fixture) -> String {
    let repo = fx.root().join("repo");
    if !repo.join(".git").exists() {
        return String::new();
    }
    let mut s = String::new();
    s.push_str("# worktrees\n");
    s.push_str(&mask_full_sha(&git(
        &repo,
        &["worktree", "list", "--porcelain"],
    )));
    s.push_str("# branches\n");
    for branch in git(
        &repo,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .lines()
    {
        s.push_str(&format!("{branch}:\n"));
        s.push_str(&git(&repo, &["log", "--format=  %t %s", branch]));
    }
    s.push_str("# config\n");
    s.push_str(&git(&repo, &["config", "--get-regexp", r"^branch\."]));
    s.push_str("# exclude\n");
    s.push_str(&std::fs::read_to_string(repo.join(".git/info/exclude")).unwrap_or_default());
    let dir = repo.join(".ai-worktrees");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    for name in names {
        let wt = dir.join(&name);
        s.push_str(&format!("# .ai-worktrees/{name}\n"));
        s.push_str(&git(&wt, &["status", "--porcelain", "-uall"]));
        let gitdir = git(&wt, &["rev-parse", "--path-format=absolute", "--git-dir"]);
        let gitdir = Path::new(gitdir.trim_end());
        if gitdir.as_os_str().is_empty() || gitdir == repo.join(".git") {
            s.push_str("(not a worktree)\n");
            continue;
        }
        for f in ["ai-owner", "ai-setup-done", "ai-setup-paths"] {
            match std::fs::read_to_string(gitdir.join(f)) {
                Ok(c) => s.push_str(&format!("{f}: {c:?}\n")),
                Err(_) => s.push_str(&format!("{f}: none\n")),
            }
        }
    }
    super::mask(&s, fx.root())
}

/// `calls/N.env` of every recorded call, masked.
pub fn call_envs(fx: &Fixture) -> Vec<String> {
    let dir = fx.root().join("script/calls");
    (1..)
        .map_while(|n| std::fs::read_to_string(dir.join(format!("{n}.env"))).ok())
        .map(|s| super::mask(&s, fx.root()))
        .collect()
}

/// Every commit of `branch` in `$HOME/repo`, newest first, as
/// `git log --format=%T%n%B` prints them (full tree, whole message: the
/// `AI-Task:` trailer included), then the files of its tip. Hash-free, so
/// the twin fixtures compare equal. Empty when the branch does not exist.
pub fn branch_commits(fx: &Fixture, branch: &str) -> String {
    let repo = fx.root().join("repo");
    let rev = format!("refs/heads/{branch}");
    let mut s = git(&repo, &["log", "--format=%T%n%B", &rev, "--"]);
    if !s.is_empty() {
        s.push_str("# files\n");
        s.push_str(&git(&repo, &["ls-tree", "-r", "--name-only", &rev]));
    }
    s
}
