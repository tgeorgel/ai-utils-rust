//! Task-file writers, each mirroring one function of the bash tool's
//! `lib.sh` (line numbers below), byte for byte.
//!
//! Like `taskfile`'s readers, a *record* is an awk line: content split on
//! `\n`, a final `\n` does not start an empty record, `\r` stays in it.

use std::io::{self, Write};
use std::path::Path;

/// awk records of `bytes`.
fn records(bytes: &[u8]) -> Vec<&[u8]> {
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes
        .strip_suffix(b"\n")
        .unwrap_or(bytes)
        .split(|&b| b == b'\n')
        .collect()
}

/// `[ -f "$file" ] || return 1`.
fn require_file(path: &Path) -> io::Result<()> {
    if path.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("not a regular file: {}", path.display()),
        ))
    }
}

/// `/^## Awaiting-Eval([[:space:]]|$)/`.
fn is_awaiting_heading(line: &[u8]) -> bool {
    match line.strip_prefix(b"## Awaiting-Eval") {
        Some([]) => true,
        Some([b, ..]) => matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'),
        None => false,
    }
}

/// `strip_awaiting_eval_section` (l.609): every `## Awaiting-Eval` section
/// removed, heading through the line before the next `## ` line. The file
/// is rewritten even with no section, so a missing final newline is added.
/// An error when the path is not a regular file (bash `return 1`).
pub fn strip_awaiting_eval_section(path: &Path) -> io::Result<()> {
    require_file(path)?;
    let bytes = std::fs::read(path)?;
    let mut out = Vec::with_capacity(bytes.len() + 1);
    let mut skip = false;
    for line in records(&bytes) {
        if is_awaiting_heading(line) {
            skip = true;
            continue;
        }
        if skip && line.starts_with(b"## ") {
            skip = false;
        }
        if !skip {
            out.extend_from_slice(line);
            out.push(b'\n');
        }
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path)
}

/// `set_awaiting_eval` (l.628): any section replaced by
/// `\n## Awaiting-Eval\n<report>\n` at the end of the file, `report` reduced
/// to `basename | tr -cd '[:alnum:]._-'`. `Ok(false)`, the file untouched,
/// when that leaves nothing (bash `return 1`); an error when the path is not
/// a regular file.
pub fn set_awaiting_eval(path: &Path, report: &str) -> io::Result<bool> {
    require_file(path)?;
    let report = crate::project::sanitise(report);
    if report.is_empty() {
        return Ok(false);
    }
    strip_awaiting_eval_section(path)?;
    append(path, format!("\n## Awaiting-Eval\n{report}\n").as_bytes())?;
    Ok(true)
}

/// `>> "$file"`: `bytes` appended, the file created when missing.
pub fn append(path: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(bytes)
}
