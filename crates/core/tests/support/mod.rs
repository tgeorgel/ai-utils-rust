//! Shared test support. Included by each integration test with `mod support;`.
#![allow(dead_code, unused_macros, unused_imports)]

/// Early-returns from the enclosing test, printing a skip line to stderr,
/// when differential tests against the bash reference are disabled.
macro_rules! bashref_test {
    () => {
        if !$crate::support::bashref::enabled() {
            eprintln!("skipped: AIU_BASHREF unset");
            return;
        }
    };
}

pub mod bashref;
pub mod gitrepo;
pub mod launcher;

use std::path::Path;

/// Masks run-dependent text so bash and Rust output can be compared: every
/// `YYYY-MM-DD HH:MM` or `YYYY-MM-DD HH:MM:SS` becomes `<TS>`, and the
/// absolute fixture tree path becomes `<TREE>`.
pub fn mask(s: &str, tree: &Path) -> String {
    let tree = tree.to_string_lossy();
    let replaced;
    let s = if tree.is_empty() {
        s
    } else {
        replaced = s.replace(tree.as_ref(), "<TREE>");
        &replaced
    };
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        match timestamp_len(&b[i..]) {
            Some(n) => {
                out.push_str(&s[copied..i]);
                out.push_str("<TS>");
                i += n;
                copied = i;
            }
            None => i += 1,
        }
    }
    out.push_str(&s[copied..]);
    out
}

/// Length of a timestamp at the start of `b`, if there is one.
fn timestamp_len(b: &[u8]) -> Option<usize> {
    const SHAPE: &[u8] = b"dddd-dd-dd dd:dd";
    if b.len() < SHAPE.len() {
        return None;
    }
    let fits = SHAPE.iter().zip(b).all(|(s, c)| match s {
        b'd' => c.is_ascii_digit(),
        _ => s == c,
    });
    if !fits {
        return None;
    }
    let seconds =
        b.len() >= 19 && b[16] == b':' && b[17].is_ascii_digit() && b[18].is_ascii_digit();
    Some(if seconds { 19 } else { 16 })
}
