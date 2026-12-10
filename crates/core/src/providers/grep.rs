//! `grep -q[i]E PATTERN FILE`, as GNU grep runs it in the C locale
//! (measured in `rust:1.99`): the pattern is tried on each line; a NUL
//! byte ends a line like a newline does (a file holding one is binary,
//! and GNU grep then treats NULs as line ends); `.` matches any other
//! byte, invalid UTF-8 included; `-i` folds ASCII only. The caller builds
//! the regex with `(?-u)` (and `i` for `-i`) to get the last two.

use regex::bytes::Regex;

/// True when some line of `bytes` matches `re`. An empty input has no
/// line; a final newline does not start one.
pub fn any_line(bytes: &[u8], re: &Regex) -> bool {
    let mut lines = bytes.split(|&b| b == b'\n' || b == 0).peekable();
    while let Some(line) = lines.next() {
        if line.is_empty() && lines.peek().is_none() {
            return false;
        }
        if re.is_match(line) {
            return true;
        }
    }
    false
}

/// `grep -qiE`: ASCII case folding, any byte for `.` (see the module).
pub fn grep_ie(pattern: &str) -> Regex {
    Regex::new(&format!("(?i-u){pattern}")).expect("valid pattern")
}
