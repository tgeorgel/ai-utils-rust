//! The edit engine: a port of the Python heredoc `edit_engine` in
//! `ai-propose` (`parse`, `check`, `build`, `apply`). Its rules are
//! Python's, not Rust's:
//!
//! - files are read as UTF-8 text with universal newlines (`\r\n` and a lone
//!   `\r` become `\n`), and written back with `\n`;
//! - `strip()`, `splitlines()` and `count()` are `str`'s;
//! - the `re.M | re.S` patterns (with lookaheads) are ported by hand;
//! - positions are byte offsets: every delimiter is ASCII, so on valid UTF-8
//!   they order exactly as Python's code point offsets do.
//!
//! Where Python would raise (a file that is not UTF-8, missing, unwritable,
//! or a malformed proposal JSON) it prints a traceback and exits 1; this port
//! returns 1 after one `ai-propose: …` line on `err` (Ruling 1, phase 1b-6).

use super::{difflib, pyjson};
use regex::Regex;
use std::fmt;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// One `===EDIT <file>===` block of the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub file: String,
    pub old: String,
    pub new: String,
}

/// Where Python raises: the one line printed instead of its traceback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError(String);

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ai-propose: {}", self.0)
    }
}

impl std::error::Error for EngineError {}

const NOT_ALLOWED: &str = "file is not this task or a pending task of the same brief";
const HISTORY: [&str; 4] = ["Evaluator Feedback", "Retry Strategy", "Issues", "Retries"];

/// `str.isspace()` (measured on python3 3.9 and 3.13: the same set). Unlike
/// `char::is_whitespace` it includes U+001C..U+001F.
pub(crate) fn py_isspace(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | '\u{1c}'..='\u{20}'
            | '\u{85}'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

/// `str.strip()`.
pub(crate) fn py_strip(s: &str) -> &str {
    s.trim_matches(py_isspace)
}

/// `str.splitlines()`: splits on `\n`, `\r`, `\r\n`, `\v`, `\f`, `\x1c`,
/// `\x1d`, `\x1e`, `\x85`, U+2028 and U+2029; no trailing empty line.
pub(crate) fn py_splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let sep = matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !sep {
            continue;
        }
        out.push(&s[start..i]);
        let mut end = i + c.len_utf8();
        if c == '\r' && it.peek().is_some_and(|&(_, n)| n == '\n') {
            it.next();
            end += 1;
        }
        start = end;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// `os.path.basename` of a string: the text after the last `/`.
fn basename(s: &str) -> &str {
    s.rsplit('/').next().unwrap_or(s)
}

/// `open(path, encoding='utf-8').read()`: strict UTF-8, universal newlines.
fn read_text(path: &Path) -> Result<String, EngineError> {
    let bytes =
        fs::read(path).map_err(|e| EngineError(format!("cannot read {}: {e}", path.display())))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| EngineError(format!("cannot read {}: invalid UTF-8", path.display())))?;
    Ok(if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    })
}

fn write_failed(path: &Path, e: impl fmt::Display) -> EngineError {
    EngineError(format!("cannot write {}: {e}", path.display()))
}

fn is_line_start(b: &[u8], q: usize) -> bool {
    q == 0 || b[q - 1] == b'\n'
}

/// The line starts at or after `from` (re.M `^`: the text start, or just
/// after a `\n`, including the very end after a final `\n`).
fn line_starts(b: &[u8], from: usize) -> impl Iterator<Item = usize> + '_ {
    (from..=b.len()).filter(move |&q| is_line_start(b, q))
}

/// First line start at or after `from` whose line begins with `prefix`.
fn line_with(b: &[u8], from: usize, prefix: &str) -> Option<usize> {
    line_starts(b, from).find(|&q| b[q..].starts_with(prefix.as_bytes()))
}

/// First occurrence of `pat` at or after byte `from`.
fn find_from(b: &[u8], from: usize, pat: &str) -> Option<usize> {
    let pat = pat.as_bytes();
    if from > b.len() {
        return None;
    }
    b[from..]
        .windows(pat.len())
        .position(|w| w == pat)
        .map(|i| from + i)
}

/// Python's `\w` on `str`: `isalnum()` or `_`, which is general category
/// L* or N* (measured: equal over every code point on python3 3.13).
fn is_word(c: char) -> bool {
    static WORD: OnceLock<Regex> = OnceLock::new();
    let re = WORD.get_or_init(|| Regex::new(r"^[\p{L}\p{N}_]$").expect("word class"));
    re.is_match(c.encode_utf8(&mut [0; 4]))
}

/// `HISTORY.search(text)`: the first line
/// `^## (Evaluator Feedback|Retry Strategy|Issues|Retries)\b`, else the end.
fn history_start(text: &str) -> usize {
    let b = text.as_bytes();
    line_starts(b, 0)
        .find(|&q| {
            let Some(rest) = text[q..].strip_prefix("## ") else {
                return false;
            };
            HISTORY.iter().any(|h| {
                rest.strip_prefix(h)
                    .is_some_and(|after| !after.chars().next().is_some_and(is_word))
            })
        })
        .unwrap_or(text.len())
}

/// One `^===EDIT (.+?)===\n---OLD---\n(.*?)\n---NEW---\n(.*?)\n?^===END EDIT===`
/// match starting at `s`, and its end. Each lazy group takes the first
/// delimiter that lets the rest match; since a later delimiter only leaves
/// less text to search, the first one found is that one.
fn edit_at(raw: &str, s: usize) -> Option<(Edit, usize)> {
    let b = raw.as_bytes();
    let name = s + "===EDIT ".len();
    let e1 = find_from(b, name + 1, "===\n---OLD---\n")?;
    let old = e1 + "===\n---OLD---\n".len();
    let e2 = find_from(b, old, "\n---NEW---\n")?;
    let new = e2 + "\n---NEW---\n".len();
    let end_line = line_with(b, new, "===END EDIT===")?;
    // `\n?` is greedy: one `\n` before the end line is not part of NEW
    let e3 = if end_line > new {
        end_line - 1
    } else {
        end_line
    };
    let edit = Edit {
        file: basename(py_strip(&raw[name..e1])).to_owned(),
        old: raw[old..e2].to_owned(),
        new: raw[new..e3].to_owned(),
    };
    Some((edit, end_line + "===END EDIT===".len()))
}

/// Python's `parse(raw)`: (cause, edits, commands), on text already
/// newline-translated.
pub fn parse(raw: &str) -> (String, Vec<Edit>, String) {
    let b = raw.as_bytes();
    // r'^===CAUSE===\n(.*?)(?=^===)': only the first CAUSE line can match,
    // since a later one would itself end the first
    let cause = line_with(b, 0, "===CAUSE===\n")
        .and_then(|p| {
            let g = p + "===CAUSE===\n".len();
            line_with(b, g, "===").map(|q| py_strip(&raw[g..q]))
        })
        .unwrap_or("");
    // r'^===COMMANDS===\n(.*?)(?=^===END===|\Z)'
    let commands = line_with(b, 0, "===COMMANDS===\n")
        .map(|p| {
            let g = p + "===COMMANDS===\n".len();
            let q = line_with(b, g, "===END===").unwrap_or(raw.len());
            py_strip(&raw[g..q])
        })
        .unwrap_or("");
    // re.finditer: the next search starts where the last match ended; when
    // one start fails, every later one fails too
    let mut edits = Vec::new();
    let mut pos = 0;
    while let Some(s) = line_with(b, pos, "===EDIT ") {
        let Some((edit, end)) = edit_at(raw, s) else {
            break;
        };
        edits.push(edit);
        pos = end;
    }
    (cause.to_owned(), edits, commands.to_owned())
}

/// `files[name]`: the path of a basename, the later duplicate winning as in
/// a Python dict.
fn lookup<'a>(files: &'a [(String, PathBuf)], name: &str) -> Option<&'a PathBuf> {
    files.iter().rev().find(|(k, _)| k == name).map(|(_, p)| p)
}

/// Python's `check(edit, files)`: the reason the edit is refused, or None.
/// `files` maps basename to path; a later duplicate basename wins, as in a
/// Python dict. The target is read afresh on every call.
pub fn check(edit: &Edit, files: &[(String, PathBuf)]) -> Result<Option<String>, EngineError> {
    let Some(path) = lookup(files, &edit.file) else {
        return Ok(Some(NOT_ALLOWED.to_owned()));
    };
    if py_strip(&edit.old).is_empty() {
        return Ok(Some("empty old text".to_owned()));
    }
    if edit.old == edit.new {
        return Ok(Some("old and new are identical".to_owned()));
    }
    let text = read_text(path)?;
    let n = text.matches(edit.old.as_str()).count();
    if n != 1 {
        return Ok(Some(format!(
            "old text occurs {n} times, must occur exactly once"
        )));
    }
    let at = text.find(edit.old.as_str()).unwrap_or(0);
    if at + edit.old.len() > history_start(&text) {
        return Ok(Some(
            "edit reaches into the evaluator history, which is never rewritten".to_owned(),
        ));
    }
    Ok(None)
}

/// `{os.path.basename(l): l for l in paths if l}`: insertion order, a later
/// duplicate replacing the value in place.
fn files_map(paths: &[PathBuf]) -> Result<Vec<(String, String)>, EngineError> {
    let mut map: Vec<(String, String)> = Vec::new();
    for p in paths {
        let s = p
            .to_str()
            .ok_or_else(|| EngineError(format!("{}: path is not UTF-8", p.display())))?;
        if s.is_empty() {
            continue;
        }
        let key = basename(s);
        match map.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = s.to_owned(),
            None => map.push((key.to_owned(), s.to_owned())),
        }
    }
    Ok(map)
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Python's `build`: checks every edit of the answer `raw` against `files`
/// (this task and its pending siblings), writes the markdown proposal to
/// `out_md` and the kept edits to `out_json` (each through `<name>.tmp` and
/// a rename), or removes a stale `out_json` when nothing is kept. Returns
/// Python's exit status.
pub fn build(
    raw: &Path,
    files: &[PathBuf],
    out_md: &Path,
    out_json: &Path,
    header: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    match try_build(raw, files, out_md, out_json, header, out, err) {
        Ok(rc) => rc,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            1
        }
    }
}

fn try_build(
    raw: &Path,
    files: &[PathBuf],
    out_md: &Path,
    out_json: &Path,
    header: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<u8, EngineError> {
    let files = files_map(files)?;
    let lookup: Vec<(String, PathBuf)> = files
        .iter()
        .map(|(k, v)| (k.clone(), PathBuf::from(v)))
        .collect();
    let (cause, edits, commands) = parse(&read_text(raw)?);
    if cause.is_empty() {
        let _ = writeln!(err, "no ===CAUSE=== block in the answer");
        return Ok(1);
    }
    let (mut kept, mut rejected) = (Vec::new(), Vec::new());
    for e in edits {
        match check(&e, &lookup)? {
            Some(why) => rejected.push((e, why)),
            None => kept.push(e),
        }
    }
    let mut md: Vec<String> = vec![header.into(), "".into(), "## Cause".into(), "".into()];
    md.extend([cause, "".into(), "## Proposed edits".into(), "".into()]);
    if kept.is_empty() {
        md.extend(["(none)".into(), "".into()]);
    }
    for (i, e) in kept.iter().enumerate() {
        md.extend([
            format!("### {}. {}", i + 1, e.file),
            "".into(),
            "```diff".into(),
        ]);
        let (a, b) = (py_splitlines(&e.old), py_splitlines(&e.new));
        md.extend(difflib::unified_diff(&a, &b, "before", "after"));
        md.extend(["```".into(), "".into()]);
    }
    if !rejected.is_empty() {
        md.extend([
            "## Rejected edits (not applied by --apply)".into(),
            "".into(),
        ]);
        for (e, why) in &rejected {
            let name = if e.file.is_empty() {
                "(no file)"
            } else {
                &e.file
            };
            md.push(format!("- {name}: {why}"));
        }
        md.push("".into());
    }
    if !commands.is_empty() {
        md.extend([
            "## Commands suggested by the agent".into(),
            "".into(),
            commands,
            "".into(),
        ]);
    }
    let tmp = with_suffix(out_md, ".tmp");
    fs::write(&tmp, md.join("\n")).map_err(|e| write_failed(&tmp, e))?;
    fs::rename(&tmp, out_md).map_err(|e| write_failed(out_md, e))?;
    if !kept.is_empty() {
        let tmp = with_suffix(out_json, ".tmp");
        fs::write(&tmp, pyjson::dump(&files, &kept)).map_err(|e| write_failed(&tmp, e))?;
        fs::rename(&tmp, out_json).map_err(|e| write_failed(out_json, e))?;
    } else if out_json.exists() {
        fs::remove_file(out_json).map_err(|e| write_failed(out_json, e))?;
    }
    let _ = writeln!(
        out,
        "{} edit(s) kept, {} rejected",
        kept.len(),
        rejected.len()
    );
    Ok(0)
}

/// An edit read back from the proposal JSON; `has_file` is false when the
/// object has no `file` key (Python's `e["file"]` then raises).
struct Stored {
    edit: Edit,
    has_file: bool,
}

/// The proposal JSON: `files` (basename to path) and its edits.
type Proposal = (Vec<(String, PathBuf)>, Vec<Stored>);

fn load(in_json: &Path) -> Result<Proposal, EngineError> {
    let bytes = fs::read(in_json)
        .map_err(|e| EngineError(format!("cannot read {}: {e}", in_json.display())))?;
    let bad = |why: &str| EngineError(format!("{}: {why}", in_json.display()));
    let data: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| bad(&format!("invalid JSON: {e}")))?;
    let files = data
        .get("files")
        .and_then(|f| f.as_object())
        .ok_or_else(|| bad("no files object"))?;
    let files = files
        .iter()
        .map(|(k, v)| {
            v.as_str()
                .map(|p| (k.clone(), PathBuf::from(p)))
                .ok_or_else(|| bad("a file path is not a string"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let edits = data
        .get("edits")
        .and_then(|e| e.as_array())
        .ok_or_else(|| bad("no edits list"))?;
    let edits = edits
        .iter()
        .map(|e| {
            let obj = e
                .as_object()
                .ok_or_else(|| bad("an edit is not an object"))?;
            let field = |k: &str| match obj.get(k) {
                None => Ok(String::new()),
                Some(v) => v
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| bad(&format!("an edit's {k} is not a string"))),
            };
            Ok(Stored {
                edit: Edit {
                    file: field("file")?,
                    old: field("old")?,
                    new: field("new")?,
                },
                has_file: obj.contains_key("file"),
            })
        })
        .collect::<Result<Vec<_>, EngineError>>()?;
    Ok((files, edits))
}

/// Python's `apply`: re-checks every edit of `in_json` and applies them all,
/// or none. Each touched file is written through a `mkstemp`-style temp in
/// its own directory (`tmp` + 8 characters), given the file's mode, and
/// renamed over it; `edited <path>` is printed per file in first-touch order.
pub fn apply(in_json: &Path, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    match try_apply(in_json, out, err) {
        Ok(rc) => rc,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            1
        }
    }
}

fn try_apply(in_json: &Path, out: &mut dyn Write, err: &mut dyn Write) -> Result<u8, EngineError> {
    let (files, edits) = load(in_json)?;
    for s in &edits {
        if let Some(why) = check(&s.edit, &files)? {
            if !s.has_file {
                return Err(EngineError(format!(
                    "{}: an edit has no file",
                    in_json.display()
                )));
            }
            let _ = writeln!(err, "refused, nothing applied: {}: {why}", s.edit.file);
            return Ok(1);
        }
    }
    let mut texts: Vec<(PathBuf, String)> = Vec::new();
    for s in &edits {
        let e = &s.edit;
        let p = lookup(&files, &e.file).expect("checked above");
        let i = match texts
            .iter()
            .position(|(q, _)| q.as_os_str() == p.as_os_str())
        {
            Some(i) => i,
            None => {
                texts.push((p.clone(), read_text(p)?));
                texts.len() - 1
            }
        };
        let t = &mut texts[i].1;
        if t.matches(e.old.as_str()).count() != 1 {
            let _ = writeln!(err, "refused, nothing applied: {}: edits overlap", e.file);
            return Ok(1);
        }
        *t = t.replacen(e.old.as_str(), &e.new, 1);
    }
    for (p, t) in &texts {
        let dir = p.parent().unwrap_or(Path::new(""));
        let mut tmp = tempfile::Builder::new()
            .prefix("tmp")
            .rand_bytes(8)
            .tempfile_in(dir)
            .map_err(|e| write_failed(p, e))?;
        tmp.write_all(t.as_bytes())
            .map_err(|e| write_failed(tmp.path(), e))?;
        let mode = fs::metadata(p)
            .map_err(|e| write_failed(p, e))?
            .permissions()
            .mode()
            & 0o7777;
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode))
            .map_err(|e| write_failed(tmp.path(), e))?;
        tmp.persist(p).map_err(|e| write_failed(p, e.error))?;
        let _ = writeln!(out, "edited {}", p.display());
    }
    Ok(0)
}
