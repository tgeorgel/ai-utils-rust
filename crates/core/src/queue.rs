//! Inbox order and dependency location, mirroring `lib.sh`
//! (`slug_file_in_dir`, `locate_dep_slug`, `blocked_inbox_tasks`) and
//! `ai-task` (`inbox_by_age`, `dep_satisfied`).

use crate::taskfile::depends_on_from_task;
use crate::tree::Tree;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Content of a task file as bash tools see it (lossy, empty if unreadable).
fn read_lossy(path: &Path) -> String {
    fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// `basename "$f" .md`, raw bytes: the suffix is kept when it is the whole
/// name. The one task name the precondition marker, the picker and the
/// claim all use.
pub fn task_stem(path: &Path) -> OsString {
    let n = path.file_name().unwrap_or_default().as_bytes();
    match n.strip_suffix(b".md") {
        Some(s) if !s.is_empty() => OsStr::from_bytes(s).to_owned(),
        _ => OsStr::from_bytes(n).to_owned(),
    }
}

/// [`task_stem`] as text (lossy), for messages, sessions and state files.
pub fn task_name(path: &Path) -> String {
    task_stem(path).to_string_lossy().into_owned()
}

/// `inbox_by_age` (ai-task): [`md_by_age`] of the inbox.
pub fn inbox_by_age(tree: &Tree) -> Vec<PathBuf> {
    md_by_age(&tree.inbox())
}

/// `find DIR -maxdepth 1 -type f -name '*.md' -printf '%T@ %p\n' | sort -n |
/// cut -d' ' -f2-` (`inbox_by_age` in ai-task, the oldest brief in
/// ai-brief). Regular files only (symlinks are not followed), oldest mtime
/// first at full precision, ties by path bytes (the `sort` last-resort
/// comparison). A missing directory lists nothing.
pub fn md_by_age(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<(SystemTime, PathBuf)> = rd
        .filter_map(Result::ok)
        .filter(|e| e.file_name().as_bytes().ends_with(b".md"))
        .filter_map(|e| {
            let md = fs::symlink_metadata(e.path()).ok()?;
            md.is_file().then(|| (md.modified().ok(), e.path()))
        })
        .filter_map(|(m, p)| m.map(|m| (m, p)))
        .collect();
    v.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.as_os_str().as_bytes().cmp(b.1.as_os_str().as_bytes()))
    });
    v.into_iter().map(|(_, p)| p).collect()
}

/// `find DIR -maxdepth 1 -type f -name "*_<tail>"`: a regular file (symlinks
/// not followed) whose name ends in `_<tail>`.
fn find_suffix(dir: &Path, tail: &str) -> bool {
    let want = format!("_{tail}");
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    rd.filter_map(Result::ok).any(|e| {
        e.file_name().as_bytes().ends_with(want.as_bytes())
            && fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_file())
    })
}

/// `[ -f path ]`: follows symlinks.
fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// `slug_file_in_dir` (lib.sh l.493): true if `dir` holds `<slug><suffix>` or
/// `*_<slug><suffix>`; for suffix `.md` also `<slug>.task.md` or
/// `*_<slug>.task.md`. An empty slug or a missing directory is false.
pub fn slug_file_in_dir(dir: &Path, suffix: &str, slug: &str) -> bool {
    if slug.is_empty() || !dir.is_dir() {
        return false;
    }
    if is_file(&dir.join(format!("{slug}{suffix}"))) || find_suffix(dir, &format!("{slug}{suffix}"))
    {
        return true;
    }
    suffix == ".md"
        && (is_file(&dir.join(format!("{slug}.task.md")))
            || find_suffix(dir, &format!("{slug}.task.md")))
}

/// Where a `## Depends-on` slug lives (`locate_dep_slug` words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepLocation {
    None,
    Done,
    Review,
    Inbox,
    Run,
    Backlog,
    Missing,
}

impl DepLocation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Done => "done",
            Self::Review => "review",
            Self::Inbox => "inbox",
            Self::Run => "run",
            Self::Backlog => "backlog",
            Self::Missing => "missing",
        }
    }
}

/// `locate_dep_slug` (lib.sh l.511): one trailing `.md` is dropped, then
/// review, run, inbox, backlog-for-review, then `done/*.task.md`.
pub fn locate_dep_slug(tree: &Tree, slug: &str) -> DepLocation {
    let slug = slug.strip_suffix(".md").unwrap_or(slug);
    if slug.is_empty() {
        return DepLocation::None;
    }
    let md = |d: PathBuf| slug_file_in_dir(&d, ".md", slug);
    if md(tree.review()) {
        DepLocation::Review
    } else if md(tree.run()) {
        DepLocation::Run
    } else if md(tree.inbox()) {
        DepLocation::Inbox
    } else if md(tree.backlog_review()) {
        DepLocation::Backlog
    } else if slug_file_in_dir(&tree.done(), ".task.md", slug) {
        DepLocation::Done
    } else {
        DepLocation::Missing
    }
}

/// `dep_satisfied` (ai-task l.198), on task content: no `## Depends-on` is
/// satisfied; otherwise the slug (one `.md` dropped) must not be in run,
/// review or inbox and `done/` must hold `*_<slug>.task.md`.
pub fn dep_satisfied(tree: &Tree, task: &str) -> bool {
    let Some(dep) = depends_on_from_task(task) else {
        return true;
    };
    let dep = dep.strip_suffix(".md").unwrap_or(&dep);
    if slug_file_in_dir(&tree.run(), ".md", dep)
        || slug_file_in_dir(&tree.review(), ".md", dep)
        || slug_file_in_dir(&tree.inbox(), ".md", dep)
    {
        return false;
    }
    find_suffix(&tree.done(), &format!("{dep}.task.md"))
}

/// One row of `blocked_inbox_tasks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    /// Basename without `.md`.
    pub task: String,
    pub dep: String,
    pub loc: DepLocation,
}

/// `blocked_inbox_tasks` (lib.sh l.576): inbox tasks (oldest first) whose
/// dependency is declared and not located in `done/`.
pub fn blocked_inbox_tasks(tree: &Tree) -> Vec<Blocked> {
    inbox_by_age(tree)
        .into_iter()
        .filter_map(|f| {
            let dep = depends_on_from_task(&read_lossy(&f))?;
            let dep = dep.strip_suffix(".md").unwrap_or(&dep).to_owned();
            if dep.is_empty() {
                return None;
            }
            let loc = locate_dep_slug(tree, &dep);
            if loc == DepLocation::Done {
                return None;
            }
            let name = f.file_name()?.to_string_lossy().into_owned();
            let task = name.strip_suffix(".md").unwrap_or(&name).to_owned();
            Some(Blocked { task, dep, loc })
        })
        .collect()
}
