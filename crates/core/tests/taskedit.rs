//! Task-file writers (`taskedit`) and fractional test timeouts.

use ai_core::config::Config;
use ai_core::taskedit::{append, set_awaiting_eval, strip_awaiting_eval_section};
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};

fn file(dir: &Path, body: &str) -> PathBuf {
    let p = dir.join("t.md");
    std::fs::write(&p, body).unwrap();
    p
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

#[test]
fn strip_awaiting_eval_stops_at_next_heading() {
    let tmp = tempfile::tempdir().unwrap();
    let p = file(
        tmp.path(),
        "# t\n\n## Awaiting-Eval\nreport.md\n### inner\nmore\n## Next\nkept\n",
    );
    strip_awaiting_eval_section(&p).unwrap();
    assert_eq!(read(&p), "# t\n\n## Next\nkept\n");
}

/// bash matches `/^## Awaiting-Eval([[:space:]]|$)/`: a longer heading such
/// as `## Awaiting-Evaluation` (or `## Awaiting-Eval:`) is not the section,
/// and stays.
#[test]
fn strip_awaiting_eval_needs_space_or_end_after_heading() {
    let tmp = tempfile::tempdir().unwrap();
    let body = "# t\n## Awaiting-Evaluation\nx\n## Awaiting-Eval:\ny\n## Awaiting-Eval \r\nz\n";
    let p = file(tmp.path(), body);
    strip_awaiting_eval_section(&p).unwrap();
    assert_eq!(
        read(&p),
        "# t\n## Awaiting-Evaluation\nx\n## Awaiting-Eval:\ny\n"
    );
}

/// awk rewrites every record with `\n`: a missing final newline is added
/// even when there is no section.
#[test]
fn strip_awaiting_eval_adds_final_newline() {
    let tmp = tempfile::tempdir().unwrap();
    let p = file(tmp.path(), "# t\nno newline");
    strip_awaiting_eval_section(&p).unwrap();
    assert_eq!(read(&p), "# t\nno newline\n");
}

#[test]
fn strip_awaiting_eval_missing_file_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(strip_awaiting_eval_section(&tmp.path().join("nope.md")).is_err());
}

/// One section after two calls. The blank line `set_awaiting_eval` writes
/// before its heading is not part of the section, so each call leaves one
/// more blank line behind (bash quirk, kept).
#[test]
fn set_awaiting_eval_replaces_and_sanitises() {
    let tmp = tempfile::tempdir().unwrap();
    let p = file(tmp.path(), "# t\n## Awaiting-Eval\nold.md\n## Notes\nn\n");
    assert!(set_awaiting_eval(&p, "../x y.md").unwrap());
    assert!(set_awaiting_eval(&p, "../x y.md").unwrap());
    assert_eq!(read(&p), "# t\n## Notes\nn\n\n\n## Awaiting-Eval\nxy.md\n");
}

/// bash `return 1` before touching the file.
#[test]
fn set_awaiting_eval_empty_basename_leaves_file() {
    let tmp = tempfile::tempdir().unwrap();
    let p = file(tmp.path(), "# t\n## Awaiting-Eval\nold.md\n");
    assert!(!set_awaiting_eval(&p, "a/ $%").unwrap());
    assert!(!set_awaiting_eval(&p, "").unwrap());
    assert_eq!(read(&p), "# t\n## Awaiting-Eval\nold.md\n");
}

#[test]
fn append_creates_and_appends() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("r.md");
    append(&p, b"a\n").unwrap();
    append(&p, b"b").unwrap();
    assert_eq!(read(&p), "a\nb");
}

fn cfg(text: &str) -> Config {
    Config::parse(text, Path::new("/home/u"))
}

#[test]
fn test_timeout_fractional() {
    assert_eq!(cfg("test_timeout_min=0.05\n").test_timeout_sec(), 3);
    assert_eq!(cfg("test_timeout_min=0.001\n").test_timeout_sec(), 1);
    assert_eq!(cfg("test_timeout_min=20\n").test_timeout_sec(), 1200);
    assert_eq!(cfg("").test_timeout_sec(), 1200);
}

/// awk's string-to-number: the leading numeric prefix, else 0, then floored
/// at one second.
#[test]
fn test_timeout_awk_conversion() {
    assert_eq!(cfg("test_timeout_min=abc\n").test_timeout_sec(), 1);
    assert_eq!(cfg("test_timeout_min=5abc\n").test_timeout_sec(), 300);
    assert_eq!(cfg("test_timeout_min=1e1\n").test_timeout_sec(), 600);
    assert_eq!(cfg("test_timeout_min=.5\n").test_timeout_sec(), 30);
    assert_eq!(cfg("test_timeout_min=-3\n").test_timeout_sec(), 1);
    assert_eq!(cfg("test_timeout_min=0x10\n").test_timeout_sec(), 1);
    assert_eq!(cfg("test_timeout_min=''\n").test_timeout_sec(), 1200);
}

/// `${eval_timeout_min:-${task_timeout_min:-45}}`, raw strings.
#[test]
fn eval_timeout_falls_back_to_task_timeout() {
    assert_eq!(cfg("").eval_timeout_sec(), 2700);
    assert_eq!(cfg("task_timeout_min=10\n").eval_timeout_sec(), 600);
    assert_eq!(cfg("task_timeout_min=x\n").eval_timeout_sec(), 1);
    assert_eq!(
        cfg("task_timeout_min=10\neval_timeout_min=0.5\n").eval_timeout_sec(),
        30
    );
}
