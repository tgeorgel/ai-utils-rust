//! Read-only worktree queries: the part of `lib.sh`'s worktree helpers the
//! task picker needs to skip a task whose brief's shared worktree is held,
//! dirty, by a sibling task. Creating and removing worktrees is not here.
//!
//! Every git call is `git -C <dir> ...` with stdin null and stderr discarded;
//! nothing here reads the process working directory.

use crate::project::{
    Isolation, canonical_project, project_isolation, project_working_dir_with_home,
};
use crate::taskfile::{field, project_from_task, task_slug_from_name};
use crate::tree::Tree;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const WORKTREE_DIRNAME: &str = ".ai-worktrees";

/// Runs git in `dir`; stdout on success, `None` on any failure.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Shell `$(...)`: trailing newlines dropped.
fn trim_nl(s: &str) -> &str {
    s.trim_end_matches('\n')
}

/// `worktree_slug`: slug of the name, `[A-Za-z0-9._-]` only, one leading `.`
/// dropped, and git must accept `ai/<slug>` as a branch.
pub fn worktree_slug(name: &str) -> Option<String> {
    let slug: String = task_slug_from_name(name)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    let slug = slug.strip_prefix('.').unwrap_or(&slug);
    if slug.is_empty() {
        return None;
    }
    // Needs no repository; "/" keeps it independent of our own cwd.
    let ok = Command::new("git")
        .args(["check-ref-format", "--branch", &format!("ai/{slug}")])
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    ok.then(|| slug.to_owned())
}

/// `worktree_key`: the slug of the `## Brief` basename (backticks removed),
/// else of the task's own name, iterated to a fixed point (at most 3 passes).
pub fn worktree_key(task_path: &Path, content: &str) -> Option<String> {
    let brief: String = field(content, "Brief").replace('`', "");
    let mut key = if brief.is_empty() {
        None
    } else {
        worktree_slug(&brief)
    };
    if key.is_none() {
        key = Some(worktree_slug(&task_path.to_string_lossy())?);
    }
    let mut key = key?;
    for _ in 0..3 {
        let next = worktree_slug(&key)?;
        if next == key {
            break;
        }
        key = next;
    }
    Some(key)
}

/// `worktree_gitdir`: the absolute git dir of a worktree.
pub fn worktree_gitdir(wt: &Path) -> Option<PathBuf> {
    git(wt, &["rev-parse", "--path-format=absolute", "--git-dir"])
        .map(|s| PathBuf::from(trim_nl(&s)))
}

/// `worktree_registered`: git lists `wt` as a worktree of the repo at `top`.
pub fn worktree_registered(top: &Path, wt: &Path) -> bool {
    let want = format!("worktree {}", wt.to_string_lossy());
    git(top, &["worktree", "list", "--porcelain"]).is_some_and(|out| out.lines().any(|l| l == want))
}

/// `worktree_owner`: contents of `<gitdir>/ai-owner`, empty when none.
pub fn worktree_owner(wt: &Path) -> String {
    let Some(gitdir) = worktree_gitdir(wt) else {
        return String::new();
    };
    std::fs::read(gitdir.join("ai-owner"))
        .map(|b| trim_nl(&String::from_utf8_lossy(&b)).to_owned())
        .unwrap_or_default()
}

/// `worktree_dirty`: porcelain lines not listed in `<gitdir>/ai-setup-paths`.
/// `Some` when dirty. An unreadable status counts as dirty (`Some("")`).
pub fn worktree_dirty(wt: &Path) -> Option<String> {
    let Some(gitdir) = worktree_gitdir(wt) else {
        return Some(String::new());
    };
    let Some(st) = git(wt, &["status", "--porcelain", "--untracked-files=normal"]) else {
        return Some(String::new());
    };
    let skip: Vec<String> = std::fs::read(gitdir.join("ai-setup-paths"))
        .map(|b| {
            String::from_utf8_lossy(&b)
                .lines()
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let kept: Vec<&str> = st
        .lines()
        .filter(|l| {
            let path = l.get(3..).unwrap_or("");
            let path = path.strip_suffix('/').unwrap_or(path);
            !skip.iter().any(|s| s == path)
        })
        .filter(|l| !l.is_empty())
        .collect();
    (!kept.is_empty()).then(|| kept.join("\n"))
}

/// `worktree_blocker`: the slug of the task owning this task's shared
/// worktree while it holds uncommitted work, else `None`. No git call unless
/// the task has `## Brief` and its project is `worktree`-isolated.
pub fn worktree_blocker(tree: &Tree, task_path: &Path, home: &Path) -> Option<String> {
    let content = std::fs::read(task_path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    if field(&content, "Brief").is_empty() {
        return None;
    }
    let proj = project_from_task(&content);
    if proj.is_empty() {
        return None;
    }
    let proj = canonical_project(tree, &proj)?;
    if project_isolation(tree, &proj) != Ok(Isolation::Worktree) {
        return None;
    }
    let wd = project_working_dir_with_home(tree, &proj, home)?;
    let top = PathBuf::from(trim_nl(&git(&wd, &["rev-parse", "--show-toplevel"])?));
    let key = worktree_key(task_path, &content)?;
    let wt = top.join(WORKTREE_DIRNAME).join(key);
    if !worktree_registered(&top, &wt) {
        return None;
    }
    let owner = worktree_owner(&wt);
    if owner.is_empty() || Some(&owner) == worktree_slug(&task_path.to_string_lossy()).as_ref() {
        return None;
    }
    worktree_dirty(&wt)?;
    Some(owner)
}
