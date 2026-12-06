//! Pruning finished worktrees: `worktree_prune` (lib.sh l.1379) and the
//! sweep's `prune_isolated_worktrees` (ai-task l.229).

use super::life::{git_worktree_prune, strip_slash};
use super::{
    WORKTREE_DIRNAME, active_task_keys, concat, git, trim_nl, worktree_container_path,
    worktree_dirty, worktree_registered, worktree_remove, worktree_teardown,
};
use crate::ctx::Ctx;
use crate::locks::try_lock;
use crate::project::{
    Isolation, canonical_project, project_isolation, project_working_dir_with_home,
};
use crate::taskfile::{field_file, section_file};
use crate::tree::Tree;
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `"$dir"/*` names in bash glob order (C locale): no dotfiles, byte order.
fn glob(dir: &Path) -> Vec<OsString> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<OsString> = entries
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| !n.as_bytes().starts_with(b"."))
        .collect();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    names
}

/// `rm -rf -- <path>`: keeps going past what it cannot delete.
fn rm_rf(path: &Path) -> bool {
    Command::new("rm")
        .arg("-rf")
        .arg("--")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `worktree_prune` (l.1379): removes the worktrees of the repository of
/// `workdir` whose key no task in flight uses (`active_task_keys`), and
/// returns their slugs. A dirty worktree is kept silently; branches are
/// never deleted.
///
/// Every non-dot directory of `<top>/.ai-worktrees/` (symlinks to one
/// included, then skipped) is a candidate: a registered worktree goes
/// through `worktree_remove`; an unregistered one with no `.git` entry is a
/// leftover, removed with `rm -rf` after its teardown. Failures go to `err`.
pub fn worktree_prune(
    tree: &Tree,
    workdir: &Path,
    teardown: &str,
    container: &str,
    proj: &str,
    err: &mut dyn Write,
) -> Vec<String> {
    let Some(top) = git(workdir, &["rev-parse", "--show-toplevel"]) else {
        return Vec::new();
    };
    let top = PathBuf::from(trim_nl(&top));
    let base = concat(&top, WORKTREE_DIRNAME);
    if !base.is_dir() {
        return Vec::new();
    }
    let active = active_task_keys(tree, None);
    let cpath = worktree_container_path(workdir, container);
    git_worktree_prune(&top, err);
    let mut pruned = Vec::new();
    for name in glob(&base) {
        let slug = name.to_string_lossy().into_owned();
        let path = base.join(&name);
        if !path.is_dir() {
            continue;
        }
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        if active.contains(&slug) {
            continue;
        }
        if worktree_registered(&top, &path) {
            if worktree_dirty(&path).is_some() {
                continue;
            }
            if worktree_remove(workdir, &slug, teardown, container, proj, &[], err) {
                pruned.push(slug);
            }
            continue;
        }
        if std::fs::symlink_metadata(path.join(".git")).is_ok() {
            continue;
        }
        worktree_teardown(
            &path,
            strip_slash(workdir),
            teardown,
            &cpath,
            proj,
            &[],
            err,
        );
        if rm_rf(&path) {
            pruned.push(slug);
        } else {
            let _ = err.write_all(b"could not remove leftover worktree directory ");
            let _ = err.write_all(path.as_os_str().as_bytes());
            let _ = err.write_all(b" (permission denied?)\n");
        }
    }
    git_worktree_prune(&top, err);
    pruned
}

/// `sed "s|^|<prefix>|"`: every line prefixed, a missing final newline
/// kept missing.
pub(crate) fn prefix_lines(buf: &[u8], prefix: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(buf.len());
    for line in buf.split_inclusive(|&c| c == b'\n') {
        out.extend_from_slice(prefix);
        out.extend_from_slice(line);
    }
    out
}

/// `prune_isolated_worktrees` (ai-task l.229): `worktree_prune` in every
/// `## Isolation: worktree` project whose working directory exists, with
/// its `## Worktree Teardown` and `## Container Path`, under its project
/// lock taken without waiting: a busy project is skipped silently. Its
/// `err` lines go to `err` prefixed `ai-task: worktree prune <proj>: `;
/// each pruned slug is one `ai-task: pruned worktree <proj>/<slug> (branch
/// ai/<slug> kept)` line on `out`.
///
/// Bash's `mkdir -p "$LOCK_DIR"` aborting the sweep under `set -e` has no
/// equivalent: a lock that cannot be opened skips the project.
pub fn prune_isolated_worktrees(ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write) {
    let tree = &ctx.tree;
    let projects = tree.projects();
    if !projects.is_dir() {
        return;
    }
    let _ = std::fs::create_dir_all(tree.locks());
    for name in glob(&projects) {
        let Some(proj) = name.as_bytes().strip_suffix(b".md") else {
            continue;
        };
        let file = projects.join(&name);
        if !file.is_file() {
            continue;
        }
        let proj = String::from_utf8_lossy(proj).into_owned();
        if project_isolation(tree, &proj) != Ok(Isolation::Worktree) {
            continue;
        }
        let Some(wd) = project_working_dir_with_home(tree, &proj, &ctx.home) else {
            continue;
        };
        if !wd.is_dir() {
            continue;
        }
        let teardown = section_file(&file, "Worktree Teardown");
        let container = field_file(&file, "Container Path").replace('`', "");
        let lock = tree.project_lock(&canonical_project(tree, &proj).unwrap_or_default());
        let mut buf = Vec::new();
        let removed = match try_lock(&lock) {
            Ok(Some(_guard)) => worktree_prune(tree, &wd, &teardown, &container, &proj, &mut buf),
            _ => Vec::new(),
        };
        let prefix = format!("ai-task: worktree prune {proj}: ");
        let _ = err.write_all(&prefix_lines(&buf, prefix.as_bytes()));
        for slug in removed.iter().filter(|s| !s.is_empty()) {
            let _ = writeln!(
                out,
                "ai-task: pruned worktree {proj}/{slug} (branch ai/{slug} kept)"
            );
        }
    }
}

/// `ai-task --prune-worktrees` (l.505): [`prune_isolated_worktrees`] on
/// demand. Its lines go to `out` once it is done (bash collects them in
/// `$(...)`), or `No finished worktree to prune.` when there are none; its
/// `err` lines go to `err` as they come. No provider is loaded and no agent
/// called. Always 0.
pub fn prune_command(ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let mut pruned = Vec::new();
    prune_isolated_worktrees(ctx, &mut pruned, err);
    let _ = if pruned.is_empty() {
        writeln!(out, "No finished worktree to prune.")
    } else {
        out.write_all(&pruned)
    };
    0
}
