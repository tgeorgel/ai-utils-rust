//! Task-file readers, each mirroring one function of the bash tool's
//! `lib.sh` (line numbers below), quirks included.
//!
//! The pure readers take file content. The `*_file` wrappers read bytes
//! lossily and return the reader's absent value when the file cannot be read.
//!
//! Conventions borrowed from the tools bash uses (C locale):
//! - a *record* is an awk line: content split on `\n`, a final `\n` does not
//!   start an empty record, `\r` stays in the record;
//! - awk `$1` splits on spaces and tabs only;
//! - `[:space:]` (tr, sed, grep, awk classes) is space, `\t`, `\n`, `\v`,
//!   `\f`, `\r`;
//! - case folding is ASCII only.

use std::io;
use std::path::Path;

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// awk records of `c`.
fn records(c: &str) -> impl Iterator<Item = &str> {
    let body = c.strip_suffix('\n').unwrap_or(c);
    (!c.is_empty())
        .then(|| body.split('\n'))
        .into_iter()
        .flatten()
}

/// awk `$1` with the default field separator.
fn first_field(line: &str) -> &str {
    let s = line.trim_start_matches([' ', '\t']);
    s.split([' ', '\t']).next().unwrap_or("")
}

/// `tr -d '[:space:]'`.
fn strip_space(s: &str) -> String {
    s.chars().filter(|&c| !is_space(c)).collect()
}

/// `/^[^#]/`: non-empty and not starting with `#`.
fn is_body(line: &str) -> bool {
    !line.is_empty() && !line.starts_with('#')
}

fn read_lossy(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The `## Runner` value before the default is applied (l.70):
/// `/^## Runner/{found=1; next} found && /^[^#]/{print $1; exit} found && /^##/{exit}`,
/// then whitespace removed and lowercased. The heading is a prefix match
/// (`## Runners` counts), and a whitespace-only line yields `""`.
pub fn runner_raw(c: &str) -> String {
    let mut found = false;
    for line in records(c) {
        if line.starts_with("## Runner") {
            found = true;
        } else if found && is_body(line) {
            return strip_space(first_field(line)).to_ascii_lowercase();
        } else if found && line.starts_with("##") {
            break;
        }
    }
    String::new()
}

/// `runner_from_task` (l.70): an empty or `any` value means `default_runner`;
/// `None` when that is unset or empty too (bash returns 1).
pub fn runner_from_task(c: &str, default_runner: Option<&str>) -> Option<String> {
    let raw = runner_raw(c);
    let raw = if raw.is_empty() || raw == "any" {
        default_runner.unwrap_or("").to_owned()
    } else {
        raw
    };
    (!raw.is_empty()).then_some(raw)
}

/// `None` when the file cannot be read: a typo'd path must not resolve to the
/// default runner.
pub fn runner_from_task_file(path: &Path, default_runner: Option<&str>) -> Option<String> {
    runner_from_task(&read_lossy(path)?, default_runner)
}

/// `model_from_task` (l.389): the first non-heading line after `## Model`,
/// every whitespace character removed. Quirk: it does not stop at the next
/// heading.
pub fn model_from_task(c: &str) -> String {
    let mut found = false;
    for line in records(c) {
        if line.starts_with("## Model") {
            found = true;
        } else if found && is_body(line) {
            return strip_space(line);
        }
    }
    String::new()
}

pub fn model_from_task_file(path: &Path) -> String {
    read_lossy(path)
        .map(|c| model_from_task(&c))
        .unwrap_or_default()
}

/// `project_from_task` (l.394): `$1` of the first non-heading line after
/// `## Project`. Quirk: a trailing `\r` is kept.
pub fn project_from_task(c: &str) -> String {
    let mut found = false;
    for line in records(c) {
        if line.starts_with("## Project") {
            found = true;
        } else if found && is_body(line) {
            return first_field(line).to_owned();
        } else if found && line.starts_with("##") {
            break;
        }
    }
    String::new()
}

pub fn project_from_task_file(path: &Path) -> String {
    read_lossy(path)
        .map(|c| project_from_task(&c))
        .unwrap_or_default()
}

/// `depends_on_from_task` (l.464): `$1` of the first body line after
/// `## Depends-on` that still has characters once everything outside
/// `[A-Za-z0-9._-]` is removed.
pub fn depends_on_from_task(c: &str) -> Option<String> {
    let mut found = false;
    for line in records(c) {
        if line.starts_with("## Depends-on") {
            found = true;
        } else if found && line.starts_with("##") {
            break;
        } else if found && is_body(line) {
            let dep: String = first_field(line)
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                .collect();
            if !dep.is_empty() {
                return Some(dep);
            }
        }
    }
    None
}

pub fn depends_on_from_task_file(path: &Path) -> Option<String> {
    depends_on_from_task(&read_lossy(path)?)
}

/// `awaiting_eval_from_task` (lib.sh): `awk '/^## Awaiting-Eval/{found=1; next}
/// found && /^[^#]/{print $1; exit} found && /^##/{exit}'`. The first token of
/// the first body line; a whitespace-only line yields `""`; `""` when the
/// section is absent or empty.
pub fn awaiting_eval_from_task(c: &str) -> String {
    let mut found = false;
    for line in records(c) {
        if line.starts_with("## Awaiting-Eval") {
            found = true;
        } else if found && is_body(line) {
            return first_field(line).to_owned();
        } else if found && line.starts_with("##") {
            break;
        }
    }
    String::new()
}

pub fn awaiting_eval_from_task_file(path: &Path) -> String {
    read_lossy(path)
        .map(|c| awaiting_eval_from_task(&c))
        .unwrap_or_default()
}

/// `retries_from_task` (l.733): the first all-digit line after `## Retries`,
/// before the next heading. Quirk: `2\r` is not all digits, so a CRLF file
/// has no count. A count too large for `u32` reads as `None`.
pub fn retries_from_task(c: &str) -> Option<u32> {
    retries_text_from_task(c)?.parse().ok()
}

/// The digits [`retries_from_task`] reads, as written (`007` stays `007`):
/// bash compares and increments the text, not a number.
pub fn retries_text_from_task(c: &str) -> Option<&str> {
    let mut found = false;
    for line in records(c) {
        if line.starts_with("## Retries") {
            found = true;
        } else if found && !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) {
            return Some(line);
        } else if found && line.starts_with("##") {
            break;
        }
    }
    None
}

pub fn retries_from_task_file(path: &Path) -> Option<u32> {
    retries_from_task(&read_lossy(path)?)
}

/// `^##[[:space:]]+<name>[:[:space:]]` (grep -i): the rest of the line after
/// `<name>` when it matches.
fn inline_heading<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let rest = line.strip_prefix("##")?;
    let after_ws = rest.trim_start_matches(is_space);
    if after_ws.len() == rest.len() {
        return None;
    }
    let head = after_ws.get(..name.len())?;
    if !head.eq_ignore_ascii_case(name) {
        return None;
    }
    let tail = &after_ws[name.len()..];
    tail.starts_with(|c: char| c == ':' || is_space(c))
        .then_some(tail)
}

/// `tr -d '\r' | sed -E 's/^[[:space:]]+//; s/[[:space:]]+$//'`.
fn clean_value(s: &str) -> String {
    s.replace('\r', "").trim_matches(is_space).to_owned()
}

/// `field_from_task` (l.98): the value of `## <name>`, inline
/// (`## Kind: x`, `## Kind x`) or on the next line. Name matched
/// case-insensitively; `""` when absent.
pub fn field(c: &str, name: &str) -> String {
    let inline = records(c)
        .find_map(|l| inline_heading(l, name))
        .map(|tail| clean_value(tail.trim_start_matches(|ch: char| ch == ':' || is_space(ch))))
        .unwrap_or_default();
    if !inline.is_empty() {
        return inline;
    }
    // Next-line form: the first line equal to "## <name>" once lowercased and
    // stripped of trailing whitespace; the line after it unless it starts
    // with `#`.
    let want = format!("## {name}").to_ascii_lowercase();
    let mut lines = records(c);
    while let Some(line) = lines.next() {
        if line.to_ascii_lowercase().trim_end_matches(is_space) == want {
            return match lines.next() {
                Some(next) if !next.starts_with('#') => clean_value(next),
                _ => String::new(),
            };
        }
    }
    String::new()
}

pub fn field_file(path: &Path, name: &str) -> String {
    read_lossy(path)
        .map(|c| field(&c, name))
        .unwrap_or_default()
}

/// `section_from_task` (l.141): every line under each `## <name>` heading
/// (case-insensitive, optional trailing `:`) up to the next `##` line, each
/// ending in `\n`, with every `\r` removed. Repeated sections concatenate.
pub fn section(c: &str, name: &str) -> String {
    let want = format!("## {name}").to_ascii_lowercase();
    let mut out = String::new();
    let mut insec = false;
    for line in records(c) {
        if line.starts_with("##") {
            let l = line.to_ascii_lowercase();
            let l = l.trim_end_matches(is_space);
            insec = l.strip_suffix(':').unwrap_or(l) == want;
        } else if insec {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.retain(|c| c != '\r');
    out
}

pub fn section_file(path: &Path, name: &str) -> String {
    read_lossy(path)
        .map(|c| section(&c, name))
        .unwrap_or_default()
}

/// `task_slug_from_name` (l.486): `basename <name> .md`, then a leading
/// `YYYY-MM-DD_` removed.
pub fn task_slug_from_name(name: &str) -> String {
    let base = basename(name);
    let base = match base.strip_suffix(".md") {
        Some(stem) if !stem.is_empty() => stem,
        _ => base,
    };
    let b = base.as_bytes();
    let dated = b.len() >= 11
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
        && b[10] == b'_';
    if dated {
        base[11..].to_owned()
    } else {
        base.to_owned()
    }
}

/// POSIX `basename` without a suffix.
fn basename(name: &str) -> &str {
    let trimmed = name.trim_end_matches('/');
    if trimmed.is_empty() {
        return if name.is_empty() { "" } else { "/" };
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

/// `set_retries` (l.742). With a `## Retries` heading, every such heading
/// keeps its line and the line after it becomes `n` (written to
/// `<file>.tmp`, then renamed over the file); without one,
/// `\n## Retries\n<n>\n` is appended. Bytes are preserved.
pub fn set_retries(path: &Path, n: u32) -> io::Result<()> {
    let bytes = std::fs::read(path)?;
    let lines: Vec<&[u8]> = if bytes.is_empty() {
        Vec::new()
    } else {
        bytes
            .strip_suffix(b"\n")
            .unwrap_or(&bytes)
            .split(|&b| b == b'\n')
            .collect()
    };
    let is_heading = |l: &[u8]| l.starts_with(b"## Retries");
    if !lines.iter().any(|l| is_heading(l)) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(path)?;
        return write!(f, "\n## Retries\n{n}\n");
    }
    let mut out = Vec::with_capacity(bytes.len() + 4);
    let mut it = lines.into_iter();
    while let Some(line) = it.next() {
        out.extend_from_slice(line);
        out.push(b'\n');
        if is_heading(line) {
            // awk `getline` consumes the next line (if any); `n` replaces it.
            it.next();
            out.extend_from_slice(n.to_string().as_bytes());
            out.push(b'\n');
        }
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path)
}
