//! Worktree queries of `lib.sh`: what the task picker needs to skip a task
//! whose brief's shared worktree is held, dirty, by a sibling task, and the
//! base and branch helpers (`task_base_branch`, `branch_unmerged`,
//! `worktree_base_ref`, `branch_base*`, `worktree_action`,
//! `active_task_keys`), the path rewrite and the commit message. Creating,
//! claiming, landing and removing worktrees is in `life`, pruning in `prune`.
//!
//! Every git call is `git -C <dir> ...` with stdin null; nothing here reads
//! the process working directory.

use crate::project::{
    Isolation, canonical_project, project_isolation, project_working_dir_with_home,
};
use crate::taskfile::{field, field_file, project_from_task, task_slug_from_name};
use crate::tree::Tree;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

mod life;
mod prune;

pub use life::*;
pub use prune::*;

pub const WORKTREE_DIRNAME: &str = ".ai-worktrees";

/// Runs git in `dir`; stdout on success, `None` on any failure.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    git_locks(dir, args, true)
}

/// [`git`]; with `optional_locks` false, as `GIT_OPTIONAL_LOCKS=0 git`
/// (no index refresh is written by `git status`).
fn git_locks(dir: &Path, args: &[&str], optional_locks: bool) -> Option<String> {
    git_bytes(dir, args, optional_locks).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// [`git_locks`], stdout as bytes (for a caller that prints it verbatim).
pub(crate) fn git_bytes(dir: &Path, args: &[&str], optional_locks: bool) -> Option<Vec<u8>> {
    let mut cmd = Command::new("git");
    if !optional_locks {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    }
    let out = cmd
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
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
    registered_with(top, wt, true)
}

fn registered_with(top: &Path, wt: &Path, optional_locks: bool) -> bool {
    let want = format!("worktree {}", wt.to_string_lossy());
    git_locks(top, &["worktree", "list", "--porcelain"], optional_locks)
        .is_some_and(|out| out.lines().any(|l| l == want))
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
    dirty_with(wt, true)
}

fn dirty_with(wt: &Path, optional_locks: bool) -> Option<String> {
    let Some(gitdir) = worktree_gitdir(wt) else {
        return Some(String::new());
    };
    let status = ["status", "--porcelain", "--untracked-files=normal"];
    let Some(st) = git_locks(wt, &status, optional_locks) else {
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
    action_with(top, key, base, n_live, n_review, true)
}

/// `GIT_OPTIONAL_LOCKS=0 worktree_action …` (`ai-history`): the same
/// answer, and no git call takes an optional lock.
pub fn worktree_action_read_only(
    top: &Path,
    key: &str,
    base: &str,
    n_live: usize,
    n_review: usize,
) -> &'static str {
    action_with(top, key, base, n_live, n_review, false)
}

fn action_with(
    top: &Path,
    key: &str,
    base: &str,
    n_live: usize,
    n_review: usize,
    locks: bool,
) -> &'static str {
    let base = if base.is_empty() { "HEAD" } else { base };
    let wt = concat(&concat(top, WORKTREE_DIRNAME), key);
    let has_wt = registered_with(top, &wt, locks);
    if n_review > 0 {
        return "fix";
    }
    if n_live > 0 {
        return "wait";
    }
    if has_wt {
        return if dirty_with(&wt, locks).is_some() {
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

/// `${1%/}`: one trailing `/` dropped.
fn strip_slash(b: &[u8]) -> &[u8] {
    b.strip_suffix(b"/").unwrap_or(b)
}

/// awk's records: split on `\n`, a final `\n` ending the last record rather
/// than starting an empty one. Empty input has no record.
fn records(input: &[u8]) -> impl Iterator<Item = &[u8]> {
    let body = input.strip_suffix(b"\n").unwrap_or(input);
    let none = input.is_empty();
    body.split(|&b| b == b'\n').filter(move |_| !none)
}

/// awk's `split(s, A, "\034")`: empty fields kept, no field for `""`.
fn awk_split(s: &[u8]) -> Vec<&[u8]> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split(|&b| b == 0x1c).collect()
}

/// `realpath -m` (GNU): `p` made canonical with every symlink of its
/// existing prefix resolved, a missing or non-directory component kept as
/// written, `.`, `..` (on the resolved path), `//` and a trailing `/`
/// normalised. A symlink loop is not an error: as gnulib's `canonicalize`
/// in `CAN_MISSING` mode does, from the 21st symlink followed on, a symlink
/// met again (same device and inode) with the same rest of the path is kept
/// as written instead of followed. `""` gives an empty path, as
/// `$(realpath -m "")` does. A relative `p` would be resolved against the
/// process working directory, which `core` never reads: it is returned
/// unchanged.
pub fn realpath_m(p: &Path) -> PathBuf {
    let b = p.as_os_str().as_bytes();
    if b.is_empty() {
        return PathBuf::new();
    }
    if b[0] != b'/' {
        return p.to_path_buf();
    }
    // `rest[pos..]` is what is left to resolve, as gnulib keeps it: a
    // symlink's target followed by the unparsed tail, both as written.
    let (mut rest, mut pos) = (b.to_vec(), 0);
    let mut out: Vec<u8> = b"/".to_vec();
    let (mut links, mut seen) = (0usize, std::collections::HashSet::new());
    let pop = |out: &mut Vec<u8>| {
        let i = out.iter().rposition(|&c| c == b'/').unwrap_or(0);
        out.truncate(i.max(1));
    };
    loop {
        while rest.get(pos) == Some(&b'/') {
            pos += 1;
        }
        if pos == rest.len() {
            break;
        }
        let end = rest[pos..]
            .iter()
            .position(|&c| c == b'/')
            .map_or(rest.len(), |i| pos + i);
        let c = &rest[pos..end];
        match c {
            b"." => {
                pos = end;
                continue;
            }
            b".." => {
                pop(&mut out);
                pos = end;
                continue;
            }
            _ => {}
        }
        if out.len() > 1 {
            out.push(b'/');
        }
        out.extend_from_slice(c);
        pos = end;
        let name = std::ffi::OsStr::from_bytes(&out);
        let Ok(target) = std::fs::read_link(name) else {
            continue;
        };
        if links >= 20 {
            let Ok(m) = std::fs::symlink_metadata(name) else {
                continue;
            };
            if !seen.insert((m.dev(), m.ino(), rest[end..].to_vec())) {
                continue;
            }
        }
        links += 1;
        let t = target.as_os_str().as_bytes();
        rest = [t, &rest[end..]].concat();
        pos = 0;
        if t.starts_with(b"/") {
            out = b"/".to_vec();
        } else {
            pop(&mut out);
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

/// awk `find(s, i)` of `rewrite_workdir_paths`: the first position where
/// `from` occurs in `s` as a whole path (the byte before not in
/// `[A-Za-z0-9._/~$-]`, the byte after not in `[A-Za-z0-9._-]`, and not
/// followed by `/.ai-worktrees/`). The first byte of `s` has no byte
/// before. An empty `from` never matches (`index(s, "")` is 0).
fn whole_path_at(s: &[u8], from: &[u8], guard: &[u8]) -> Option<usize> {
    if from.is_empty() {
        return None;
    }
    let word = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-');
    let mut start = 0;
    while let Some(p) = s[start..].windows(from.len()).position(|w| w == from) {
        let at = start + p;
        let end = at + from.len();
        let before_ok = at == 0 || !(word(s[at - 1]) || matches!(s[at - 1], b'/' | b'~' | b'$'));
        let after_ok = s.get(end).is_none_or(|&c| !word(c));
        if before_ok && after_ok && !s[end..].starts_with(guard) {
            return Some(at);
        }
        start = at + 1;
    }
    None
}

/// `rewrite_workdir_paths` (lib.sh l.1429): every line of `input` with the
/// working directory, in each of its spellings, replaced by the worktree
/// `wt`, so a task written against the main tree runs in its worktree.
///
/// The spellings, in order: `workdir` (one trailing `/` dropped), its
/// `realpath_m` when that differs, and when `workdir` is under `home` the
/// `~/`, `$HOME/` and `${HOME}/` forms. When `container` is set and `wt` is
/// under the real working directory, `container` maps to the same place in
/// the container; when `wt` is not, the line `## Container Path ignored:
/// <workdir> is not the repository top` goes to `err` and no container
/// pair is added. Matching is bash's awk: whole path components only, a
/// path already inside `.ai-worktrees/` left alone, leftmost first and the
/// longest on a tie, the search resuming after each replacement. Works on
/// bytes; every output line ends with `\n`.
///
/// The pairs are joined with `\034` and split again, as bash's are, so the
/// lists misalign the same way when an empty spelling comes first.
pub fn rewrite_workdir_paths(
    input: &[u8],
    workdir: &Path,
    wt: &Path,
    container: &str,
    home: &Path,
    err: &mut dyn std::io::Write,
) -> Vec<u8> {
    let workdir = strip_slash(workdir.as_os_str().as_bytes());
    let wt = strip_slash(wt.as_os_str().as_bytes());
    let container = strip_slash(container.as_bytes());
    let (mut froms, mut tos) = (Vec::<u8>::new(), Vec::<u8>::new());
    let mut add = |from: &[u8], to: &[u8]| {
        if !froms.is_empty() {
            froms.push(0x1c);
        }
        froms.extend_from_slice(from);
        if !tos.is_empty() {
            tos.push(0x1c);
        }
        tos.extend_from_slice(to);
    };

    let real_path = realpath_m(std::ffi::OsStr::from_bytes(workdir).as_ref());
    let mut real = real_path.as_os_str().as_bytes();
    while let Some(r) = real.strip_suffix(b"\n") {
        real = r;
    }
    add(workdir, wt);
    if real != workdir {
        add(real, wt);
    }
    let mut home_dir = home.as_os_str().as_bytes().to_vec();
    home_dir.push(b'/');
    if let Some(rel) = workdir.strip_prefix(home_dir.as_slice()) {
        for prefix in [&b"~/"[..], b"$HOME/", b"${HOME}/"] {
            add(&[prefix, rel].concat(), wt);
        }
    }
    if !container.is_empty() {
        let mut top = real.to_vec();
        top.push(b'/');
        match wt.strip_prefix(top.as_slice()) {
            Some(rel) => add(container, &[container, b"/", rel].concat()),
            None => {
                let mut line = b"## Container Path ignored: ".to_vec();
                line.extend_from_slice(workdir);
                line.extend_from_slice(b" is not the repository top\n");
                let _ = err.write_all(&line);
            }
        }
    }

    let (f, t) = (awk_split(&froms), awk_split(&tos));
    let guard = format!("/{WORKTREE_DIRNAME}/");
    let mut out = Vec::with_capacity(input.len());
    for line in records(input) {
        let mut s = line;
        loop {
            let mut best: Option<(usize, usize)> = None;
            for (i, from) in f.iter().enumerate() {
                let Some(p) = whole_path_at(s, from, guard.as_bytes()) else {
                    continue;
                };
                let better = match best {
                    None => true,
                    Some((b, bp)) => p < bp || (p == bp && from.len() > f[b].len()),
                };
                if better {
                    best = Some((i, p));
                }
            }
            let Some((b, bp)) = best else {
                out.extend_from_slice(s);
                break;
            };
            out.extend_from_slice(&s[..bp]);
            out.extend_from_slice(t.get(b).copied().unwrap_or_default());
            s = &s[bp + f[b].len()..];
        }
        out.push(b'\n');
    }
    out
}

/// `[[:space:]]` in the C locale.
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `commit_message_from_report` (ai-task l.215): the body of the report's
/// `## Suggested Commit Message` section (a line starting with that text),
/// up to the next `## ` heading or a `---` rule (trailing whitespace
/// allowed), with code-fence lines (```` ``` ```` or `~~~` after leading
/// whitespace) and leading and trailing blank lines dropped. A repeated
/// heading line is skipped, not a terminator. Every line ends with `\n`;
/// no section gives nothing.
pub fn commit_message_from_report(report: &[u8]) -> Vec<u8> {
    let mut found = false;
    let mut lines: Vec<&[u8]> = Vec::new();
    for line in records(report) {
        if line.starts_with(b"## Suggested Commit Message") {
            found = true;
            continue;
        }
        if !found {
            continue;
        }
        let rule = line
            .strip_prefix(b"---")
            .is_some_and(|r| r.iter().all(|&c| is_space(c)));
        if line.starts_with(b"## ") || rule {
            break;
        }
        let text = &line[line.iter().take_while(|&&c| is_space(c)).count()..];
        if text.starts_with(b"```") || text.starts_with(b"~~~") {
            continue;
        }
        lines.push(line);
    }
    let blank = |l: &&&[u8]| l.iter().all(|&c| is_space(c));
    let first = lines.iter().take_while(blank).count();
    let last = lines.len() - lines[first..].iter().rev().take_while(blank).count();
    let mut out = Vec::new();
    for l in &lines[first..last] {
        out.extend_from_slice(l);
        out.push(b'\n');
    }
    out
}
