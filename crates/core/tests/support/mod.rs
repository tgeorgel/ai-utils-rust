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

pub mod agents;
pub mod ask;
pub mod bashref;
pub mod brief;
pub mod briefrun;
pub mod diff;
pub mod eval;
pub mod fakecli;
pub mod g0;
pub mod gitrepo;
pub mod history;
pub mod launcher;
pub mod propose;
pub mod run;
pub mod sched;
pub mod wtrun;

use std::path::Path;

/// `date -d @<epoch>` under `TZ=UTC`, as every bash fixture runs: the
/// `local_time` the Rust side of a parity test gets.
pub fn utc_local(epoch: i64) -> chrono::DateTime<chrono::FixedOffset> {
    chrono::DateTime::from_timestamp(epoch, 0)
        .unwrap()
        .fixed_offset()
}

/// Masks run-dependent text so bash and Rust output can be compared: every
/// local timestamp matching `\d{4}-\d{2}-\d{2}[ _]\d{2}[:-]\d{2}(:\d{2})?`
/// becomes `<TS>`, and the absolute fixture tree path becomes `<TREE>`.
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

/// Length of a timestamp at the start of `b`, if there is one:
/// `\d{4}-\d{2}-\d{2}[ _]\d{2}[:-]\d{2}(:\d{2})?`.
fn timestamp_len(b: &[u8]) -> Option<usize> {
    const SHAPE: &[u8] = b"dddd-dd-dd_dd:dd";
    if b.len() < SHAPE.len() {
        return None;
    }
    let fits = SHAPE.iter().zip(b).all(|(s, c)| match s {
        b'd' => c.is_ascii_digit(),
        b'_' => matches!(c, b' ' | b'_'),
        b':' => matches!(c, b':' | b'-'),
        _ => s == c,
    });
    if !fits {
        return None;
    }
    let seconds =
        b.len() >= 19 && b[16] == b':' && b[17].is_ascii_digit() && b[18].is_ascii_digit();
    Some(if seconds { 19 } else { 16 })
}
