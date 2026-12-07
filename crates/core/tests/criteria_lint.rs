//! `lint_task_criteria`: one test per block of
//! `reference/ai-utils/tests/test_criteria_lint.sh`.

use ai_core::brief::lint::{has_warnings_section, lint_task_criteria, lint_warnings};
use std::path::{Path, PathBuf};

const SHAPE_MARK: &str = "phrase grep on extracted text";

/// `make_fixture`: the given criterion lines under `## Acceptance Criteria`.
fn make_fixture(dir: &Path, name: &str, criteria: &[&str]) -> PathBuf {
    let mut body = String::from(
        "## Project\ndemo\n\n## Tasks\n1. Regenerate the PDF.\n\n## Acceptance Criteria\n",
    );
    for c in criteria {
        body.push_str(c);
        body.push('\n');
    }
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    path
}

/// `shape_hits`: lines of the file naming the extraction shape (`grep -cF`).
fn shape_hits(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| l.contains(SHAPE_MARK))
        .count()
}

#[test]
fn lint_1_raw_phrase_grep_warns() {
    let tmp = tempfile::tempdir().unwrap();
    let f = make_fixture(
        tmp.path(),
        "raw.md",
        &["- `pdftotext out.pdf - | grep -F -q 'Two Words'` exits 0"],
    );
    lint_task_criteria(&f).unwrap();
    assert!(has_warnings_section(&f), "no ## Criteria Warnings section");
    assert_eq!(shape_hits(&f), 1);
}

#[test]
fn lint_2_tr_join_is_silent() {
    let tmp = tempfile::tempdir().unwrap();
    let f = make_fixture(
        tmp.path(),
        "joined.md",
        &["- `pdftotext out.pdf - | tr '\\n' ' ' | grep -F -q 'Two Words'` exits 0"],
    );
    lint_task_criteria(&f).unwrap();
    assert_eq!(shape_hits(&f), 0);
}

#[test]
fn lint_3_single_token_is_silent() {
    let tmp = tempfile::tempdir().unwrap();
    let f = make_fixture(
        tmp.path(),
        "single.md",
        &["- `pdftotext out.pdf - | grep -F -q 'Handover'` exits 0"],
    );
    lint_task_criteria(&f).unwrap();
    assert_eq!(shape_hits(&f), 0);
}

#[test]
fn lint_4_no_criteria_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("nocrit.md");
    let body = "## Project\ndemo\n\n## Tasks\n1. Do the thing.\n";
    std::fs::write(&f, body).unwrap();
    lint_task_criteria(&f).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), body.as_bytes());
    assert!(lint_warnings(body.as_bytes()).is_empty());
}

#[test]
fn lint_4b_missing_file_is_ok() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("absent.md");
    lint_task_criteria(&f).unwrap();
    assert!(!f.exists());
    assert!(!has_warnings_section(&f));
}

#[test]
fn lint_5_both_forms_one_hit() {
    let tmp = tempfile::tempdir().unwrap();
    let f = make_fixture(
        tmp.path(),
        "both.md",
        &[
            "- `pdftotext report.pdf - | grep -c 'Conclusion and Handover'` returns 1 or more",
            "- `pdftotext report.pdf - | tr '\\n' ' ' | grep -c 'Conclusion and Handover'` returns 1 or more",
        ],
    );
    lint_task_criteria(&f).unwrap();
    assert_eq!(shape_hits(&f), 1);
}

#[test]
fn lint_6_git_state_still_fires() {
    let tmp = tempfile::tempdir().unwrap();
    let f = make_fixture(
        tmp.path(),
        "gitstate.md",
        &["- `git diff -- src/ | grep -E '^[+-]' | wc -l` returns 0"],
    );
    lint_task_criteria(&f).unwrap();
    let text = std::fs::read_to_string(&f).unwrap();
    assert!(
        text.contains("git working-tree state"),
        "shape 4 no longer fires"
    );
    assert_eq!(shape_hits(&f), 0);
}
