//! The runner stamp, the task-file extraction and the dependency-graph check
//! of `ai-brief` (`stamp_runner_section`, the extraction awk, and lib.sh's
//! `strip_depends_on_section` / `repair_brief_task_graph`).

use ai_core::brief::extract::extract_task_files;
use ai_core::brief::graph::{repair_brief_task_graph, strip_depends_on_section};
use ai_core::brief::stamp::{
    resolve_invocation_runner, resolve_stamp_runner, stamp_runner_section,
};
use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::fs;
use std::path::Path;

fn stamped(body: &str, runner: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("t.md");
    fs::write(&f, body).unwrap();
    stamp_runner_section(&f, runner).unwrap();
    fs::read_to_string(&f).unwrap()
}

#[test]
fn stamp_after_project_block() {
    assert_eq!(
        stamped("# T\n## Project\ndemo\n\n## Tasks\n1. x\n", "r1"),
        "# T\n## Project\ndemo\n\n## Runner\nr1\n\n## Tasks\n1. x\n"
    );
}

#[test]
fn stamp_project_last_section() {
    // No final newline: awk adds it; the END branch has no trailing blank.
    assert_eq!(
        stamped("# T\n## Project\ndemo", "r1"),
        "# T\n## Project\ndemo\n\n## Runner\nr1\n"
    );
}

#[test]
fn stamp_no_project_goes_on_top() {
    assert_eq!(
        stamped("# T\n## Tasks\n1. x", "r1"),
        "## Runner\nr1\n\n# T\n## Tasks\n1. x\n"
    );
    assert_eq!(stamped("", "r1"), "## Runner\nr1\n\n");
    // `## Projects` is not a `## Project` heading.
    assert_eq!(
        stamped("## Projects\nx\n", "r1"),
        "## Runner\nr1\n\n## Projects\nx\n"
    );
}

#[test]
fn stamp_replaces_model_runner() {
    assert_eq!(
        stamped(
            "## Runner\nold\n\n## Project\ndemo\n## Runner \t\nother\n## Tasks\n1. x\n",
            "r1"
        ),
        "## Project\ndemo\n## Runner\nr1\n\n## Tasks\n1. x\n"
    );
    // `## Runners` is no `## Runner` heading here, `## Runner\r` is.
    assert_eq!(
        stamped("## Runners\nkeep\n## Runner\r\ngone\n## Project\nd\n", "r1"),
        "## Runners\nkeep\n## Project\nd\n\n## Runner\nr1\n"
    );
    // A second `## Project` heading ends the first block.
    assert_eq!(
        stamped("## Project\na\n## Project\nb\n", "r1"),
        "## Project\na\n## Runner\nr1\n\n## Project\nb\n"
    );
    // Not a regular file: an error, nothing created.
    let dir = tempfile::tempdir().unwrap();
    assert!(stamp_runner_section(dir.path(), "r1").is_err());
    assert!(stamp_runner_section(&dir.path().join("missing.md"), "r1").is_err());
    assert!(!dir.path().join("missing.md").exists());
}

fn ctx(root: &Path, config: &str) -> Ctx {
    Ctx {
        tree: Tree::new(root),
        cfg: Config::parse(config, root),
        providers_dir: None,
        cli_path: None,
        home: root.to_path_buf(),
    }
}

#[test]
fn stamp_resolution_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let with_section = root.join("a.md");
    fs::write(&with_section, "## Runner\n  BriefR extra\n").unwrap();
    let without = root.join("b.md");
    fs::write(&without, "## Project\nx\n").unwrap();
    let missing = root.join("none.md");
    let def = ctx(root, "default_runner=DefR\n");
    let none = ctx(root, "");
    let s = |c: &Ctx, b: &Path, f: Option<&str>| resolve_stamp_runner(c, b, f);

    assert_eq!(
        s(&def, &with_section, Some("flag")).as_deref(),
        Some("briefr")
    );
    assert_eq!(s(&def, &without, Some(" Fl Ag\t")).as_deref(), Some("flag"));
    assert_eq!(s(&def, &without, None).as_deref(), Some("defr"));
    assert_eq!(s(&def, &missing, Some("")).as_deref(), Some("defr"));
    assert_eq!(s(&none, &missing, None), None);
    assert_eq!(s(&none, &without, Some("")), None);
    // A whitespace-only flag is set: it stops the fallthrough, then
    // normalises to nothing.
    assert_eq!(s(&def, &without, Some(" \t")), None);

    let i = |c: &Ctx, f: Option<&str>| resolve_invocation_runner(c, f);
    assert_eq!(i(&def, Some("FL ag")).as_deref(), Some("flag"));
    assert_eq!(i(&def, None).as_deref(), Some("defr"));
    assert_eq!(i(&def, Some("")).as_deref(), Some("defr"));
    assert_eq!(i(&def, Some("  ")), None);
    assert_eq!(i(&none, None), None);
}

fn listing(dir: &Path) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let body = fs::read(e.path())
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_else(|_| "<dir>".into());
            (e.file_name().to_string_lossy().into_owned(), body)
        })
        .collect();
    v.sort();
    v
}

#[test]
fn extract_strips_paths() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("backlog-for-review");
    fs::create_dir(&dir).unwrap();
    let text = "intro\n\
===TASK_FILE_BEGIN: ../../inbox/a.md===\nfirst\n===TASK_FILE_END===\n\
===TASK_FILE_BEGIN: /x/a.md===  \nsecond\nline\n===TASK_FILE_END=== trailing\n\
===TASK_FILE_BEGIN: a b.md===\nspaced\n===TASK_FILE_END===\n\
===TASK_FILE_BEGIN: x===\n\nlead blank\n===TASK_FILE_END===\n\
===TASK_FILE_BEGIN: ===\nempty\n===TASK_FILE_END===\n\
===TASK_FILE_BEGIN: .md===\ndot\n===TASK_FILE_END===\n\
===TASK_FILE_BEGIN: sub/===\nslash\n===TASK_FILE_END===\n\
===TASK_FILE_BEGIN: é.md===\nmb\n===TASK_FILE_END===\n\
outro";
    let manifest = extract_task_files(text.as_bytes(), &dir).unwrap();
    assert_eq!(
        manifest,
        ["a.md", "a.md", "a-b.md", "x.md", "--.md"].map(String::from)
    );
    assert_eq!(
        listing(&dir),
        [
            ("--.md", "mb\n"),
            ("a-b.md", "spaced\n"),
            ("a.md", "second\nline\n"),
            ("x.md", "lead blank\n"),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );
    assert_eq!(
        listing(root.path()).len(),
        1,
        "nothing outside the directory"
    );
    assert!(!root.path().join("inbox").exists());

    // An unwritable target (a directory of that name) is an error; the files
    // before it are written.
    fs::create_dir(dir.join("z.md")).unwrap();
    let t = "===TASK_FILE_BEGIN: y.md===\ny\n===TASK_FILE_END===\n===TASK_FILE_BEGIN: z.md===\nz\n===TASK_FILE_END===";
    assert!(extract_task_files(t.as_bytes(), &dir).is_err());
    assert_eq!(fs::read_to_string(dir.join("y.md")).unwrap(), "y\n");
}

#[test]
fn extract_buffer_numeric_zero_quirk() {
    // gawk: a buffer holding one body line that reads as numeric zero is
    // false, so the next line replaces it.
    let dir = tempfile::tempdir().unwrap();
    let t = "===TASK_FILE_BEGIN: a.md===\n0\nx\n===TASK_FILE_END===\n\
===TASK_FILE_BEGIN: b.md===\n 1e-400 \nx\n===TASK_FILE_END===\n\
===TASK_FILE_BEGIN: c.md===\n0x0\nx\n===TASK_FILE_END===\n\
===TASK_FILE_BEGIN: d.md===\nx\n0\n0\n===TASK_FILE_END===";
    extract_task_files(t.as_bytes(), dir.path()).unwrap();
    let r = |n: &str| fs::read_to_string(dir.path().join(n)).unwrap();
    assert_eq!(r("a.md"), "x\n");
    assert_eq!(r("b.md"), "x\n");
    assert_eq!(r("c.md"), "0x0\nx\n");
    assert_eq!(r("d.md"), "x\n0\n0\n");
}

struct Batch {
    _root: tempfile::TempDir,
    dir: std::path::PathBuf,
    manifest: Vec<String>,
}

fn batch(files: &[(&str, &str)]) -> Batch {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("b");
    fs::create_dir(&dir).unwrap();
    for (name, body) in files {
        fs::write(dir.join(name), body).unwrap();
    }
    Batch {
        manifest: files.iter().map(|(n, _)| n.to_string()).collect(),
        dir,
        _root: root,
    }
}

fn task(dep: Option<&str>) -> String {
    match dep {
        Some(d) => format!("## Project\nx\n## Depends-on\n{d}\n## Tasks\n1. y\n"),
        None => "## Project\nx\n## Tasks\n1. y\n".into(),
    }
}

#[test]
fn graph_dangling_is_stripped() {
    let b = batch(&[
        ("2026-12-07_a.md", &task(None)),
        ("2026-12-07_b.md", &task(Some("ghost"))),
    ]);
    let r = repair_brief_task_graph(&b.manifest, &b.dir);
    assert!(r.ok);
    assert_eq!(
        String::from_utf8(r.notes).unwrap(),
        "stripped dangling Depends-on 'ghost' from 2026-12-07_b.md (slug was not emitted)\n\
repaired 1 dangling Depends-on; 2 root task(s) remain\n"
    );
    assert_eq!(
        fs::read_to_string(b.dir.join("2026-12-07_b.md")).unwrap(),
        "## Project\nx\n## Tasks\n1. y\n"
    );
}

#[test]
fn graph_no_root_fails() {
    let b = batch(&[("a.md", &task(Some("a")))]);
    let r = repair_brief_task_graph(&b.manifest, &b.dir);
    assert!(!r.ok);
    assert_eq!(
        String::from_utf8(r.notes).unwrap(),
        "invalid graph: every task has ## Depends-on (no root that can run first)\n"
    );
}

#[test]
fn graph_cycle_fails() {
    let b = batch(&[
        ("r.md", &task(None)),
        ("a.md", &task(Some("b"))),
        ("b.md", &task(Some("a"))),
    ]);
    let r = repair_brief_task_graph(&b.manifest, &b.dir);
    assert!(!r.ok);
    assert_eq!(
        String::from_utf8(r.notes).unwrap(),
        "invalid graph: dependency cycle involving 'a'\n"
    );
    // A missing directory: 1, nothing printed.
    let r = repair_brief_task_graph(&b.manifest, &b.dir.join("nope"));
    assert!(!r.ok && r.notes.is_empty());
}

#[test]
fn graph_full_name_dep_counts() {
    let b = batch(&[
        ("2026-12-07_a.md", &task(None)),
        ("2026-12-07_b.md", &task(Some("2026-12-07_a"))),
        ("2026-12-07_c.md", &task(Some("b"))),
    ]);
    let r = repair_brief_task_graph(&b.manifest, &b.dir);
    assert!(r.ok);
    assert!(r.notes.is_empty());
}

#[test]
fn graph_dep_with_md_suffix() {
    let b = batch(&[
        ("2026-12-07_a.md", &task(None)),
        ("2026-12-07_b.md", &task(Some("2026-12-07_a.md"))),
        ("2026-12-07_c.md", &task(Some("ghost.md"))),
    ]);
    let r = repair_brief_task_graph(&b.manifest, &b.dir);
    assert!(r.ok);
    assert_eq!(
        String::from_utf8(r.notes).unwrap(),
        "stripped dangling Depends-on 'ghost' from 2026-12-07_c.md (slug was not emitted)\n\
repaired 1 dangling Depends-on; 2 root task(s) remain\n"
    );
    // The repeated root counts twice.
    let mut m = b.manifest.clone();
    m.push("2026-12-07_a.md".into());
    let r = repair_brief_task_graph(&m, &b.dir);
    assert!(r.ok);
    assert!(r.notes.is_empty());
}

#[test]
fn strip_depends_on_keeps_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("t.md");
    fs::write(
        &f,
        "## Depends-on\na\n## Depends-only\nb\n### x\n## Tasks\n1",
    )
    .unwrap();
    strip_depends_on_section(&f).unwrap();
    assert_eq!(
        fs::read_to_string(&f).unwrap(),
        "## Depends-only\nb\n### x\n## Tasks\n1\n"
    );
    assert!(strip_depends_on_section(dir.path()).is_err());
}

#[test]
fn graph_empty_slug_is_fatal() {
    let b = batch(&[
        ("2026-12-07_a.md", &task(None)),
        ("2026-12-07_.md", &task(None)),
        ("2026-12-07_b.md", &task(Some("ghost"))),
    ]);
    let r = repair_brief_task_graph(&b.manifest, &b.dir);
    assert!(r.fatal && !r.ok && r.notes.is_empty());
    // Nothing stripped: bash dies in the first pass.
    assert_eq!(
        fs::read_to_string(b.dir.join("2026-12-07_b.md")).unwrap(),
        task(Some("ghost"))
    );
}
