//! Project-file readers, mirroring `lib.sh`: `project_relationship_targets`
//! (l.183), `canonical_project` (l.425), `project_working_dir` (l.753),
//! `project_isolation` (l.870), `project_instructions` (l.818).

use crate::providers::LEGACY_INSTRUCTIONS_HEADING;
use crate::taskfile::{field, section};
use crate::tree::Tree;
use std::io::Write;
use std::path::{Path, PathBuf};

fn read_lossy(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// `<projects>/<name>.md`, concatenated like bash.
fn project_file(tree: &Tree, name: &str) -> PathBuf {
    let mut p = tree.projects().into_os_string();
    p.push(format!("/{name}.md"));
    PathBuf::from(p)
}

/// `basename "$x" | tr -cd '[:alnum:]._-'`.
pub(crate) fn sanitise(raw: &str) -> String {
    let trimmed = raw.trim_end_matches('/');
    let base = if trimmed.is_empty() {
        if raw.is_empty() { "" } else { "/" }
    } else {
        trimmed.rsplit('/').next().unwrap_or(trimmed)
    };
    base.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect()
}

/// `"$PROJECTS_DIR"/*.md`: regular files (symlinks followed), no dotfiles,
/// sorted bytewise (bash glob order in the C locale).
pub(crate) fn project_files(tree: &Tree) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(tree.projects()) else {
        return Vec::new();
    };
    let mut v: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".md")?.to_owned();
            (!name.starts_with('.') && e.path().is_file()).then(|| (stem, e.path()))
        })
        .collect();
    v.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    v
}

/// The project name for the per-project lock: one per repository, whatever
/// alias a task used. Sanitised first (`basename` + `[A-Za-z0-9._-]`); a
/// value that sanitises away is `_unnamed`; an existing `projects/<v>.md`
/// wins without a scan; else the first project (glob order) whose
/// `## Aliases` lists it case-insensitively; else the value unchanged.
/// `None` only for empty input (bash returns 1).
pub fn canonical_project(tree: &Tree, raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let value = sanitise(raw);
    if value.is_empty() {
        return Some("_unnamed".to_owned());
    }
    if project_file(tree, &value).is_file() {
        return Some(value);
    }
    let lower = value.to_ascii_lowercase();
    for (stem, path) in project_files(tree) {
        let Some(c) = read_lossy(&path) else { continue };
        let listed = section(&c, "Aliases")
            .lines()
            .any(|line| alias_of(line) == lower);
        if listed {
            return Some(stem);
        }
    }
    Some(value)
}

/// `sed -E 's/^[[:space:]]*-[[:space:]]*//; s/`//g; s/^[[:space:]]+//; s/[[:space:]]+$//'`,
/// lowercased.
pub(crate) fn alias_of(line: &str) -> String {
    let s = line.trim_start_matches(is_space);
    let s = match s.strip_prefix('-') {
        Some(rest) => rest.trim_start_matches(is_space),
        None => line,
    };
    s.replace('`', "")
        .trim_matches(is_space)
        .to_ascii_lowercase()
}

/// `project_working_dir`: the first body line under `## Working Directory`
/// (stopping at the next heading), backticks and every whitespace removed,
/// a leading `~` expanded. `None` when the project file or the value is
/// missing.
pub fn project_working_dir(tree: &Tree, proj: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    project_working_dir_with_home(tree, proj, &home)
}

/// [`project_working_dir`] with an explicit home directory.
pub fn project_working_dir_with_home(tree: &Tree, proj: &str, home: &Path) -> Option<PathBuf> {
    let path = project_file(tree, proj);
    if !path.is_file() {
        return None;
    }
    let c = read_lossy(&path)?;
    let mut found = false;
    let mut raw = "";
    for line in records(&c) {
        if line.starts_with("## Working Directory") {
            found = true;
        } else if found && !line.is_empty() && !line.starts_with('#') {
            raw = line;
            break;
        } else if found && line.starts_with("##") {
            break;
        }
    }
    let raw: String = raw.chars().filter(|&c| c != '`' && !is_space(c)).collect();
    let home = home.to_string_lossy();
    let raw = if raw == "~" {
        home.into_owned()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        raw
    };
    (!raw.is_empty()).then(|| PathBuf::from(raw))
}

fn records(c: &str) -> impl Iterator<Item = &str> {
    let body = c.strip_suffix('\n').unwrap_or(c);
    (!c.is_empty())
        .then(|| body.split('\n'))
        .into_iter()
        .flatten()
}

/// `project_relationship_targets`: `(verb, alias)` for every
/// `- <verb> -> <alias>: <prose>` bullet of `## Relationships` (the arrow
/// may be `→`). Verbs are passed through; validating the alias is the
/// caller's job. Empty when the project file is missing.
pub fn project_relationship_targets(tree: &Tree, project: &str) -> Vec<(String, String)> {
    if project.is_empty() {
        return Vec::new();
    }
    let project = sanitise(project);
    if project.is_empty() {
        return Vec::new();
    }
    let Some(c) = read_lossy(&project_file(tree, &project)) else {
        return Vec::new();
    };
    section(&c, "Relationships")
        .replace('\u{2192}', "->")
        .lines()
        .filter_map(relationship)
        .collect()
}

/// Matches `^\s*-\s+[A-Za-z0-9_-]+\s*->\s*[A-Za-z0-9._-]+\s*:`.
fn relationship(line: &str) -> Option<(String, String)> {
    let rest = line.trim_start_matches(is_space).strip_prefix('-')?;
    let after = rest.trim_start_matches(is_space);
    if after.len() == rest.len() {
        return None;
    }
    // The verb cannot contain '>', so the regex's arrow is the first "->".
    let (verb, tail) = after.split_once("->")?;
    let verb = verb.trim_end_matches(is_space);
    let verb_ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    if verb.is_empty() || !verb.chars().all(verb_ok) {
        return None;
    }
    let tail = tail.trim_start_matches(is_space);
    let end = tail
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
        .unwrap_or(tail.len());
    let (alias, tail) = tail.split_at(end);
    if alias.is_empty() || !tail.trim_start_matches(is_space).starts_with(':') {
        return None;
    }
    Some((verb.to_owned(), alias.to_owned()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isolation {
    Shared,
    Worktree,
}

impl Isolation {
    pub fn as_str(self) -> &'static str {
        match self {
            Isolation::Shared => "shared",
            Isolation::Worktree => "worktree",
        }
    }
}

/// An `## Isolation` value that is neither `shared` nor `worktree`: a hard
/// refusal, never a default. The message is bash's stderr line.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("project '{project}': unrecognised ## Isolation '{value}' (expected worktree or shared)")]
pub struct UnknownIsolation {
    pub project: String,
    pub value: String,
}

/// `project_isolation`: absent, empty, a missing project file or no project
/// at all is `Shared`.
pub fn project_isolation(tree: &Tree, proj: &str) -> Result<Isolation, UnknownIsolation> {
    if proj.is_empty() {
        return Ok(Isolation::Shared);
    }
    let Some(c) = read_lossy(&project_file(tree, proj)) else {
        return Ok(Isolation::Shared);
    };
    let value = field(&c, "Isolation").replace('`', "").to_ascii_lowercase();
    match value.as_str() {
        "" | "shared" => Ok(Isolation::Shared),
        "worktree" => Ok(Isolation::Worktree),
        _ => Err(UnknownIsolation {
            project: proj.to_owned(),
            value,
        }),
    }
}

/// `project_instructions`: the prompt block for the instruction file a
/// project names under `## Instructions`, else under the legacy heading
/// ([`LEGACY_INSTRUCTIONS_HEADING`]). Returns bash's
/// stdout; `""` when `proj` is empty, its file unreadable, or no value.
///
/// - The `## Instructions` section wins whenever it holds anything but
///   newlines, even only blanks: then nothing is printed, the legacy heading is
///   not consulted (a bash quirk kept on purpose).
/// - The value is the first line with a field (a character other than space
///   and tab), trimmed of `[:space:]`, one wrapping pair of backticks
///   removed.
/// - `~/x` is `<home>/x`, `/x` is absolute, anything else (bare `~`
///   included) is relative to the project file's directory.
/// - The file's contents lose every trailing newline and gain one. An
///   unreadable file is reported on `err` and replaced by a notice.
pub fn project_instructions(tree: &Tree, proj: &str, home: &Path, err: &mut dyn Write) -> String {
    if proj.is_empty() {
        return String::new();
    }
    let file = project_file(tree, proj);
    let Some(c) = read_lossy(&file) else {
        return String::new();
    };
    let mut raw = section(&c, "Instructions");
    if raw.trim_end_matches('\n').is_empty() {
        raw = section(&c, LEGACY_INSTRUCTIONS_HEADING);
    }
    let Some(line) = raw
        .split('\n')
        .find(|l| l.contains(|ch| ch != ' ' && ch != '\t'))
    else {
        return String::new();
    };
    let line = line.trim_matches(is_space);
    let value = match line.strip_prefix('`').and_then(|l| l.strip_suffix('`')) {
        Some(inner) => inner,
        None => line,
    };
    if value.is_empty() {
        return String::new();
    }
    let path = if let Some(rest) = value.strip_prefix("~/") {
        format!("{}/{rest}", home.to_string_lossy())
    } else if value.starts_with('/') {
        value.to_owned()
    } else {
        format!("{}/{value}", dirname(&file.to_string_lossy()))
    };
    let mut out = format!("\n--- BEGIN PROJECT INSTRUCTIONS ---\nSource: {path}\n\n");
    let contents = Path::new(&path)
        .is_file()
        .then(|| std::fs::read(&path).ok())
        .flatten();
    match contents {
        Some(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            out.push_str(text.trim_end_matches('\n'));
            out.push('\n');
        }
        None => {
            let _ = writeln!(err, "Project instructions unavailable: {path}");
            out.push_str("The referenced instruction file could not be read. Report this missing context explicitly; do not claim to have followed it.\n");
        }
    }
    out.push_str("\n--- END PROJECT INSTRUCTIONS ---\n");
    out
}

/// POSIX `dirname`.
fn dirname(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.is_empty() { ".".into() } else { "/".into() };
    }
    match t.rfind('/') {
        None => ".".into(),
        Some(i) => {
            let d = t[..i].trim_end_matches('/');
            if d.is_empty() { "/".into() } else { d.into() }
        }
    }
}
