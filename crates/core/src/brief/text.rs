//! Small byte-level helpers shared by the lint and the validator: the
//! regex builder, C-locale whitespace, awk records and one `sed` cut. The
//! cut's pattern (`.*|[[:space:]]*grep`, in `from_last_grep`) is the one
//! shared here; every rule pattern stays in its own rule set.

use regex::bytes::{Regex, RegexBuilder};

/// A `grep -E` (or `grep -iE` when `fold`) pattern on bytes, C locale.
pub(crate) fn ere(pattern: &str, fold: bool) -> Regex {
    RegexBuilder::new(pattern)
        .unicode(false)
        .case_insensitive(fold)
        .build()
        .expect("pattern compiles")
}

/// `[[:space:]]` in the C locale: space and 0x09 to 0x0D.
pub(crate) fn is_space(b: u8) -> bool {
    b == b' ' || (0x09..=0x0d).contains(&b)
}

/// awk records: lines split on `\n`, no empty record after a final newline.
pub(crate) fn records(content: &[u8]) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = content.split(|&b| b == b'\n').collect();
    if content.is_empty() || content.ends_with(b"\n") {
        v.pop();
    }
    v
}

/// `sed 's/.*|[[:space:]]*grep/grep/'`: from the last `|`, optional
/// whitespace and `grep` onwards (BRE: the `|` is literal, no `\b`).
pub(crate) fn from_last_grep(line: &[u8]) -> Vec<u8> {
    for (i, _) in line.iter().enumerate().rev().filter(|(_, b)| **b == b'|') {
        let mut j = i + 1;
        while j < line.len() && is_space(line[j]) {
            j += 1;
        }
        if line[j..].starts_with(b"grep") {
            return line[j..].to_vec();
        }
    }
    line.to_vec()
}
