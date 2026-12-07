//! The proposal JSON exactly as Python writes it:
//! `json.dump({'files': files, 'edits': edits}, f, indent=1)`.
//!
//! `ensure_ascii` is on: every character outside `' '..='~'` is escaped
//! (`\"`, `\\`, `\n`, `\r`, `\t`, `\b`, `\f`, otherwise `\uXXXX` in lowercase
//! hex, a surrogate pair above U+FFFF). With `indent` set Python's item
//! separator is `,` then a newline, and `: ` between key and value; one
//! space per level; no trailing newline. An empty object or list is `{}` or
//! `[]`.

use super::engine::Edit;
use std::fmt::Write;

/// `json.dumps(s)` with `ensure_ascii=True`.
pub fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{u:04x}");
                }
            }
        }
    }
    out.push('"');
    out
}

/// `{"files": {basename: path, …}, "edits": [{"file", "old", "new"}, …]}`.
pub fn dump(files: &[(String, String)], edits: &[Edit]) -> String {
    let mut out = String::from("{\n \"files\": ");
    if files.is_empty() {
        out.push_str("{}");
    } else {
        out.push_str("{\n");
        let items: Vec<String> = files
            .iter()
            .map(|(k, v)| format!("  {}: {}", string(k), string(v)))
            .collect();
        out.push_str(&items.join(",\n"));
        out.push_str("\n }");
    }
    out.push_str(",\n \"edits\": ");
    if edits.is_empty() {
        out.push_str("[]");
    } else {
        out.push_str("[\n");
        let items: Vec<String> = edits
            .iter()
            .map(|e| {
                format!(
                    "  {{\n   \"file\": {},\n   \"old\": {},\n   \"new\": {}\n  }}",
                    string(&e.file),
                    string(&e.old),
                    string(&e.new)
                )
            })
            .collect();
        out.push_str(&items.join(",\n"));
        out.push_str("\n ]");
    }
    out.push_str("\n}");
    out
}
