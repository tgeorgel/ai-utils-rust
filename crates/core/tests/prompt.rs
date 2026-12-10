//! `prompt`: the run prompts against the reference text of `ai-task`, and
//! the result report's assembly (bash l.943–990).

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::prompt::{report_body, report_footer, report_header, strategy_prompt, work_prompt};
use ai_core::providers::stub::Stub;
use ai_core::providers::{Provider, RunRequest};
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::io;
use std::path::{Path, PathBuf};

fn reference() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/ai-task"),
    )
    .expect("read reference ai-task")
}

/// The text between `start` (excluded) and the first `end` after it.
fn between<'a>(s: &'a str, start: &str, end: &str) -> &'a str {
    let from = s.find(start).unwrap_or_else(|| panic!("{start:?}")) + start.len();
    let len = s[from..].find(end).unwrap_or_else(|| panic!("{end:?}"));
    &s[from..from + len]
}

/// `PREAMBLE="…"` (l.788–790). Raw source text: it contains no expansion.
fn ref_preamble() -> String {
    let p = between(&reference(), "        PREAMBLE=\"", "\"\n").to_owned();
    assert!(p.starts_with("AUTONOMOUS MODE:"));
    assert!(!p.contains(['$', '`', '\\', '"']), "{p}");
    p
}

/// The `PROJECT CONTEXT` paragraph (l.796–798), `$PROJECTS_DIR` and
/// `${PROJECT}` substituted.
fn ref_project_context(projects: &Path, project: &str) -> String {
    let raw = between(&reference(), "PREAMBLE=\"$PREAMBLE\n\n", "\"\n").to_owned();
    assert!(raw.starts_with("PROJECT CONTEXT:"), "{raw}");
    raw.replace("$PROJECTS_DIR", &projects.to_string_lossy())
        .replace("${PROJECT}", project)
}

/// The strategy prompt (l.1127–1140) with `$NEW_RETRIES` and the task text
/// substituted.
fn ref_strategy(attempt: u32, task_text: &str) -> String {
    let script = reference();
    let raw = between(&script, "ai_run \"STRATEGY", "$(cat \"$TASK_FILE\")\"");
    let raw = format!("STRATEGY{raw}");
    assert!(raw.starts_with("STRATEGY MODE:"), "{raw}");
    format!(
        "{}{task_text}",
        raw.replace("$NEW_RETRIES", &attempt.to_string())
    )
}

/// A provider whose only behaviour is a fixed preamble extra.
struct Extra(&'static str);

impl Provider for Extra {
    fn name(&self) -> &str {
        "extra"
    }
    fn run(&self, _req: &RunRequest) -> io::Result<i32> {
        Ok(0)
    }
    fn json_text(&self, _capture: &Path) -> String {
        String::new()
    }
    fn usage_table(&self, _capture: &Path) -> String {
        String::new()
    }
    fn is_auth_failure(&self, _capture: &Path) -> bool {
        false
    }
    fn model_alias(&self, raw: &str) -> String {
        raw.to_owned()
    }
    fn preamble_extra(&self, _task_file: &Path) -> String {
        self.0.to_owned()
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    ctx: Ctx,
    task: PathBuf,
    wd: PathBuf,
}

/// A tree with project `p` (working directory `<tmp>/wd`, created) and
/// project `gone` (working directory missing), and the task file `t.md`.
fn env(task: &str, project_extra: &str) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("tasks");
    let wd = tmp.path().join("wd");
    std::fs::create_dir_all(root.join("projects")).unwrap();
    std::fs::create_dir_all(root.join("inbox")).unwrap();
    std::fs::create_dir_all(&wd).unwrap();
    std::fs::write(
        root.join("projects/p.md"),
        format!(
            "# p\n\n## Working Directory\n{}\n{project_extra}",
            wd.display()
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("projects/gone.md"),
        "# gone\n\n## Working Directory\n/nonexistent/aiu/wd\n",
    )
    .unwrap();
    let file = root.join("inbox/t.md");
    std::fs::write(&file, task).unwrap();
    let home = tmp.path().to_path_buf();
    let ctx = Ctx {
        tree: Tree::new(&root),
        cfg: Config::parse("", &home),
        providers_dir: None,
        cli_path: None,
        home,
    };
    Env {
        _tmp: tmp,
        ctx,
        task: file,
        wd,
    }
}

fn work(e: &Env, project: &str, provider: &dyn Provider) -> (String, Option<PathBuf>, String) {
    let mut err = Vec::new();
    let (p, wd) = work_prompt(&e.ctx, &e.task, project, provider, None, &mut err).unwrap();
    (p, wd, String::from_utf8(err).unwrap())
}

#[test]
fn work_prompt_no_project_is_preamble_and_task() {
    let e = env("# t\n\nDo it.\n\n\n", "");
    let (p, wd, err) = work(&e, "", &Stub::default());
    assert_eq!(p, format!("{}\n\n# t\n\nDo it.", ref_preamble()));
    assert_eq!(wd, None);
    assert_eq!(err, "");
}

#[test]
fn work_prompt_project_context_and_workdir() {
    let e = env("# t\n", "");
    let (p, wd, _) = work(&e, "p", &Stub::default());
    let ctx = ref_project_context(&e.ctx.tree.projects(), "p");
    assert_eq!(p, format!("{}\n\n{ctx}\n\n# t", ref_preamble()));
    assert_eq!(wd.as_deref(), Some(e.wd.as_path()));
}

#[test]
fn work_prompt_missing_workdir_keeps_context_drops_workdir() {
    let e = env("# t\n", "");
    let (p, wd, _) = work(&e, "gone", &Stub::default());
    let ctx = ref_project_context(&e.ctx.tree.projects(), "gone");
    assert_eq!(p, format!("{}\n\n{ctx}\n\n# t", ref_preamble()));
    assert_eq!(wd, None);
}

#[test]
fn work_prompt_unknown_project_has_no_context() {
    let e = env("# t\n", "");
    let (p, wd, _) = work(&e, "nope", &Stub::default());
    assert_eq!(p, format!("{}\n\n# t", ref_preamble()));
    assert_eq!(wd, None);
}

#[test]
fn work_prompt_instructions_and_extra() {
    let e = env("# t\n", "\n## Instructions\nrules.md\n");
    std::fs::write(e.ctx.tree.projects().join("rules.md"), "be careful\n\n\n").unwrap();
    let (p, _, err) = work(&e, "p", &Extra("extra line\n\n"));
    let ctx = ref_project_context(&e.ctx.tree.projects(), "p");
    let src = e.ctx.tree.projects().join("rules.md");
    assert_eq!(
        p,
        format!(
            "{}\n\n{ctx}\n\n\n--- BEGIN PROJECT INSTRUCTIONS ---\nSource: {}\n\nbe careful\n\n--- END PROJECT INSTRUCTIONS ---\n\nextra line\n\n# t",
            ref_preamble(),
            src.display()
        )
    );
    assert_eq!(err, "");
}

/// `TASK_TEXT=$(cat "$TASK_FILE")` failing stops bash (`set -e`) before
/// `project_instructions` runs: an error, and no instruction warning.
#[test]
fn work_prompt_unreadable_task_is_an_error_before_instructions() {
    let e = env("# t\n", "\n## Instructions\nmissing.md\n");
    // With the task readable, these instructions do warn.
    let (_, _, warned) = work(&e, "p", &Stub::default());
    assert!(
        warned.starts_with("Project instructions unavailable: "),
        "{warned}"
    );

    std::fs::remove_file(&e.task).unwrap();
    let mut err = Vec::new();
    let r = work_prompt(&e.ctx, &e.task, "p", &Stub::default(), None, &mut err);
    assert_eq!(r.unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(String::from_utf8(err).unwrap(), "");
}

#[test]
fn work_prompt_task_text_lossy_and_nul_dropped() {
    let e = env("", "");
    std::fs::write(&e.task, b"a\0b\xff\n\n").unwrap();
    let (p, _, _) = work(&e, "", &Stub::default());
    assert!(p.ends_with("\n\nab\u{fffd}"), "{p:?}");
}

/// CLAUDE.md "ai-task's prompt bodies": the PROJECT CONTEXT paragraph, the
/// extra block and the task text sit at column 0; the shared text names no
/// vendor and has no double quote.
#[test]
fn preamble_has_no_vendor_and_no_leading_space_lines() {
    let e = env("# task\nbody\n", "");
    let (p, _, _) = work(&e, "p", &Extra("EXTRA BLOCK"));
    for line in p.lines() {
        assert!(!line.starts_with([' ', '\t']), "indented line: {line:?}");
    }
    for start in [
        "PROJECT CONTEXT:",
        "EXTRA BLOCK",
        "# task",
        "ACCEPTANCE CRITERIA:",
    ] {
        assert!(
            p.lines().any(|l| l.starts_with(start)),
            "{start:?} not at column 0"
        );
    }
    let s = strategy_prompt(&e.task, 2);
    for text in [ref_preamble(), s.clone()] {
        assert!(!text.contains('"'), "double quote in {text}");
        let lower = text.to_lowercase();
        for vendor in ["claude", "grok", "codex", "anthropic", "xai", "openai"] {
            assert!(
                !lower
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|w| w == vendor),
                "vendor {vendor} named"
            );
        }
    }
    assert!(
        s.lines().any(|l| l == "# task"),
        "task text not at column 0"
    );
}

#[test]
fn strategy_prompt_matches_reference() {
    let e = env("# t\n\nDo it.\n\n## Retries\n2\n\n\n", "");
    assert_eq!(
        strategy_prompt(&e.task, 2),
        ref_strategy(2, "# t\n\nDo it.\n\n## Retries\n2")
    );
    assert!(strategy_prompt(&e.task, 3).contains("## Retry Strategy (Attempt 3)"));
}

#[test]
fn header_and_footer() {
    assert_eq!(
        report_header("t", "alpha", "2026-12-06 09:41"),
        "# t\n\n**Runner:** alpha\n**Started:** 2026-12-06 09:41\n\n---\n\n"
    );
    assert_eq!(
        report_footer("2026-12-06 09:42"),
        "\n---\n\n**Finished:** 2026-12-06 09:42\n"
    );
}

/// A provider reading the capture as the response, with a fixed usage table.
struct Usage(&'static str);

impl Provider for Usage {
    fn name(&self) -> &str {
        "usage"
    }
    fn run(&self, _req: &RunRequest) -> io::Result<i32> {
        Ok(0)
    }
    fn json_text(&self, capture: &Path) -> String {
        // Deliberately untrimmed: report_body strips like `$(...)`.
        std::fs::read_to_string(capture).unwrap_or_default()
    }
    fn usage_table(&self, _capture: &Path) -> String {
        self.0.to_owned()
    }
    fn is_auth_failure(&self, _capture: &Path) -> bool {
        false
    }
    fn model_alias(&self, raw: &str) -> String {
        raw.to_owned()
    }
    fn preamble_extra(&self, _task_file: &Path) -> String {
        String::new()
    }
}

fn body(p: &dyn Provider, json: &[u8], err: &[u8]) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let (j, e) = (tmp.path().join("json"), tmp.path().join("err"));
    std::fs::write(&j, json).unwrap();
    std::fs::write(&e, err).unwrap();
    String::from_utf8(report_body(p, &j, &e)).unwrap()
}

#[test]
fn body_without_heading_appends_usage_verbatim() {
    let p = Usage("## Token Usage\n| 1 |");
    assert_eq!(
        body(&p, b"## Summary\ndone\n\n", b""),
        "## Summary\ndone\n\n## Token Usage\n| 1 |"
    );
}

/// The awk branch: the table and a blank line go before EVERY matching line,
/// each table line newline-terminated.
#[test]
fn body_with_heading_inserts_usage_before_each_match() {
    let p = Usage("## Token Usage\n| 1 |");
    assert_eq!(
        body(
            &p,
            b"## Summary\nok\n## Suggested Commit Message\nfix\n## Suggested Commit Messages\nx",
            b""
        ),
        "## Summary\nok\n## Token Usage\n| 1 |\n\n## Suggested Commit Message\nfix\n## Token Usage\n| 1 |\n\n## Suggested Commit Messages\nx\n"
    );
}

#[test]
fn body_with_heading_and_empty_usage() {
    let p = Usage("");
    assert_eq!(
        body(&p, b"a\n## Suggested Commit Message\nm\n", b""),
        "a\n\n## Suggested Commit Message\nm\n"
    );
}

/// Empty text with a non-empty capture (either one) gives the WARNING
/// block, captures copied raw; the usage table follows a blank line.
#[test]
fn body_warning_block() {
    let warn = |out: &str, err: &str, usage: &str| {
        format!(
            "> [ai-task] WARNING: could not parse the runner's JSON output (no response text).\n> Raw stdout and stderr captures follow.\n\n_stdout:_\n```\n{out}```\n\n_stderr:_\n```\n{err}```\n\n{usage}"
        )
    };
    // The stub's text trims to empty; the stdout capture does not.
    assert_eq!(
        body(&Stub::default(), b"\n\n", b"boom"),
        warn("\n\n", "boom", "## Token Usage\n")
    );
    assert_eq!(body(&Usage("U\n"), b"", b"err\n"), warn("", "err\n", "U\n"));
}

#[test]
fn body_empty_text_and_captures_is_a_blank_line() {
    assert_eq!(body(&Usage("U\n"), b"", b""), "\n\nU\n");
}

/// The suggester prompt (`ai-task` l.317–363), its expansions substituted.
/// Raw source text otherwise: once they are replaced nothing bash would
/// expand or unescape is left.
fn ref_suggester(
    project: &str,
    task_name: &str,
    max: &str,
    targets: &str,
    task_text: &str,
    result_text: &str,
) -> String {
    let script = reference();
    let raw = between(&script, "ai_run \"SUGGESTER", "$(cat \"$RESULT_FILE\")\"");
    let raw = format!("SUGGESTER{raw}");
    let tokens = [
        ("$(cat \"$TASK_FILE\")", "\u{1}T"),
        ("$PROJECT", "\u{1}P"),
        ("$SUGGEST_MAX", "\u{1}M"),
        ("$TASK_NAME", "\u{1}N"),
        ("$targets", "\u{1}G"),
    ];
    let mut s = raw;
    for (from, to) in tokens {
        s = s.replace(from, to);
    }
    assert!(!s.contains(['$', '`', '\\', '"']), "{s}");
    assert!(
        s.ends_with("--- RESULT REPORT (what was done) ---\n"),
        "{s}"
    );
    format!(
        "{}{result_text}",
        s.replace("\u{1}T", task_text)
            .replace("\u{1}P", project)
            .replace("\u{1}M", max)
            .replace("\u{1}N", task_name)
            .replace("\u{1}G", targets)
    )
}

#[test]
fn suggester_prompt_matches_reference() {
    let dir = tempfile::tempdir().unwrap();
    let task = dir.path().join("t.md");
    let result = dir.path().join("r.md");
    std::fs::write(&task, "# t\n\n## Project\np\n\nDo it.\n\n\n").unwrap();
    std::fs::write(&result, "# t\n\n---\n\n**Finished:** now\n\n").unwrap();
    let targets = "- p (kind: same-project)\n- q (kind: mirror)";
    assert_eq!(
        ai_core::suggest::prompt("p", "t", "2", targets, &task, &result),
        ref_suggester(
            "p",
            "t",
            "2",
            targets,
            "# t\n\n## Project\np\n\nDo it.",
            "# t\n\n---\n\n**Finished:** now"
        )
    );
}
