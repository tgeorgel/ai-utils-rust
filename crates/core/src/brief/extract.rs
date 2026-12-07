//! The task-file extraction of `ai-brief` (the `N_FILES=$(awk …)` statement,
//! l.730–762), run by gawk in the C locale.
//!
//! The only destination is the directory given: a proposed name loses every
//! path component and is reduced to `[A-Za-z0-9._-]` byte by byte, so no
//! model output can steer a write anywhere else.

use super::text::{is_space, records};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const BEGIN: &[u8] = b"===TASK_FILE_BEGIN: ";
const END: &[u8] = b"===TASK_FILE_END===";

/// The file name of a `BEGIN` line (the prefix already removed):
/// `sub(/===[ \t]*$/, "")`, `gsub(/.*\//, "")`, every byte outside
/// `[A-Za-z0-9._-]` becomes `-`, and `.md` is appended when missing.
/// `None` for an empty name or `.md` (the block is skipped).
fn file_name(rest: &[u8]) -> Option<String> {
    let mut name = rest;
    // The leftmost `===` followed only by blanks to the end.
    if let Some(i) = (0..name.len()).find(|&i| {
        name[i..].starts_with(b"===") && name[i + 3..].iter().all(|&b| b == b' ' || b == b'\t')
    }) {
        name = &name[..i];
    }
    if let Some(i) = name.iter().rposition(|&b| b == b'/') {
        name = &name[i + 1..];
    }
    let mut s: String = name
        .iter()
        .map(|&b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') {
                b as char
            } else {
                '-'
            }
        })
        .collect();
    if !s.is_empty() && !s.ends_with(".md") {
        s.push_str(".md");
    }
    (!s.is_empty() && s != ".md").then_some(s)
}

/// gawk's truth value of a field that "looks numeric" (a strnum): false when
/// the text, blanks around it allowed, is a decimal number whose value is 0
/// (`0`, `-0`, `.0`, `0e5`, `1e-400` …).
fn is_numeric_zero(field: &[u8]) -> bool {
    let start = field.iter().position(|&b| !is_space(b));
    let Some(start) = start else { return false };
    let end = field.iter().rposition(|&b| !is_space(b)).unwrap() + 1;
    let s = &field[start..end];
    let mut i = 0;
    if matches!(s.first(), Some(b'+' | b'-')) {
        i = 1;
    }
    let digits = |i: &mut usize| {
        let from = *i;
        while *i < s.len() && s[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - from
    };
    let int = digits(&mut i);
    let mut frac = 0;
    if s.get(i) == Some(&b'.') {
        i += 1;
        frac = digits(&mut i);
    }
    if int + frac == 0 {
        return false;
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(s.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if digits(&mut j) == 0 {
            return false;
        }
        i = j;
    }
    if i != s.len() {
        return false;
    }
    std::str::from_utf8(s)
        .ok()
        .and_then(|t| t.parse::<f64>().ok())
        .is_some_and(|v| v == 0.0)
}

/// Extracts the task blocks of `text` (`$RESULT_TEXT`, read as
/// `printf '%s\n'` writes it) into `dir` and returns the manifest: the file
/// names in write order, a repeated name listed each time (its file is
/// overwritten). Each file is written when its `===TASK_FILE_END===` line
/// (a prefix match) is reached, as the block's lines joined by `\n` plus a
/// final `\n`. A block with no END, or interrupted by another BEGIN, is
/// dropped. An I/O error stops the extraction where gawk stops (the files
/// already written stay).
///
/// gawk detail kept: the buffer is `buffer ? buffer "\n" $0 : $0`, so while
/// it is empty or holds one line that reads as numeric zero it is replaced,
/// not extended (leading blank lines of a block are dropped).
pub fn extract_task_files(text: &[u8], dir: &Path) -> io::Result<Vec<String>> {
    let mut input = text.to_vec();
    input.push(b'\n');
    let mut manifest = Vec::new();
    let mut in_file = false;
    let mut filename: Option<String> = None;
    let mut buffer: Vec<u8> = Vec::new();
    // The buffer was assigned straight from `$0` (a strnum candidate).
    let mut from_field = false;
    for line in records(&input) {
        if let Some(rest) = line.strip_prefix(BEGIN) {
            filename = file_name(rest);
            in_file = filename.is_some();
            if in_file {
                buffer.clear();
                from_field = false;
            }
            continue;
        }
        if line.starts_with(END) {
            if let (true, Some(name)) = (in_file, &filename) {
                let mut body = buffer.clone();
                body.push(b'\n');
                std::fs::write(dir.join(OsStr::from_bytes(name.as_bytes())), body)?;
                manifest.push(name.clone());
            }
            in_file = false;
            filename = None;
            continue;
        }
        if in_file {
            let truthy = !buffer.is_empty() && !(from_field && is_numeric_zero(&buffer));
            if truthy {
                buffer.push(b'\n');
                buffer.extend_from_slice(line);
                from_field = false;
            } else {
                buffer = line.to_vec();
                from_field = true;
            }
        }
    }
    Ok(manifest)
}
