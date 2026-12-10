//! `brief::prompt`: the decomposition and repair prompts against the
//! reference text of `ai-brief` (l.440–561, l.660–677).
//!
//! The expected texts are read out of `reference/ai-utils/ai-brief` and
//! given bash's double-quote semantics here (quote removal, `\$`, the
//! interpolations), so these tests run without bash.

mod support;

use ai_core::brief::prompt::{decomposition_prompt, repair_prompt, work_prompt};
use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};

const TODAY: &str = "2026-12-06";
const RUNNER: &str = "alpha";

/// `ai-brief`, with the example-name substitution (`bashref::ai_brief_source`).
fn reference() -> String {
    support::bashref::ai_brief_source()
}

/// The text between `start` (excluded) and the first `end` after it.
fn between<'a>(s: &'a str, start: &str, end: &str) -> &'a str {
    let from = s.find(start).unwrap_or_else(|| panic!("{start:?}")) + start.len();
    let len = s[from..].find(end).unwrap_or_else(|| panic!("{end:?}"));
    &s[from..from + len]
}

/// The word `"…"` as bash reads it: every bare `"` closes or reopens the
/// quoting and is removed. The unquoted stretches must hold nothing bash
/// would expand or split (checked here), so only `\$` is left to apply.
fn dequote(src: &str) -> String {
    for (i, seg) in src.split('"').enumerate() {
        if i % 2 == 1 {
            assert!(
                !seg.contains(|c: char| c.is_whitespace() || "$`\\~*?".contains(c)),
                "unquoted stretch {seg:?}"
            );
        }
    }
    src.replace('"', "")
}

/// `PREAMBLE="…"` (l.440–530) rendered: the four interpolations, then
/// `\$` and quote removal.
fn ref_preamble(projects: &Path, archive: &str) -> String {
    let raw = between(&reference(), "    PREAMBLE=\"", "\"\n").to_owned();
    assert!(raw.starts_with("BRIEF DECOMPOSITION MODE:"), "{raw}");
    let raw = raw
        .replace("${TODAY}", TODAY)
        .replace("${BRIEF_ARCHIVE}", archive)
        .replace("${STAMP_RUNNER}", RUNNER)
        .replace("$PROJECTS_DIR", &projects.to_string_lossy());
    let out = dequote(&raw).replace("\\$", "$");
    assert!(!out.contains(['`', '"', '\\']), "{out}");
    assert!(
        !out.replace("($x =", "").contains('$'),
        "an interpolation is left: {out}"
    );
    out
}

/// The PROJECT CONTEXT paragraph (l.536) for `project`.
fn ref_project_context(projects: &Path, project: &str) -> String {
    let raw = between(&reference(), "PREAMBLE=\"$PREAMBLE\n\n", "\"\n").to_owned();
    assert!(raw.starts_with("PROJECT CONTEXT:"), "{raw}");
    raw.replace("$PROJECTS_DIR", &projects.to_string_lossy())
        .replace("${PROJECT}", project)
}

/// The WORKTREE PROJECT paragraph (l.554): no expansion in it.
fn ref_worktree() -> String {
    let raw = format!(
        "WORKTREE PROJECT:{}",
        between(&reference(), "\n\nWORKTREE PROJECT:", "\"\n")
    );
    assert!(!raw.contains(['$', '`', '\\', '"']), "{raw}");
    raw
}

struct Env {
    _tmp: tempfile::TempDir,
    ctx: Ctx,
    brief: PathBuf,
    wd: PathBuf,
}

impl Env {
    fn projects(&self) -> PathBuf {
        self.ctx.tree.projects()
    }
    fn archive(&self) -> String {
        format!("{}/b.md", self.ctx.tree.briefs_done().to_string_lossy())
    }
    fn preamble(&self) -> String {
        ref_preamble(&self.projects(), &self.archive())
    }
    fn render(&self) -> (ai_core::brief::prompt::DecompositionPrompt, String) {
        let text = std::fs::read(&self.brief).unwrap();
        let mut err = Vec::new();
        let p = decomposition_prompt(&self.ctx, &self.brief, &text, TODAY, RUNNER, &mut err);
        (p, String::from_utf8(err).unwrap())
    }
}

/// A tree with the given project files (`@WD@` is `<tmp>/wd`, created) and
/// the brief `run/b.md`.
fn env(brief: &str, projects: &[(&str, &str)]) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("tasks");
    let wd = tmp.path().join("wd");
    std::fs::create_dir_all(root.join("projects")).unwrap();
    std::fs::create_dir_all(root.join("run")).unwrap();
    std::fs::create_dir_all(&wd).unwrap();
    for (name, body) in projects {
        std::fs::write(
            root.join(format!("projects/{name}.md")),
            body.replace("@WD@", &wd.to_string_lossy()),
        )
        .unwrap();
    }
    let file = root.join("run/b.md");
    std::fs::write(&file, brief).unwrap();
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
        brief: file,
        wd,
    }
}

const PROJECT_P: &str = "# p\n\n## Working Directory\n@WD@\n";

/// The one departure from bash's text: the grep example names no real event
/// (`support::bashref::ai_brief_source`).
#[test]
fn preamble_example_names_no_real_event() {
    let (p, _) = env("# B\n", &[]).render();
    let n = p.preamble.matches(" Christmas Party").count();
    assert_eq!(n, 1, "{}", p.preamble);
    assert_eq!(p.preamble.matches("'Acme Christmas Party'").count(), n);
}

#[test]
fn preamble_is_reference_text() {
    let e = env("# B\n\nDo it.\n", &[]);
    let (p, err) = e.render();
    assert_eq!(p.preamble, e.preamble());
    assert_eq!(p.workdir, None);
    assert_eq!(err, "");
    assert!(!p.preamble.contains(['`', '"']));
    // The two spots the quoting touches.
    assert!(p.preamble.contains("grep -E ^[+-] | grep -v ^[+-][+-] |"));
    assert!(p.preamble.contains("'if ($x = helperName('"));
    // Interpolated where bash puts them.
    assert!(p.preamble.contains(&format!(
        "===TASK_FILE_BEGIN: {TODAY}_SLUG.md===\n## Project\n{{alias}}\n\n## Brief\n{}\n",
        e.archive()
    )));
    assert!(p.preamble.contains(&format!(
        "Read {}/{{alias}}.md",
        e.projects().to_string_lossy()
    )));
    assert!(p.preamble.contains(&format!("## Runner {RUNNER} on every")));
}

#[test]
fn archive_is_basename_without_md() {
    let e = env("# B\n", &[]);
    let brief = e.brief.with_file_name("my brief.md");
    std::fs::write(&brief, "# B\n").unwrap();
    let p = decomposition_prompt(&e.ctx, &brief, b"# B\n", TODAY, RUNNER, &mut Vec::new());
    let archive = format!("{}/my brief.md", e.ctx.tree.briefs_done().to_string_lossy());
    assert!(p.preamble.contains(&format!("## Brief\n{archive}\n")));
    // `basename .md .md` keeps the name.
    let p = decomposition_prompt(
        &e.ctx,
        &e.brief.with_file_name(".md"),
        b"# B\n",
        TODAY,
        RUNNER,
        &mut Vec::new(),
    );
    let archive = format!("{}/.md.md", e.ctx.tree.briefs_done().to_string_lossy());
    assert!(p.preamble.contains(&format!("## Brief\n{archive}\n")));
}

#[test]
fn values_are_not_expanded_again() {
    let e = env("# B\n", &[]);
    let p = decomposition_prompt(
        &e.ctx,
        &e.brief,
        b"# B\n",
        "${TODAY}",
        "$PROJECTS_DIR",
        &mut Vec::new(),
    );
    assert!(
        p.preamble
            .contains("===TASK_FILE_BEGIN: ${TODAY}_SLUG.md===")
    );
    assert!(p.preamble.contains("named '$PROJECTS_DIR'."));
}

#[test]
fn project_context_paragraph() {
    let e = env("# B\n\n## Project\np\n", &[("p", PROJECT_P)]);
    let (p, err) = e.render();
    assert_eq!(
        p.preamble,
        format!(
            "{}\n\n{}",
            e.preamble(),
            ref_project_context(&e.projects(), "p")
        )
    );
    assert_eq!(p.workdir, Some(e.wd.clone()));
    assert_eq!(err, "");
}

#[test]
fn project_context_without_working_directory() {
    let e = env(
        "# B\n\n## Project\np\n",
        &[("p", "# p\n\n## Working Directory\n/nonexistent/aiu/wd\n")],
    );
    let (p, _) = e.render();
    assert!(
        p.preamble
            .ends_with(&ref_project_context(&e.projects(), "p"))
    );
    assert_eq!(p.workdir, None);
}

#[test]
fn worktree_paragraph_for_alias() {
    let iso = "# iso\n\n## Working Directory\n@WD@\n\n## Isolation\nworktree\n\n## Aliases\n- iso-alias\n";
    // Through an alias: no projects/iso-alias.md, so no context, no workdir.
    let e = env("# B\n\n## Project\niso-alias\n", &[("iso", iso)]);
    let (p, err) = e.render();
    assert_eq!(
        p.preamble,
        format!("{}\n\n{}", e.preamble(), ref_worktree())
    );
    assert_eq!(p.workdir, None);
    assert_eq!(err, "");
    // Named directly: context, then the paragraph.
    let e = env("# B\n\n## Project\niso\n", &[("iso", iso)]);
    let (p, _) = e.render();
    assert_eq!(
        p.preamble,
        format!(
            "{}\n\n{}\n\n{}",
            e.preamble(),
            ref_project_context(&e.projects(), "iso"),
            ref_worktree()
        )
    );
    assert_eq!(p.workdir, Some(e.wd.clone()));
}

#[test]
fn unknown_isolation_has_no_paragraph() {
    let e = env(
        "# B\n\n## Project\np\n",
        &[(
            "p",
            "# p\n\n## Working Directory\n@WD@\n\n## Isolation\nsideways\n",
        )],
    );
    let (p, err) = e.render();
    assert_eq!(
        p.preamble,
        format!(
            "{}\n\n{}",
            e.preamble(),
            ref_project_context(&e.projects(), "p")
        )
    );
    // `2>/dev/null`: the refusal is not printed.
    assert_eq!(err, "");
}

#[test]
fn instructions_joined() {
    let e = env(
        "# B\n\n## Project\np\n",
        &[(
            "p",
            "# p\n\n## Working Directory\n@WD@\n\n## Instructions\nrules.md\n",
        )],
    );
    std::fs::write(e.projects().join("rules.md"), "be careful\n\n\n").unwrap();
    let (p, err) = e.render();
    let rules = e.projects().join("rules.md");
    assert_eq!(
        p.preamble,
        format!(
            "{}\n\n{}\n\n\n--- BEGIN PROJECT INSTRUCTIONS ---\nSource: {}\n\nbe careful\n\n--- END PROJECT INSTRUCTIONS ---",
            e.preamble(),
            ref_project_context(&e.projects(), "p"),
            rules.display()
        )
    );
    assert_eq!(err, "");
}

#[test]
fn unreadable_instructions_warn_on_err() {
    let e = env(
        "# B\n\n## Project\np\n",
        &[("p", "# p\n\n## Instructions\n/nonexistent/aiu/rules.md\n")],
    );
    let (p, err) = e.render();
    assert!(
        p.preamble.contains("Source: /nonexistent/aiu/rules.md"),
        "{}",
        p.preamble
    );
    assert!(err.contains("/nonexistent/aiu/rules.md"), "{err}");
}

#[test]
fn missing_project_file_has_no_context_and_no_workdir() {
    let e = env("# B\n\n## Project\nnope\n", &[("p", PROJECT_P)]);
    let (p, err) = e.render();
    assert_eq!(p.preamble, e.preamble());
    assert_eq!(p.workdir, None);
    assert_eq!(err, "");
}

#[test]
fn work_prompt_layout() {
    // `$(cat …)`: verbatim, every trailing newline stripped, a `\r` kept.
    let brief = b"# B\n\n$HOME `cmd` \"q\" \\ x\r\n\n\n\n";
    assert_eq!(
        work_prompt("PRE", brief),
        "PRE\n\n# B\n\n$HOME `cmd` \"q\" \\ x\r"
    );
    assert_eq!(work_prompt("PRE", b"no newline"), "PRE\n\nno newline");
    assert_eq!(work_prompt("PRE", b""), "PRE\n\n");
    // NUL bytes are dropped, as `$(...)` drops them.
    assert_eq!(work_prompt("PRE", b"a\0b\n"), "PRE\n\nab");
}

/// `RunRequest.prompt` is a `String`: bytes that are not UTF-8 are replaced
/// (the 1b-2 lossy-prompt departure; bash passes the bytes through).
#[test]
fn non_utf8_brief_is_converted_lossily() {
    assert_eq!(work_prompt("PRE", b"caf\xe9\n"), "PRE\n\ncaf\u{fffd}");
}

#[test]
fn repair_prompt_layout() {
    let src = reference();
    let pass = format!(
        "REPAIR PASS:{}",
        between(
            &src,
            "$(cat \"$BRIEF_FILE\")\n\nREPAIR PASS:",
            "${CRITERIA_ISSUES}"
        )
    );
    assert!(!pass.contains(['$', '`', '\\', '"']), "{pass}");
    assert!(pass.ends_with("\n\nVALIDATION FINDINGS:\n"), "{pass}");
    let tail = between(&src, "${CRITERIA_ISSUES}", "${ORIGINAL_DRAFT}\"");
    assert_eq!(tail, "\n\nDRAFT:\n");

    let got = repair_prompt(
        "PRE",
        b"# B\nbody\n\n",
        "- issue one\n- issue two",
        "draft\ntext",
    );
    assert_eq!(
        got,
        format!(
            "PRE\n\nSOURCE BRIEF:\n# B\nbody\n\n{pass}- issue one\n- issue two\n\nDRAFT:\ndraft\ntext"
        )
    );
    // The fixed lines, in order.
    let at = |s: &str| got.find(s).unwrap_or_else(|| panic!("{s:?}"));
    let order = [
        "SOURCE BRIEF:\n",
        "REPAIR PASS: The draft below failed deterministic criteria validation.\n",
        "Return the FULL corrected batch",
        "result. Do not demand a clean Git diff or use historical fingerprints as targets.\n",
        "\n\nVALIDATION FINDINGS:\n",
        "\n\nDRAFT:\n",
    ];
    let pos: Vec<usize> = order.iter().map(|s| at(s)).collect();
    assert!(pos.windows(2).all(|w| w[0] < w[1]), "{pos:?}");
}
