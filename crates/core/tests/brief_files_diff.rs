//! The runner stamp, the extraction and the graph check == bash's: each case
//! run by bash (`stamp_runner_section` extracted from `ai-brief`; the
//! extraction statement, l.730–762 of `ai-brief`, sourced verbatim; lib.sh's
//! `repair_brief_task_graph`) and by Rust on copies of the same files.
#[macro_use]
mod support;

use ai_core::brief::extract::extract_task_files;
use ai_core::brief::graph::repair_brief_task_graph;
use ai_core::brief::stamp::stamp_runner_section;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use support::brief::bash_fn;
use support::launcher::Fixture;

/// Every file under `dir` (relative path → bytes; a directory → `<dir>`).
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                out.insert(rel, b"<dir>".to_vec());
                walk(base, &p, out);
            } else {
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn sq(p: &Path) -> String {
    format!("'{}'", p.display())
}

// ── stamp ────────────────────────────────────────────────────────────────

fn stamp_cases() -> Vec<(&'static str, Option<&'static str>, &'static str)> {
    vec![
        (
            "project-no-final-newline",
            Some("# T\n## Project\ndemo"),
            "r1",
        ),
        (
            "project-no-value",
            Some("# T\n## Project\n## Tasks\n1. x\n"),
            "r1",
        ),
        (
            "two-projects",
            Some("## Project\na\n\n## Project\nb\n## Tasks\n"),
            "r1",
        ),
        (
            "runner-twice",
            Some("## Runner\nx\n## Project\nd\n## Runner\ny\nz\n## Tasks\n1\n"),
            "r2",
        ),
        (
            "runner-in-project-block",
            Some("## Project\nd\n## Runner\nm\n\n## Tasks\n1\n"),
            "r1",
        ),
        (
            "runner-to-eof",
            Some("## Project\nd\n\n## Runner\nm\nmore\n"),
            "r1",
        ),
        ("no-project", Some("# Title\n## Tasks\n1. a\n"), "r1"),
        ("empty-file", Some(""), "r1"),
        (
            "crlf",
            Some("## Project\r\nd\r\n## Runner\r\nm\r\n## Tasks\r\n1\r\n"),
            "r1",
        ),
        (
            "runners-heading",
            Some("## Runners\nkeep\n## Project\nd\n"),
            "r1",
        ),
        ("project-colon", Some("## Project: demo\n## Tasks\n"), "r1"),
        (
            "project-space-value",
            Some("## Project demo\n## Tasks\n"),
            "r1",
        ),
        ("project-tab", Some("## Project\tdemo\n## Tasks\n"), "r1"),
        (
            "not-headings",
            Some("##Runner\nx\n### Runner\ny\n## Project\nd\n###\n"),
            "r1",
        ),
        ("project-last-blanks", Some("## Project\nd\n\n\n"), "r1"),
        (
            "multibyte",
            Some("## Project\nd\u{e9}\n## T\u{e2}ches\n"),
            "r1",
        ),
        ("runner-heading-only", Some("## Runner"), "r1"),
        ("directory", None, "r1"),
    ]
}

#[test]
fn stamp_matches_bash() {
    bashref_test!();
    let fx = Fixture::new();
    let bdir = fx.root().join("stamp-bash");
    let rdir = fx.root().join("stamp-rust");
    let cases = stamp_cases();
    assert!(cases.len() >= 12);
    let mut script = String::new();
    for (i, (_, body, runner)) in cases.iter().enumerate() {
        for d in [&bdir, &rdir] {
            let p = d.join(format!("t{i}.md"));
            fs::create_dir_all(d).unwrap();
            match body {
                Some(b) => fs::write(&p, b).unwrap(),
                None => fs::create_dir(&p).unwrap(),
            }
        }
        script.push_str(&format!(
            "rc=0; stamp_runner_section {} '{runner}' || rc=$?; echo \"{i} $rc\"\n",
            sq(&bdir.join(format!("t{i}.md")))
        ));
    }
    script.push_str(&format!(
        "rc=0; stamp_runner_section {} r1 || rc=$?; echo \"missing $rc\"\n",
        sq(&bdir.join("missing.md"))
    ));
    let out = bash_fn(&fx, "stamp_runner_section", &script);
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert!(out.status.success(), "bash status {:?}", out.status);

    let mut rust = String::new();
    for (i, (_, _, runner)) in cases.iter().enumerate() {
        let rc = match stamp_runner_section(&rdir.join(format!("t{i}.md")), runner) {
            Ok(()) => 0,
            Err(_) => 1,
        };
        rust.push_str(&format!("{i} {rc}\n"));
    }
    let rc = stamp_runner_section(&rdir.join("missing.md"), "r1").map_or(1, |_| 0);
    rust.push_str(&format!("missing {rc}\n"));
    assert_eq!(rust, String::from_utf8_lossy(&out.stdout));
    let (b, r) = (snapshot(&bdir), snapshot(&rdir));
    for (i, (name, _, _)) in cases.iter().enumerate() {
        let k = format!("t{i}.md");
        assert_eq!(
            String::from_utf8_lossy(&r[&k]),
            String::from_utf8_lossy(&b[&k]),
            "{name}"
        );
    }
    assert_eq!(r, b);
}

// ── extraction ───────────────────────────────────────────────────────────

struct Draft {
    name: &'static str,
    text: Vec<u8>,
    /// Files already in the directory.
    pre: &'static [(&'static str, Option<&'static str>)],
    /// bash's printed N (None: the awk fails).
    n: Option<usize>,
}

fn blk(name: &str, body: &str) -> String {
    format!("===TASK_FILE_BEGIN: {name}===\n{body}\n===TASK_FILE_END===\n")
}

fn draft(
    name: &'static str,
    text: impl Into<String>,
    pre: &'static [(&'static str, Option<&'static str>)],
    n: Option<usize>,
) -> Draft {
    let mut text: String = text.into();
    // `$RESULT_TEXT` is a `$(…)`: no trailing newline.
    while text.ends_with('\n') {
        text.pop();
    }
    Draft {
        name,
        text: text.into_bytes(),
        pre,
        n,
    }
}

fn drafts() -> Vec<Draft> {
    let a = blk("2026-12-07_a.md", "## Project\nd\n## Tasks\n1. x");
    vec![
        // Hostile names (Review Focus, line one).
        draft(
            "dotdot-inbox",
            blk("../../inbox/x.md", "body"),
            &[],
            Some(1),
        ),
        draft("absolute", blk("/abs/dir/x.md", "body"), &[], Some(1)),
        draft("spaces", blk("a name with spaces.md", "body"), &[], Some(1)),
        draft(
            "multibyte",
            blk("t\u{e2}che-\u{e9}t\u{e9}.md", "b"),
            &[],
            Some(1),
        ),
        draft("empty-name", blk("", "body"), &[], Some(0)),
        draft("dot-md", blk(".md", "body"), &[], Some(0)),
        draft("slash-only", blk("dir/", "body"), &[], Some(0)),
        draft("no-suffix", blk("plain", "body"), &[], Some(1)),
        draft(
            "pre-existing",
            blk("x.md", "new"),
            &[
                ("x.md", Some("old\nlonger old\n")),
                ("other.md", Some("keep")),
            ],
            Some(1),
        ),
        draft(
            "same-twice",
            format!("{}{}", blk("x.md", "one\ntwo"), blk("x.md", "three")),
            &[],
            Some(2),
        ),
        draft(
            "dir-target",
            format!("{a}{}", blk("x.md", "b")),
            &[("x.md", None)],
            None,
        ),
        // Odd shapes (Review Focus, line two).
        draft(
            "crlf",
            "===TASK_FILE_BEGIN: a.md===\r\n## Project\r\nd\r\n===TASK_FILE_END===\r\n\
             ===TASK_FILE_BEGIN: b.md===\n## Project\r\nd\r\n===TASK_FILE_END===\r\n",
            &[],
            Some(2),
        ),
        draft(
            "text-around",
            format!("Here you go.\n\n{a}\nThat is all.\n"),
            &[],
            Some(1),
        ),
        draft(
            "no-end",
            format!("{a}===TASK_FILE_BEGIN: b.md===\nlost\n"),
            &[],
            Some(1),
        ),
        draft(
            "end-trailing-text",
            "===TASK_FILE_BEGIN: a.md===\nx\n===TASK_FILE_END===  and more\n",
            &[],
            Some(1),
        ),
        draft(
            "begin-trailing-spaces",
            "===TASK_FILE_BEGIN: a.md===  \t \nx\n===TASK_FILE_END===",
            &[],
            Some(1),
        ),
        draft(
            "model-runner",
            blk("a.md", "## Project\nd\n## Runner\nother\n## Tasks\n1"),
            &[],
            Some(1),
        ),
        draft(
            "begin-inside-block",
            "===TASK_FILE_BEGIN: a.md===\nlost\n===TASK_FILE_BEGIN: b.md===\nkept\n===TASK_FILE_END===",
            &[],
            Some(1),
        ),
        draft(
            "bad-begin-inside-block",
            "===TASK_FILE_BEGIN: a.md===\nlost\n===TASK_FILE_BEGIN: ===\nx\n===TASK_FILE_END===",
            &[],
            Some(0),
        ),
        draft("no-blocks", "Sorry, I cannot do that.", &[], Some(0)),
        draft("empty-text", "", &[], Some(0)),
        draft(
            "empty-block",
            "===TASK_FILE_BEGIN: e.md===\n===TASK_FILE_END===",
            &[],
            Some(1),
        ),
        draft(
            "equals-in-name",
            "===TASK_FILE_BEGIN: a=b=====\nx\n===TASK_FILE_END===",
            &[],
            Some(1),
        ),
        draft(
            "begin-no-space",
            "===TASK_FILE_BEGIN:a.md===\nx\n===TASK_FILE_END===",
            &[],
            Some(0),
        ),
        draft(
            "indented-markers",
            "  ===TASK_FILE_BEGIN: a.md===\nx\n===TASK_FILE_END===",
            &[],
            Some(0),
        ),
        // The gawk buffer: a single line that reads as numeric zero is false.
        draft(
            "buffer-zero-lines",
            [
                "0", " 0 ", "0\r", "-0", "+0.0", ".0", "0.", "0e5", "00", "1e-400", "-.0e1", "\t0",
                "0E+1",
            ]
            .iter()
            .enumerate()
            .map(|(i, z)| blk(&format!("z{i}.md"), &format!("{z}\nnext\n0")))
            .collect::<String>(),
            &[],
            Some(13),
        ),
        draft(
            "buffer-nonzero-lines",
            [
                "0x0", " ", "+nan", "-nan", "0 0", "0e", "+inf", "-", ".", "1", "1e400", "abc",
            ]
            .iter()
            .enumerate()
            .map(|(i, z)| blk(&format!("n{i}.md"), &format!("{z}\nnext")))
            .collect::<String>(),
            &[],
            Some(12),
        ),
        draft(
            "leading-blank-lines",
            blk("a.md", "\n\n## Project\n\nd\n"),
            &[],
            Some(1),
        ),
    ]
}

#[test]
fn extract_matches_bash() {
    bashref_test!();
    let fx = Fixture::new();
    let cases = drafts();
    assert!(cases.len() >= 15);
    let work = fx.root().join("extract");
    let mut script = String::from(
        r#"stmt="$PWD/extract/stmt.sh"
sed -n '730,762p' "$HOME/app/ai-brief" > "$stmt"
case "$(head -1 "$stmt")" in
  '    N_FILES=$(awk -v dir="$BACKLOG_REVIEW_DIR" -v manifest="$MANIFEST" '"'") ;;
  *) echo "extraction statement moved" >&2; exit 97 ;;
esac
[ "$(tail -1 "$stmt")" = "    ' \"\$TEXT_TMP\")" ] || { echo "extraction statement end moved" >&2; exit 97; }
"#,
    );
    for (i, c) in cases.iter().enumerate() {
        for side in ["bash", "rust"] {
            let root = work.join(format!("{i}-{side}"));
            let dir = root.join("backlog-for-review");
            fs::create_dir_all(&dir).unwrap();
            for (name, body) in c.pre {
                match body {
                    Some(b) => fs::write(dir.join(name), b).unwrap(),
                    None => fs::create_dir(dir.join(name)).unwrap(),
                }
            }
        }
        let root = work.join(format!("{i}-bash"));
        let text = work.join(format!("{i}.text"));
        let mut t = c.text.clone();
        t.push(b'\n'); // printf '%s\n' "$RESULT_TEXT"
        fs::write(&text, t).unwrap();
        script.push_str(&format!(
            "BACKLOG_REVIEW_DIR={dir} MANIFEST={man} TEXT_TMP={text}\n\
             : > \"$MANIFEST\"\n\
             . \"$stmt\" 2> {err}; echo \"$?\" > {rc}; printf '%s' \"${{N_FILES:-}}\" > {n}; unset N_FILES\n",
            dir = sq(&root.join("backlog-for-review")),
            man = sq(&work.join(format!("{i}.manifest"))),
            text = sq(&text),
            err = sq(&work.join(format!("{i}.err"))),
            rc = sq(&work.join(format!("{i}.rc"))),
            n = sq(&work.join(format!("{i}.n"))),
        ));
    }
    let out = fx.bash_lib(&script);
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert!(out.status.success(), "bash status {:?}", out.status);

    for (i, c) in cases.iter().enumerate() {
        let read = |ext: &str| fs::read_to_string(work.join(format!("{i}.{ext}"))).unwrap();
        let bash_rc: i32 = read("rc").trim().parse().unwrap();
        let bash_manifest: Vec<String> = read("manifest").lines().map(String::from).collect();
        let rust = extract_task_files(&c.text, &work.join(format!("{i}-rust/backlog-for-review")));
        match c.n {
            Some(n) => {
                assert_eq!(
                    bash_rc,
                    0,
                    "{}: bash status; stderr {}",
                    c.name,
                    read("err")
                );
                assert_eq!(read("n"), n.to_string(), "{}: bash N", c.name);
                let rust = rust.unwrap_or_else(|e| panic!("{}: {e}", c.name));
                assert_eq!(rust, bash_manifest, "{}: manifest", c.name);
                assert_eq!(rust.len(), n, "{}: N", c.name);
            }
            None => {
                assert_ne!(bash_rc, 0, "{}: bash was expected to fail", c.name);
                assert!(rust.is_err(), "{}: Rust was expected to fail", c.name);
                assert_eq!(
                    bash_manifest,
                    // What Rust wrote before failing is checked by the
                    // directory comparison below.
                    vec!["2026-12-07_a.md".to_string()],
                    "{}",
                    c.name
                );
            }
        }
        let b = snapshot(&work.join(format!("{i}-bash")));
        let r = snapshot(&work.join(format!("{i}-rust")));
        assert_eq!(
            r.iter()
                .map(|(k, v)| (k.clone(), String::from_utf8_lossy(v).into_owned()))
                .collect::<Vec<_>>(),
            b.iter()
                .map(|(k, v)| (k.clone(), String::from_utf8_lossy(v).into_owned()))
                .collect::<Vec<_>>(),
            "{}: files",
            c.name
        );
        assert_eq!(r, b, "{}: bytes", c.name);
        assert!(
            b.keys().all(|k| k.starts_with("backlog-for-review")),
            "{}: bash wrote outside the directory",
            c.name
        );
    }
}

// ── graph ────────────────────────────────────────────────────────────────

fn task(dep: Option<&str>) -> String {
    match dep {
        Some(d) => format!("## Project\nx\n## Depends-on\n{d}\n\n## Tasks\n1. y\n"),
        None => "## Project\nx\n## Tasks\n1. y\n".into(),
    }
}

struct Graph {
    name: &'static str,
    files: Vec<(&'static str, String)>,
    /// Manifest lines (may name missing files, repeat, or be empty).
    manifest: Vec<&'static str>,
    /// bash's status.
    ok: bool,
}

fn g(name: &'static str, files: &[(&'static str, Option<&'static str>)], ok: bool) -> Graph {
    Graph {
        name,
        manifest: files.iter().map(|(n, _)| *n).collect(),
        files: files.iter().map(|(n, d)| (*n, task(*d))).collect(),
        ok,
    }
}

fn graphs() -> Vec<Graph> {
    let mut v = vec![
        g(
            "chain",
            &[
                ("2026-12-07_a.md", None),
                ("2026-12-07_b.md", Some("a")),
                ("2026-12-07_c.md", Some("b")),
            ],
            true,
        ),
        g(
            "forest",
            &[
                ("2026-12-07_a.md", None),
                ("2026-12-07_b.md", Some("a")),
                ("2026-12-07_c.md", None),
                ("2026-12-07_d.md", Some("2026-12-07_c")),
            ],
            true,
        ),
        g(
            "dangling-plus-root",
            &[
                ("2026-12-07_a.md", None),
                ("2026-12-07_b.md", Some("ghost")),
            ],
            true,
        ),
        g(
            "dangling-only-root",
            &[
                ("2026-12-07_a.md", Some("ghost.md")),
                ("2026-12-07_b.md", Some("a")),
            ],
            true,
        ),
        g("self-dependency", &[("2026-12-07_a.md", Some("a"))], false),
        g(
            "self-dependency-plus-root",
            &[("2026-12-07_r.md", None), ("2026-12-07_a.md", Some("a"))],
            false,
        ),
        g(
            "two-cycle",
            &[
                ("2026-12-07_r.md", None),
                ("2026-12-07_a.md", Some("b")),
                ("2026-12-07_b.md", Some("2026-12-07_a.md")),
            ],
            false,
        ),
        g(
            "three-cycle-with-tail",
            &[
                ("2026-12-07_r.md", None),
                ("2026-12-07_t.md", Some("a")),
                ("2026-12-07_a.md", Some("b")),
                ("2026-12-07_b.md", Some("c")),
                ("2026-12-07_c.md", Some("a")),
            ],
            false,
        ),
        g(
            "no-root-two-cycle",
            &[("a.md", Some("b")), ("b.md", Some("a"))],
            false,
        ),
        g(
            "md-suffix-and-full-name",
            &[
                ("2026-12-07_a.md", None),
                ("2026-12-07_b.md", Some("2026-12-07_a.md")),
                ("2026-12-07_c.md", Some("b.md")),
            ],
            true,
        ),
        g(
            "undated-names",
            &[("a.md", None), ("b.md", Some("a")), ("c.md", Some("x.md"))],
            true,
        ),
        g(
            "dep-other-date",
            &[
                ("2026-12-07_a.md", None),
                ("2026-12-07_b.md", Some("2025-01-01_a")),
            ],
            true,
        ),
    ];
    // A repeated root counts twice; a missing file and an empty line are
    // skipped.
    let mut rep = g(
        "repeats-missing-empty",
        &[
            ("2026-12-07_a.md", None),
            ("2026-12-07_b.md", Some("ghost")),
        ],
        true,
    );
    rep.manifest = vec![
        "2026-12-07_a.md",
        "",
        "2026-12-07_b.md",
        "2026-12-07_missing.md",
        "2026-12-07_a.md",
        "2026-12-07_b.md",
    ];
    v.push(rep);
    // `## Depends-on:` is read as a dependency but not stripped.
    let mut colon = g("unstrippable-heading", &[("2026-12-07_a.md", None)], true);
    colon.files.push((
        "2026-12-07_b.md",
        "## Depends-on: x\nghost\n## Tasks\n".into(),
    ));
    colon.manifest.push("2026-12-07_b.md");
    v.push(colon);
    // An empty slug: bash's shell dies on `emitted[""]` (stderr only).
    v.push(g(
        "empty-slug",
        &[
            ("2026-12-07_a.md", None),
            ("2026-12-07_.md", None),
            ("2026-12-07_b.md", Some("ghost")),
        ],
        false,
    ));
    let mut colon_only = g("unstrippable-no-root", &[], false);
    colon_only
        .files
        .push(("2026-12-07_b.md", "## Depends-on:\nghost\n".into()));
    colon_only.manifest.push("2026-12-07_b.md");
    v.push(colon_only);
    v
}

/// The cycle message names a slug in bash's hash order: masked.
fn mask_cycle(notes: &str) -> String {
    let key = "invalid graph: dependency cycle involving '";
    notes
        .lines()
        .map(|l| match l.strip_prefix(key) {
            Some(_) => format!("{key}<SLUG>'"),
            None => l.to_string(),
        })
        .map(|l| l + "\n")
        .collect()
}

#[test]
fn graph_matches_bash() {
    bashref_test!();
    let fx = Fixture::new();
    let cases = graphs();
    assert!(cases.len() >= 10);
    let work = fx.root().join("graph");
    let mut script = String::new();
    for (i, c) in cases.iter().enumerate() {
        for side in ["bash", "rust"] {
            let dir = work.join(format!("{i}-{side}"));
            fs::create_dir_all(&dir).unwrap();
            for (name, body) in &c.files {
                fs::write(dir.join(name), body).unwrap();
            }
        }
        let manifest = work.join(format!("{i}.manifest"));
        let lines: String = c.manifest.iter().map(|l| format!("{l}\n")).collect();
        fs::write(&manifest, lines).unwrap();
        script.push_str(&format!(
            "( repair_brief_task_graph {} {} ) > {} 2> {}; echo \"$?\" > {}\n",
            sq(&manifest),
            sq(&work.join(format!("{i}-bash"))),
            sq(&work.join(format!("{i}.out"))),
            sq(&work.join(format!("{i}.err"))),
            sq(&work.join(format!("{i}.rc"))),
        ));
    }
    let out = fx.bash_lib(&script);
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");

    for (i, c) in cases.iter().enumerate() {
        let read = |ext: &str| fs::read_to_string(work.join(format!("{i}.{ext}"))).unwrap();
        let fatal = c.name == "empty-slug";
        if fatal {
            assert!(
                read("err").contains("bad array subscript"),
                "{}",
                read("err")
            );
        } else {
            assert_eq!(read("err"), "", "{}: bash stderr", c.name);
        }
        let bash_ok = read("rc").trim() == "0";
        assert_eq!(
            bash_ok,
            c.ok,
            "{}: bash status; stdout {}",
            c.name,
            read("out")
        );
        let manifest: Vec<String> = c.manifest.iter().map(|s| s.to_string()).collect();
        let r = repair_brief_task_graph(&manifest, &work.join(format!("{i}-rust")));
        assert_eq!(r.ok, bash_ok, "{}: status", c.name);
        assert_eq!(r.fatal, fatal, "{}: fatal", c.name);
        assert_eq!(
            mask_cycle(&String::from_utf8(r.notes).unwrap()),
            mask_cycle(&read("out")),
            "{}: notes",
            c.name
        );
        assert_eq!(
            snapshot(&work.join(format!("{i}-rust"))),
            snapshot(&work.join(format!("{i}-bash"))),
            "{}: files",
            c.name
        );
    }
    // A missing directory: 1, nothing printed.
    let out = fx.bash_lib(&format!(
        "printf 'a.md\\n' > m; repair_brief_task_graph m {}; echo \"rc=$?\"",
        sq(&work.join("nope"))
    ));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "rc=1\n");
    let r = repair_brief_task_graph(&["a.md".into()], &work.join("nope"));
    assert!(!r.ok && r.notes.is_empty());
}
