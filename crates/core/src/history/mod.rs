//! `ai-history`: what was done on a project, and where it stands now.
//!
//! The facts are rebuilt from the task tree on every run: one index of
//! every task file naming a project (`collect`), the project list
//! (`facts::list`), and one project's NOW, RECENT and BRIEFS
//! (`facts::print_facts`). Nothing here writes anything; the cached WHERE
//! THINGS STAND paragraph (`stand`) is the script's only write.
//!
//! Bash cuts and pads bytes (C locale), so the text is handled as bytes:
//! file names and file contents are never decoded where bash prints them.

pub mod facts;
pub mod stand;

use crate::brief::text::{is_space, records};
use crate::ctx::Ctx;
use crate::project::{
    alias_of, canonical_project, project_files, project_isolation, project_working_dir_with_home,
};
use crate::run::io_text;
use crate::scheduled::{concat, first_token};
use crate::taskfile::{field_file, section};
use crate::tree::Tree;
use chrono::{DateTime, FixedOffset};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The colours of the view: `tput` output when stdout is a terminal and
/// `NO_COLOR` is unset (1c decides), all empty otherwise.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Palette {
    pub bold: String,
    pub red: String,
    pub green: String,
    pub yellow: String,
    pub cyan: String,
    pub dim: String,
    pub reset: String,
}

impl Palette {
    /// No colour at all.
    pub fn plain() -> Palette {
        Palette::default()
    }
}

/// Where a task file of the index lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    /// `done/*.task.md` (a report beside it is not a task).
    Done,
    Inbox,
    Run,
    Review,
    Backlog,
    Suggestion,
}

/// Every task file of the tree that names a project, as bash's three
/// parallel arrays: canonical project, where it is, path. In bash's order:
/// `done/`, `inbox/`, `run/`, `review/`, `backlog-for-review/` (each in
/// directory order), then `suggestions/`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rows {
    pub projects: Vec<String>,
    pub wheres: Vec<Where>,
    pub paths: Vec<PathBuf>,
}

/// `_index`'s awk rule on one file: the first token of the first line
/// starting with something other than `#` once a line starting `## Project`
/// was seen (a prefix match: `## Projects` counts); a line starting `##`
/// first ends the search with nothing. A whitespace-only line gives an
/// empty token (`Some("")`), which the index skips.
pub fn index_token(content: &[u8]) -> Option<String> {
    let mut found = false;
    for line in records(content) {
        if line.starts_with(b"## Project") {
            found = true;
        } else if found && line.first().is_some_and(|&b| b != b'#') {
            return Some(first_token(&String::from_utf8_lossy(line)).to_owned());
        } else if found && line.starts_with(b"##") {
            return None;
        }
    }
    None
}

/// `_canon`: a raw `## Project` token to its canonical project, with the
/// alias table built once. Same rule as `canonical_project`, except the
/// value is `${raw##*/}` (a token ending in `/` sanitises away), and the
/// answers are cached.
pub struct Canon {
    projects: PathBuf,
    alias_of: HashMap<String, String>,
    cache: HashMap<String, String>,
}

impl Canon {
    /// Reads every `projects/*.md`'s `## Aliases` (the first project in
    /// glob order wins an alias).
    pub fn new(tree: &Tree) -> Canon {
        let mut alias_table = HashMap::new();
        if tree.projects().is_dir() {
            for (stem, path) in project_files(tree) {
                let Ok(bytes) = fs::read(&path) else { continue };
                let c = String::from_utf8_lossy(&bytes);
                for line in section(&c, "Aliases").lines() {
                    let alias = alias_of(line);
                    if !alias.is_empty() {
                        alias_table.entry(alias).or_insert_with(|| stem.clone());
                    }
                }
            }
        }
        Canon {
            projects: tree.projects(),
            alias_of: alias_table,
            cache: HashMap::new(),
        }
    }

    pub fn canon(&mut self, raw: &str) -> String {
        if let Some(v) = self.cache.get(raw) {
            return v.clone();
        }
        let tail = raw.rsplit('/').next().unwrap_or(raw);
        let value: String = tail
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .collect();
        let out = if value.is_empty() {
            "_unnamed".to_owned()
        } else if concat(&self.projects, format!("{value}.md")).is_file() {
            value
        } else {
            self.alias_of
                .get(&value.to_ascii_lowercase())
                .cloned()
                .unwrap_or(value)
        };
        self.cache.insert(raw.to_owned(), out.clone());
        out
    }
}

/// `find <dir> -maxdepth 1 -type f -name <pattern>`: regular files only
/// (a symlink is not one), in directory order.
fn regular_files(dir: &Path, wanted: impl Fn(&[u8]) -> bool) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| wanted(e.file_name().as_bytes()))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| concat(dir, e.file_name()))
        .collect()
}

/// The index of the tree (bash's `ROW_P`, `ROW_W`, `ROW_F`). A task file
/// that cannot be read is skipped with one line on `err` (bash's awk dies
/// on it and drops every later file, a departure); one that vanished
/// between the listing and the read (a task moving queues) is skipped
/// quietly.
pub fn collect(ctx: &Ctx, err: &mut dyn Write) -> Rows {
    let t = &ctx.tree;
    let mut canon = Canon::new(t);
    let mut rows = Rows::default();
    let mut add = |rows: &mut Rows, path: PathBuf, place: Where| {
        let content = match fs::read(&path) {
            Ok(c) => c,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    let _ = writeln!(
                        err,
                        "ai-history: cannot read {}: {}",
                        path.display(),
                        io_text(&e)
                    );
                }
                return;
            }
        };
        let Some(raw) = index_token(&content).filter(|r| !r.is_empty()) else {
            return;
        };
        rows.projects.push(canon.canon(&raw));
        rows.wheres.push(place);
        rows.paths.push(path);
    };
    let dated = |n: &[u8]| n.len() >= 5 && n.starts_with(b"20") && n.ends_with(b".md");
    let dirs = [
        (t.done(), Where::Done),
        (t.inbox(), Where::Inbox),
        (t.run(), Where::Run),
        (t.review(), Where::Review),
        (t.backlog_review(), Where::Backlog),
    ];
    for (dir, place) in dirs {
        for path in regular_files(&dir, dated) {
            let finished = path.as_os_str().as_bytes().ends_with(b".task.md");
            if place == Where::Done && !finished {
                continue;
            }
            add(&mut rows, path, place);
        }
    }
    for path in regular_files(&t.suggestions(), |n| n.ends_with(b".md")) {
        add(&mut rows, path, Where::Suggestion);
    }
    rows
}

/// One brief of a project, from its tasks' `## Brief` paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Brief {
    /// Tasks across every queue.
    pub total: usize,
    /// Of them, in `done/`.
    pub done: usize,
    /// The smallest task basename (byte order).
    pub first: Vec<u8>,
    /// The brief's path (`~/` expanded), the last task's in scan order.
    pub path: Vec<u8>,
}

/// One project's facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// The canonical name.
    pub name: String,
    /// `done/*.task.md`, in index order.
    pub done: Vec<PathBuf>,
    /// `inbox/` then `run/`.
    pub queued: Vec<PathBuf>,
    pub review: Vec<PathBuf>,
    pub backlog: Vec<PathBuf>,
    pub suggestions: Vec<PathBuf>,
    /// `project_working_dir`.
    pub wd: Option<PathBuf>,
    /// `shared`, `worktree`, or `?` (an unrecognised `## Isolation`).
    pub iso: String,
    /// The project's `## Base Branch`, backticks removed.
    pub base: String,
    /// Keyed by the brief's file stem.
    pub briefs: BTreeMap<Vec<u8>, Brief>,
}

/// The project `arg` names (`canonical_project`) and its facts; `Err` when
/// it has no project file (the caller prints bash's message, which names
/// the argument as given).
#[allow(clippy::result_unit_err)] // the plan's interface; one failure, no data
pub fn project(ctx: &Ctx, rows: &Rows, arg: &str) -> Result<Project, ()> {
    let t = &ctx.tree;
    let name = canonical_project(t, arg).ok_or(())?;
    let pf = concat(&t.projects(), format!("{name}.md"));
    if !pf.is_file() {
        return Err(());
    }
    let mut p = Project {
        wd: project_working_dir_with_home(t, &name, &ctx.home),
        iso: project_isolation(t, &name)
            .map(|i| i.as_str().to_owned())
            .unwrap_or_else(|_| "?".to_owned()),
        base: field_file(&pf, "Base Branch").replace('`', ""),
        name,
        done: Vec::new(),
        queued: Vec::new(),
        review: Vec::new(),
        backlog: Vec::new(),
        suggestions: Vec::new(),
        briefs: BTreeMap::new(),
    };
    for ((proj, place), path) in rows.projects.iter().zip(&rows.wheres).zip(&rows.paths) {
        if *proj != p.name {
            continue;
        }
        let list = match place {
            Where::Done => &mut p.done,
            Where::Inbox | Where::Run => &mut p.queued,
            Where::Review => &mut p.review,
            Where::Backlog => &mut p.backlog,
            Where::Suggestion => &mut p.suggestions,
        };
        list.push(path.clone());
    }
    let home = ctx.home.as_os_str().as_bytes();
    let scanned = p.done.iter().map(|f| (f, true)).chain(
        [&p.queued, &p.review, &p.backlog]
            .into_iter()
            .flatten()
            .map(|f| (f, false)),
    );
    let mut briefs = BTreeMap::new();
    for (f, finished) in scanned {
        let Some(path) = fs::read(f).ok().and_then(|c| brief_path(&c, home)) else {
            continue;
        };
        let stem = path.rsplit(|&b| b == b'/').next().unwrap_or(&path);
        let stem = stem.strip_suffix(b".md").unwrap_or(stem).to_vec();
        let b: &mut Brief = briefs.entry(stem).or_default();
        b.path = path;
        b.total += 1;
        if finished {
            b.done += 1;
        }
        let base = basename(f);
        if b.first.is_empty() || base < b.first.as_slice() {
            b.first = base.to_vec();
        }
    }
    p.briefs = briefs;
    Ok(p)
}

/// The brief path of one task, as `ai-history` reads it: the awk scan
/// (inline `## Brief: x` or the next non-blank line, case-insensitive),
/// tabs trimmed by `read`, backticks dropped, the first whitespace-free
/// token, which must end in `.md`; a leading `~/` becomes `<home>/`.
fn brief_path(content: &[u8], home: &[u8]) -> Option<Vec<u8>> {
    let v = brief_line(content)?;
    let start = v.iter().position(|&b| b != b'\t').unwrap_or(v.len());
    let end = v.iter().rposition(|&b| b != b'\t').map_or(start, |i| i + 1);
    let v: Vec<u8> = v[start..end.max(start)]
        .iter()
        .copied()
        .filter(|&b| b != b'`')
        .collect();
    let cut = v.iter().position(|&b| is_space(b)).unwrap_or(v.len());
    let br = &v[..cut];
    if !br.ends_with(b".md") {
        return None;
    }
    Some(match br.strip_prefix(b"~/") {
        Some(rest) => [home, b"/", rest].concat(),
        None => br.to_vec(),
    })
}

/// `^##[[:space:]]+brief` (ASCII case-insensitive): the rest of the line.
fn after_brief(line: &[u8]) -> Option<&[u8]> {
    let rest = line.strip_prefix(b"##")?;
    let n = rest.iter().take_while(|&&b| is_space(b)).count();
    if n == 0 {
        return None;
    }
    let rest = &rest[n..];
    let head = rest.get(..5)?;
    head.eq_ignore_ascii_case(b"brief").then(|| &rest[5..])
}

/// The awk scan of `## Brief`: the raw value printed after the tab.
fn brief_line(content: &[u8]) -> Option<&[u8]> {
    let sep = |b: u8| b == b':' || is_space(b);
    let mut want = false;
    for line in records(content) {
        if let Some(tail) = after_brief(line) {
            if tail.iter().all(|&b| sep(b)) {
                want = true;
                continue;
            }
            if sep(tail[0]) {
                let n = tail.iter().take_while(|&&b| sep(b)).count();
                return Some(&tail[n..]);
            }
        }
        if want && line.first() == Some(&b'#') {
            return None;
        }
        if want && facts::has_field(line) {
            return Some(line);
        }
    }
    None
}

/// `${f##*/}` of a task path.
pub(crate) fn basename(p: &Path) -> &[u8] {
    p.file_name().map_or(b"", |n| n.as_bytes())
}

/// One invocation, after 1c's flag parsing.
pub struct HistoryArgs<'a> {
    /// The project; `None` (or empty) lists every project.
    pub project: Option<&'a str>,
    /// `-n`'s raw text (1c passes `"15"` when absent); validated here.
    pub recent_raw: &'a str,
    /// `--facts`: no paragraph, no call, nothing written.
    pub facts_only: bool,
    /// `--refresh`: rewrite the paragraph even when nothing changed.
    pub refresh: bool,
}

/// What `ai-history` talks to besides the tree.
pub struct HistoryDeps<'a> {
    /// The clock of the cache's `written:` line, and the one the auth
    /// cooldown is judged against (`find -mmin`).
    pub now: &'a dyn Fn() -> DateTime<FixedOffset>,
    /// The local time of an epoch: a usage limit's reset time.
    pub local_time: &'a dyn Fn(i64) -> DateTime<FixedOffset>,
    /// `[ -t 2 ]`: print the "writing the summary" line.
    pub stderr_tty: bool,
    pub palette: &'a Palette,
}

/// `ai-history`: 0, or 2 for a bad `-n`, or 1 for a project with no file;
/// the paragraph view also stops where bash's errexit does (`stand::show`).
pub fn run(
    ctx: &Ctx,
    args: &HistoryArgs,
    deps: &HistoryDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let raw = args.recent_raw;
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) || raw == "0" {
        let _ = writeln!(err, "ai-history: -n needs a positive number");
        return 2;
    }
    let recent = raw.parse::<usize>().unwrap_or(usize::MAX);
    let rows = collect(ctx, err);
    let arg = args.project.unwrap_or("");
    if arg.is_empty() {
        return facts::list(ctx, &rows, deps.palette, out);
    }
    let Ok(p) = project(ctx, &rows, arg) else {
        let _ = writeln!(
            err,
            "ai-history: no project file for '{arg}' in {}",
            ctx.tree.projects().display()
        );
        return 1;
    };
    facts::print_header(ctx, &p, deps.palette, out);
    if !args.facts_only {
        // `FACTS_PLAIN=$(…; print_facts)`: no colour, trailing newlines cut.
        let mut plain = Vec::new();
        facts::print_facts(ctx, &p, recent, raw, &Palette::plain(), &mut plain);
        while plain.last() == Some(&b'\n') {
            plain.pop();
        }
        if let Err(rc) = stand::show(ctx, &p, &plain, args.refresh, deps, out, err) {
            return rc;
        }
    }
    facts::print_facts(ctx, &p, recent, raw, deps.palette, out);
    0
}
