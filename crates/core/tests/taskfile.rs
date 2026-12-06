//! Task-file readers. Each test is named after the bash quirk it pins.

use ai_core::taskfile::*;
use std::path::Path;

fn d(c: &str) -> Option<String> {
    runner_from_task(c, Some("claude"))
}

#[test]
fn runner_prefix_heading_matches() {
    assert_eq!(runner_raw("## Runners\nGrok\n"), "grok");
}

#[test]
fn runner_first_token_lowercased() {
    assert_eq!(runner_raw("## Runner\n  Codex extra\n"), "codex");
}

#[test]
fn runner_any_or_empty_uses_default() {
    for c in [
        "## Runner\nany\n",
        "## Runner\n\n## Model\n",
        "# no section\n",
    ] {
        assert_eq!(d(c).as_deref(), Some("claude"), "{c:?}");
        assert_eq!(runner_from_task(c, None), None, "{c:?}");
        assert_eq!(runner_from_task(c, Some("")), None, "{c:?}");
    }
    assert_eq!(d("## Runner\nGrok\n").as_deref(), Some("grok"));
}

#[test]
fn runner_whitespace_line_is_empty() {
    assert_eq!(runner_raw("## Runner\n   \nclaude\n"), "");
    assert_eq!(
        runner_from_task("## Runner\n   \nother\n", Some("dflt")).as_deref(),
        Some("dflt")
    );
}

#[test]
fn runner_strips_cr() {
    assert_eq!(runner_raw("## Runner\r\nGrok\r\n"), "grok");
}

#[test]
fn runner_missing_file_is_none() {
    assert_eq!(
        runner_from_task_file(Path::new("/nonexistent/aiu.md"), Some("claude")),
        None
    );
}

#[test]
fn model_does_not_stop_at_next_heading() {
    assert_eq!(
        model_from_task("## Model\n## Context\nsome text\n"),
        "sometext"
    );
}

#[test]
fn model_keeps_brackets() {
    assert_eq!(
        model_from_task("## Model\nclaude-opus-5 [1m]\n"),
        "claude-opus-5[1m]"
    );
}

#[test]
fn project_keeps_cr() {
    assert_eq!(project_from_task("## Project\r\ndemo\r\n"), "demo\r");
}

#[test]
fn project_first_field_after_tabs() {
    assert_eq!(project_from_task("## Project\n\tdemo\tx\n"), "demo");
    assert_eq!(project_from_task("## Project\n## Other\ndemo\n"), "");
}

#[test]
fn depends_on_sanitises_and_skips_empty_tokens() {
    assert_eq!(
        depends_on_from_task("## Depends-on\n**\n`2026-09-12_a.md` - why\n").as_deref(),
        Some("2026-09-12_a.md")
    );
    assert_eq!(
        depends_on_from_task("## Depends-on\n\n## Notes\nfoo.md\n"),
        None
    );
}

#[test]
fn retries_first_numeric_line() {
    assert_eq!(retries_from_task("## Retries\nx\n2\n"), Some(2));
    assert_eq!(retries_from_task("## Retries\n## X\n3\n"), None);
}

/// Quirk: `/^[0-9]+$/` does not match "2\r", so a CRLF file has no retries.
#[test]
fn retries_crlf_not_read() {
    assert_eq!(retries_from_task("## Retries\r\n2\r\n"), None);
}

#[test]
fn field_inline_and_next_line() {
    assert_eq!(field("## Kind: monitor\n", "Kind"), "monitor");
    assert_eq!(field("## Kind monitor", "Kind"), "monitor");
    assert_eq!(field("## project \nDemo\n", "Project"), "Demo");
    assert_eq!(field("## Project\n\nx\n", "Project"), "");
}

#[test]
fn field_next_line_heading_is_absent() {
    assert_eq!(field("## Branch\n# not a value\n", "Branch"), "");
    assert_eq!(field("## Kind", "Kind"), "");
}

#[test]
fn field_strips_cr_and_surrounding_space() {
    assert_eq!(field("## Agent:   Watcher  \r\n", "Agent"), "Watcher");
    assert_eq!(field("## Project\r\n  demo \r\n", "Project"), "demo");
}

#[test]
fn section_concatenates_repeated_headings() {
    let c = "## Aliases\n- a\n\n## Other\nz\n## Aliases\n- b\n";
    assert_eq!(section(c, "Aliases"), "- a\n\n- b\n");
}

#[test]
fn section_heading_colon_and_case() {
    assert_eq!(section("## aliases:\n- a\n", "Aliases"), "- a\n");
}

#[test]
fn section_strips_cr_and_ends_last_line() {
    assert_eq!(section("## Aliases\r\n- a\r\n- b", "Aliases"), "- a\n- b\n");
}

#[test]
fn non_utf8_does_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("t.md");
    std::fs::write(&p, b"## Project\n\xff\xfe\n## Runner\ncl\xe9ude\n").unwrap();
    let _ = project_from_task_file(&p);
    let _ = runner_from_task_file(&p, Some("x"));
    let _ = model_from_task_file(&p);
    let _ = field_file(&p, "Project");
    let _ = section_file(&p, "Project");
    let _ = depends_on_from_task_file(&p);
    let _ = retries_from_task_file(&p);
}

#[test]
fn task_slug_strips_date_and_extension() {
    assert_eq!(task_slug_from_name("2026-08-13_c1-ch01.md"), "c1-ch01");
    assert_eq!(task_slug_from_name("c1-ch01.md"), "c1-ch01");
    assert_eq!(task_slug_from_name("/x/run/2026-08-13_a.md"), "a");
    assert_eq!(task_slug_from_name("dir/"), "dir");
    assert_eq!(task_slug_from_name(".md"), ".md");
}

#[test]
fn set_retries_appends_then_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("t.md");
    std::fs::write(&p, "# T\n").unwrap();
    set_retries(&p, 1).unwrap();
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        "# T\n\n## Retries\n1\n"
    );
    set_retries(&p, 2).unwrap();
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        "# T\n\n## Retries\n2\n"
    );
    assert!(!dir.path().join("t.md.tmp").exists());
}

#[test]
fn set_retries_heading_at_eof_and_bytes_kept() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("t.md");
    std::fs::write(&p, b"\xff\n## Retries").unwrap();
    set_retries(&p, 5).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"\xff\n## Retries\n5\n");
}

/// Quirk: `field Base` on `## Base Branch x` matches the inline form and
/// returns the rest of the line.
#[test]
fn field_name_with_space_and_prefix_quirk() {
    assert_eq!(
        field("## Base Branch: release/2.x\n", "Base Branch"),
        "release/2.x"
    );
    assert_eq!(
        field("## Base Branch\nrelease/3.x\n", "Base Branch"),
        "release/3.x"
    );
    assert_eq!(field("## Base Branch\nrelease/3.x\n", "Base"), "Branch");
}
