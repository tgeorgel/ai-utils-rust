//! Worktree queries of `lib.sh`: what the task picker needs to skip a task
//! whose brief's shared worktree is held, dirty, by a sibling task, and the
//! base and branch helpers (`task_base_branch`, `branch_unmerged`,
//! `worktree_base_ref`, `branch_base*`, `worktree_action`,
//! `active_task_keys`). Creating and removing worktrees is not here.
//!
//! Every git call is `git -C <dir> ...` with stdin null and stderr discarded;
//! nothing here reads the process working directory.

use crate::project::{
    Isolation, canonical_project, project_isolation, project_working_dir_with_home,
};
use crate::taskfile::{field, field_file, project_from_task, task_slug_from_name};
use crate::tree::Tree;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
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

/// Shell string concatenation `<dir>/<rest>`: unlike `Path::join`, a `rest`
/// starting with `/` does not replace `dir`.
fn concat(dir: &Path, rest: &str) -> PathBuf {
    let mut p = OsString::from(dir.as_os_str());
    p.push("/");
    p.push(rest);
    PathBuf::from(p)
}

/// `task_base_branch` (l.910): the `## Base Branch` a task's worktree starts
/// from, first non-empty of the task's own (`content`, the file at
/// `_task_path`), its `## Brief`'s (a leading `~/` expanded through `home`),
/// and project `proj`'s. Backticks are removed from each value. Empty when
/// none is set. A brief that cannot be read falls through to the project; so
/// does a relative brief path, which bash would resolve against its own
/// working directory and `core` never reads.
pub fn task_base_branch(
    _task_path: &Path,
    content: &str,
    tree: &Tree,
    proj: &str,
    home: &Path,
) -> String {
    let mut base = field(content, "Base Branch").replace('`', "");
    if base.is_empty() {
        let brief = field(content, "Brief").replace('`', "");
        let brief = match brief.strip_prefix("~/") {
            Some(rest) => concat(home, rest),
            None => PathBuf::from(brief),
        };
        if brief.is_absolute() {
            base = field_file(&brief, "Base Branch").replace('`', "");
        }
    }
    if base.is_empty() && !proj.is_empty() {
        let file = concat(&tree.projects(), &format!("{proj}.md"));
        base = field_file(&file, "Base Branch").replace('`', "");
    }
    base
}

/// `branch_unmerged` (l.981): `branch` carries a patch `base` lacks, by
/// `git cherry` (patch id, so a rebased or cherry-picked copy is merged).
/// Any git error reads as unmerged.
pub fn branch_unmerged(repo: &Path, branch: &str, base: &str) -> bool {
    git(repo, &["cherry", base, branch]).is_none_or(|out| out.lines().any(|l| l.starts_with('+')))
}

/// `worktree_base_ref` (l.995): the ref a new task branch starts from: the
/// parent's `ai/<slug>` while it exists and is unmerged into the base, else
/// the base, else `HEAD`. A named base that does not resolve to a commit is
/// an `Err` carrying bash's message.
pub fn worktree_base_ref(workdir: &Path, parent: &str, base: &str) -> Result<String, String> {
    let base = if base.is_empty() {
        "HEAD"
    } else {
        let commit = format!("{base}^{{commit}}");
        if git(workdir, &["rev-parse", "--verify", "--quiet", &commit]).is_none() {
            return Err(format!(
                "base branch '{base}' does not resolve in {}",
                workdir.display()
            ));
        }
        base
    };
    if let Some(pslug) = (!parent.is_empty())
        .then(|| worktree_slug(parent))
        .flatten()
    {
        let pbranch = format!("ai/{pslug}");
        let refname = format!("refs/heads/{pbranch}");
        if git(workdir, &["show-ref", "--verify", "--quiet", &refname]).is_some()
            && branch_unmerged(workdir, &pbranch, base)
        {
            return Ok(pbranch);
        }
    }
    Ok(base.to_owned())
}

fn base_config_key(key: &str) -> String {
    format!("branch.ai/{key}.aiBase")
}

/// `branch_base_record` (l.1351): records `base` as `branch.ai/<key>.aiBase`
/// unless a value is already there (first wins) or `base` is empty. False
/// only when git refuses to write it.
pub fn branch_base_record(repo: &Path, key: &str, base: &str) -> bool {
    if base.is_empty() {
        return true;
    }
    let k = base_config_key(key);
    git(repo, &["config", "--get", &k]).is_some() || git(repo, &["config", &k, base]).is_some()
}

/// `branch_base` (l.1358): the recorded base of `ai/<key>`, else `fallback`,
/// else `HEAD` (an empty value counts as unset, as in `${x:-y}`).
pub fn branch_base(repo: &Path, key: &str, fallback: &str) -> String {
    let base = git(repo, &["config", "--get", &base_config_key(key)])
        .map(|s| trim_nl(&s).to_owned())
        .unwrap_or_default();
    if !base.is_empty() {
        base
    } else if !fallback.is_empty() {
        fallback.to_owned()
    } else {
        "HEAD".to_owned()
    }
}

/// `worktree_action` (l.1324): the next human action for `ai/<key>`, first
/// match wins: `fix` (a task in review), `wait` (tasks live), `commit` or
/// `prune` (a dirty or clean registered worktree), `merge` (unmerged into
/// `base`, `HEAD` when empty), else `done`.
pub fn worktree_action(
    top: &Path,
    key: &str,
    base: &str,
    n_live: usize,
    n_review: usize,
) -> &'static str {
    let base = if base.is_empty() { "HEAD" } else { base };
    let wt = concat(&concat(top, WORKTREE_DIRNAME), key);
    let has_wt = worktree_registered(top, &wt);
    if n_review > 0 {
        return "fix";
    }
    if n_live > 0 {
        return "wait";
    }
    if has_wt {
        return if worktree_dirty(&wt).is_some() {
            "commit"
        } else {
            "prune"
        };
    }
    let branch = format!("ai/{key}");
    let refname = format!("refs/heads/{branch}");
    if git(top, &["show-ref", "--verify", "--quiet", &refname]).is_some()
        && branch_unmerged(top, &branch, base)
    {
        return "merge";
    }
    "done"
}

/// `active_task_keys` (l.1300): the worktree key of every `*.md` regular
/// file (symlinks followed, dotfiles skipped) in `inbox/`, `run/` and
/// `review/`, in that order and by byte order within each, duplicates kept.
/// `exclude` drops the file it names (same device and inode); a task with no
/// key is skipped.
pub fn active_task_keys(tree: &Tree, exclude: Option<&Path>) -> Vec<String> {
    let id = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let excluded = exclude.filter(|p| !p.as_os_str().is_empty()).and_then(id);
    let mut keys = Vec::new();
    for dir in [tree.inbox(), tree.run(), tree.review()] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut names: Vec<OsString> = entries
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| {
                let b = n.as_bytes();
                b.ends_with(b".md") && !b.starts_with(b".")
            })
            .collect();
        names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        for name in names {
            let f = dir.join(name);
            if !std::fs::metadata(&f).is_ok_and(|m| m.is_file()) {
                continue;
            }
            if excluded.is_some() && id(&f) == excluded {
                continue;
            }
            let content = std::fs::read(&f)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            keys.extend(worktree_key(&f, &content));
        }
    }
    keys
}
