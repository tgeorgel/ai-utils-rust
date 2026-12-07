//! `brief_criteria_issues`: the validator cases of
//! `reference/ai-utils/tests/test_brief_criteria.py`, one test each.

use ai_core::brief::criteria::brief_criteria_issues;

const NAME: &str = "2026-09-20_report.md";

/// `draft(criterion, name)`: one task block holding `criterion` under
/// `## Acceptance Criteria`.
fn draft_named(criterion: &str, name: &str) -> String {
    format!(
        "===TASK_FILE_BEGIN: {name}===\n## Project\ndemo\n## Tasks\n1. Write report.md.\n## Acceptance Criteria\n{criterion}\n===TASK_FILE_END===\n"
    )
}

fn draft(criterion: &str) -> String {
    draft_named(criterion, NAME)
}

fn issues(text: &str) -> String {
    String::from_utf8(brief_criteria_issues(text.as_bytes())).unwrap()
}

#[test]
fn test_git_variants_and_multiline() {
    for check in [
        "- `git diff -- src/ | wc -l` returns 0",
        "1. `git -C /repo diff -- src/ |\n   wc -l` returns `0`",
        "* Report `git status --porcelain`; it must be clean",
        "- `git -C /repo status --porcelain | grep src/` returns no output",
        "- `git diff --quiet -- src/` exits 0",
    ] {
        let out = issues(&draft(check));
        assert!(
            out.contains("git working-tree assertion"),
            "{check:?}: {out:?}"
        );
    }
}

#[test]
fn test_valid_counts_reporting_and_content_checks() {
    for check in [
        "- `grep -c '^Q1:' report.md` prints 1",
        "- Record `git -C /repo status --porcelain` output for diagnosis",
        "- `git diff -- src/ | grep -c forbiddenMarker` returns 0",
        "- `git diff -- src/ | grep -q expectedMarker` exits 0",
        "- Record matching execution-time SHA-256 fingerprints for config",
        "- `pdftotext report.pdf - | tr '\\n' ' ' | grep -F 'Two Words'` exits 0",
        "- `pdftotext report.pdf - | grep -F 'Word'` exits 0",
    ] {
        assert_eq!(issues(&draft(check)), "", "{check:?}");
    }
}

#[test]
fn test_wrapping_and_incomplete_checks() {
    assert!(
        issues(&draft(
            "- `pdftotext out.pdf - | grep -F 'Two Words'` exits 0"
        ))
        .contains("phrase search")
    );
    assert!(issues(&draft("- `grep -c Sources ...` returns 1")).contains("abbreviated command"));
    assert!(issues(&draft("")).contains("missing nonempty"));
    assert!(
        issues(&draft("- exists").replace("===TASK_FILE_END===", ""))
            .contains("malformed task delimiters")
    );
}

#[test]
fn test_validator_never_executes_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let marker = tmp.path().join("should-not-exist");
    issues(&draft(&format!("- `touch {}` succeeds", marker.display())));
    assert!(!marker.exists());
}

/// The exact text of each message, as bash prints it.
#[test]
fn messages_are_bash_text() {
    assert_eq!(
        issues(&draft("- `git diff -- src/ | wc -l` returns 0")),
        format!(
            "{NAME}: git working-tree assertion; use execution-time preservation evidence or task-owned content checks.\n  - `git diff -- src/ | wc -l` returns 0\n"
        )
    );
    assert_eq!(
        issues(&draft("")),
        format!("{NAME}: missing nonempty acceptance checklist.\n")
    );
    assert_eq!(issues(""), "draft: missing or malformed task delimiters.\n");
}
