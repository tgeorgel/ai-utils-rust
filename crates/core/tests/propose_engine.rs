//! The `ai-propose` edit engine: a port of the Python heredoc in
//! `reference/ai-utils/ai-propose` (`edit_engine`). Every expected value
//! here was measured with python3 (the generating command sits next to it).

use ai_core::propose::difflib::unified_diff;
use ai_core::propose::engine::{Edit, apply, build, check, parse};
use ai_core::propose::pyjson;
use pretty_assertions::assert_eq;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn edit(file: &str, old: &str, new: &str) -> Edit {
    Edit {
        file: file.into(),
        old: old.into(),
        new: new.into(),
    }
}

// ── difflib ────────────────────────────────────────────────────────────────

// single: python3 -c "import difflib; print('\\n'.join(difflib.unified_diff(['x'], ['y'], 'before', 'after', lineterm='')))"
const SINGLE: &str = "--- before\n+++ after\n@@ -1 +1 @@\n-x\n+y";
// insert: python3 -c "import difflib; print('\\n'.join(difflib.unified_diff(['a','b','c','d'], ['a','b','X','c','d'], 'before', 'after', lineterm='')))"
const INSERT: &str = "--- before\n+++ after\n@@ -1,4 +1,5 @@\n a\n b\n+X\n c\n d";
// delete: python3 -c "import difflib; print('\\n'.join(difflib.unified_diff(['a','b','c','d','e'], ['a','b','d','e'], 'before', 'after', lineterm='')))"
const DELETE: &str = "--- before\n+++ after\n@@ -1,5 +1,4 @@\n a\n b\n-c\n d\n e";
// two_hunks: python3 -c "import difflib; print('\\n'.join(difflib.unified_diff([f'l{i}' for i in range(20)], [f'l{i}' if i not in (2,15) else f'L{i}' for i in range(20)], 'before', 'after', lineterm='')))"
const TWO_HUNKS: &str = "--- before\n+++ after\n@@ -1,6 +1,6 @@\n l0\n l1\n-l2\n+L2\n l3\n l4\n l5\n@@ -13,7 +13,7 @@\n l12\n l13\n l14\n-l15\n+L15\n l16\n l17\n l18";
// empty_old: python3 -c "import difflib; print('\\n'.join(difflib.unified_diff([], ['a','b'], 'before', 'after', lineterm='')))"
const EMPTY_OLD: &str = "--- before\n+++ after\n@@ -0,0 +1,2 @@\n+a\n+b";
// empty_new: python3 -c "import difflib; print('\\n'.join(difflib.unified_diff(['a','b'], [], 'before', 'after', lineterm='')))"
const EMPTY_NEW: &str = "--- before\n+++ after\n@@ -1,2 +0,0 @@\n-a\n-b";
// same_lines: python3 -c "import difflib; print('\\n'.join(difflib.unified_diff('a\nb\n'.splitlines(), 'a\nb'.splitlines(), 'before', 'after', lineterm='')))"
const SAME_LINES: &str = "";
// last_line: python3 -c "import difflib; print('\\n'.join(difflib.unified_diff(['a','b','c'], ['a','b','C'], 'before', 'after', lineterm='')))"
const LAST_LINE: &str = "--- before\n+++ after\n@@ -1,3 +1,3 @@\n a\n b\n-c\n+C";
// autojunk (249 lines: `x` occurs 4 times, more than 249 // 100 + 1, so it
// is popular and cannot seed a match; with autojunk=False the same pair
// gives `insert k / delete k` instead):
// python3 -c "import difflib; print('\\n'.join(difflib.unified_diff([f'line {i}' for i in range(120)]+['x']*4+['k']+[f'line {i}' for i in range(120,244)], [f'line {i}' for i in range(120)]+['k']+['x']*4+[f'line {i}' for i in range(120,244)], 'before', 'after', lineterm='')))"
const AUTOJUNK: &str = "--- before\n+++ after\n@@ -118,11 +118,11 @@\n line 117\n line 118\n line 119\n-x\n-x\n-x\n-x\n k\n+x\n+x\n+x\n+x\n line 120\n line 121\n line 122";

fn lines(range: std::ops::Range<usize>) -> Vec<String> {
    range.map(|i| format!("line {i}")).collect()
}

#[test]
fn difflib_matches_python() {
    let l20: Vec<String> = (0..20).map(|i| format!("l{i}")).collect();
    let l20b: Vec<String> = (0..20)
        .map(|i| {
            if i == 2 || i == 15 {
                format!("L{i}")
            } else {
                format!("l{i}")
            }
        })
        .collect();
    let mut aj_a = lines(0..120);
    aj_a.extend(["x", "x", "x", "x", "k"].map(String::from));
    aj_a.extend(lines(120..244));
    let mut aj_b = lines(0..120);
    aj_b.extend(["k", "x", "x", "x", "x"].map(String::from));
    aj_b.extend(lines(120..244));
    let owned: Vec<(Vec<String>, Vec<String>, &str)> =
        vec![(l20, l20b, TWO_HUNKS), (aj_a, aj_b, AUTOJUNK)];
    let table: Vec<(Vec<&str>, Vec<&str>, &str)> = vec![
        (vec!["x"], vec!["y"], SINGLE),
        (
            vec!["a", "b", "c", "d"],
            vec!["a", "b", "X", "c", "d"],
            INSERT,
        ),
        (
            vec!["a", "b", "c", "d", "e"],
            vec!["a", "b", "d", "e"],
            DELETE,
        ),
        (vec![], vec!["a", "b"], EMPTY_OLD),
        (vec!["a", "b"], vec![], EMPTY_NEW),
        (vec!["a", "b"], vec!["a", "b"], SAME_LINES),
        (vec!["a", "b", "c"], vec!["a", "b", "C"], LAST_LINE),
    ];
    for (a, b, want) in table {
        assert_eq!(unified_diff(&a, &b, "before", "after").join("\n"), want);
    }
    for (a, b, want) in &owned {
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        let b: Vec<&str> = b.iter().map(String::as_str).collect();
        assert_eq!(unified_diff(&a, &b, "before", "after").join("\n"), *want);
    }
}

// ── pyjson ─────────────────────────────────────────────────────────────────

// python3 -c "import json,sys; json.dump({'files': {'a.md': '/t/a.md', 'é.md': '/t/é.md'}, 'edits': [{'file': 'a.md', 'old': 'plain ASCII ~', 'new': 'caf\u00e9 \u2028 \U0001F600'}, {'file': 'é.md', 'old': 'q\"b\\\\\\\\s', 'new': '\x00\x01\x08\t\n\x0b\x0c\r\x1f\x7f\x80'}]}, sys.stdout, indent=1)"
const JSON_FULL: &str = r#"{
 "files": {
  "a.md": "/t/a.md",
  "\u00e9.md": "/t/\u00e9.md"
 },
 "edits": [
  {
   "file": "a.md",
   "old": "plain ASCII ~",
   "new": "caf\u00e9 \u2028 \ud83d\ude00"
  },
  {
   "file": "\u00e9.md",
   "old": "q\"b\\\\s",
   "new": "\u0000\u0001\b\t\n\u000b\f\r\u001f\u007f\u0080"
  }
 ]
}"#;
// python3 -c "import json,sys; json.dump({'files': {}, 'edits': []}, sys.stdout, indent=1)"
const JSON_EMPTY: &str = "{\n \"files\": {},\n \"edits\": []\n}";

#[test]
fn pyjson_matches_python() {
    let files = vec![
        ("a.md".to_owned(), "/t/a.md".to_owned()),
        ("é.md".to_owned(), "/t/é.md".to_owned()),
    ];
    let edits = vec![
        edit("a.md", "plain ASCII ~", "café \u{2028} \u{1F600}"),
        edit(
            "é.md",
            "q\"b\\\\s",
            "\u{0}\u{1}\u{8}\t\n\u{b}\u{c}\r\u{1f}\u{7f}\u{80}",
        ),
    ];
    assert_eq!(pyjson::dump(&files, &edits), JSON_FULL);
    assert_eq!(pyjson::dump(&[], &[]), JSON_EMPTY);
}

/// Python skips the JSON when nothing is kept, and removes a stale one.
#[test]
fn build_writes_no_json_when_nothing_is_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let task = d.join("t.md");
    fs::write(&task, "- a\n").unwrap();
    let raw = d.join("raw");
    fs::write(&raw, "===CAUSE===\nwhy\n===END===\n").unwrap();
    let (md, json) = (d.join("t.proposal"), d.join("t.proposal.json"));
    fs::write(&json, "{}\n").unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = build(&raw, &[task], &md, &json, "# H", &mut out, &mut err);
    assert_eq!(rc, 0);
    assert!(!json.exists(), "stale JSON removed");
    assert_eq!(
        fs::read_to_string(&md).unwrap(),
        "# H\n\n## Cause\n\nwhy\n\n## Proposed edits\n\n(none)\n"
    );
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "0 edit(s) kept, 0 rejected\n"
    );
    assert!(err.is_empty());
    assert!(!d.join("t.proposal.tmp").exists());
}

#[test]
fn build_without_cause_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let raw = d.join("raw");
    fs::write(&raw, "no blocks\n").unwrap();
    let (md, json) = (d.join("t.proposal"), d.join("t.proposal.json"));
    fs::write(&json, "{}\n").unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(build(&raw, &[], &md, &json, "# H", &mut out, &mut err), 1);
    assert!(out.is_empty());
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "no ===CAUSE=== block in the answer\n"
    );
    assert!(!md.exists());
    assert_eq!(fs::read_to_string(&json).unwrap(), "{}\n");
}

/// A later path with the same basename replaces the earlier one in place
/// (Python dict), and the answer is read with universal newlines.
#[test]
fn build_duplicate_basename_later_wins() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    for sub in ["inbox", "backlog"] {
        fs::create_dir(d.join(sub)).unwrap();
        fs::write(d.join(sub).join("s.md"), format!("- {sub}\n")).unwrap();
    }
    fs::write(d.join("t.md"), "- t\n").unwrap();
    let raw = d.join("raw");
    fs::write(
        &raw,
        "===CAUSE===\r\nwhy\r\n===EDIT s.md===\r\n---OLD---\r\n- backlog\r\n---NEW---\r\n- B\r\n===END EDIT===\r",
    )
    .unwrap();
    let files = [d.join("inbox/s.md"), d.join("t.md"), d.join("backlog/s.md")];
    let (md, json) = (d.join("t.proposal"), d.join("t.proposal.json"));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        build(&raw, &files, &md, &json, "# H", &mut out, &mut err),
        0
    );
    let want = pyjson::dump(
        &[
            ("s.md".into(), d.join("backlog/s.md").display().to_string()),
            ("t.md".into(), d.join("t.md").display().to_string()),
        ],
        &[edit("s.md", "- backlog", "- B")],
    );
    assert_eq!(fs::read_to_string(&json).unwrap(), want);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "1 edit(s) kept, 0 rejected\n"
    );
}

// ── parse ──────────────────────────────────────────────────────────────────

/// Each expectation measured with the cut heredoc's `parse` (python3 3.9
/// and 3.13 agree): `python3 -c "from eng import parse; print(repr(parse(<raw>)))"`
/// where `eng.py` is the heredoc without its last two lines.
#[test]
fn parse_reads_blocks() {
    type Want<'a> = (&'a str, Vec<(&'a str, &'a str, &'a str)>, &'a str);
    let cases: Vec<(&str, Want)> = vec![
        // text before the first block is ignored; a mid-line marker is not a
        // block; the name is stripped and reduced to its basename; NEW empty;
        // COMMANDS runs to the end of the text, stripped
        (
            "preamble ===CAUSE===\nno\n===CAUSE===\n  why  \n===EDIT  dir/a b.md  ===\n---OLD---\nold1\n---NEW---\n===END EDIT===\n===COMMANDS===\n run x \n",
            ("why", vec![("a b.md", "old1", "")], "run x"),
        ),
        // CAUSE needs a following line starting `===`
        ("===CAUSE===\nwhy\n", ("", vec![], "")),
        // COMMANDS ends at ===END===
        (
            "===CAUSE===\nwhy\n===\n===COMMANDS===\na\n===END===\nb",
            ("why", vec![], "a"),
        ),
        ("===CAUSE===\n===END===\n", ("", vec![], "")),
        // a whitespace-only name becomes empty
        (
            "===EDIT  ===\n---OLD---\nx\n---NEW---\ny\n===END EDIT===\n",
            ("", vec![("", "x", "y")], ""),
        ),
        // `.+?` needs one character and crosses lines (re.S)
        (
            "===EDIT ===\n---OLD---\nx\n---NEW---\ny\n===END EDIT===\n===EDIT b===\n---OLD---\nz\n---NEW---\nw\n===END EDIT===\n",
            (
                "",
                vec![(
                    "===\n---OLD---\nx\n---NEW---\ny\n===END EDIT===\n===EDIT b",
                    "z",
                    "w",
                )],
                "",
            ),
        ),
        // an OLD with no line runs on to the next block; one blank line
        // before ===END EDIT=== is eaten, the second stays
        (
            "===EDIT a.md===\n---OLD---\n---NEW---\nx\n===END EDIT===\n===EDIT b.md===\n---OLD---\n\n---NEW---\ny\n\n===END EDIT===\n",
            (
                "",
                vec![(
                    "a.md",
                    "---NEW---\nx\n===END EDIT===\n===EDIT b.md===\n---OLD---\n",
                    "y\n",
                )],
                "",
            ),
        ),
        // os.path.basename of a name ending in `/` is empty
        (
            "===EDIT x/===\n---OLD---\na\n---NEW---\nb\n===END EDIT===",
            ("", vec![("", "a", "b")], ""),
        ),
        (
            "===EDIT a\nb.md===\n---OLD---\na\n---NEW---\nb\n===END EDIT===",
            ("", vec![("a\nb.md", "a", "b")], ""),
        ),
        // the next EDIT must start a line
        (
            "===EDIT a.md===\n---OLD---\na\n---NEW---\nb\n===END EDIT===x===EDIT c.md===\n---OLD---\nc\n---NEW---\nd\n===END EDIT===\n",
            ("", vec![("a.md", "a", "b")], ""),
        ),
    ];
    for (raw, (cause, edits, commands)) in cases {
        let (c, e, m) = parse(raw);
        let e: Vec<(&str, &str, &str)> = e
            .iter()
            .map(|e| (e.file.as_str(), e.old.as_str(), e.new.as_str()))
            .collect();
        assert_eq!(
            (c.as_str(), e, m.as_str()),
            (cause, edits, commands),
            "{raw:?}"
        );
    }
}

// ── check ──────────────────────────────────────────────────────────────────

const TASK: &str = "## Brief\nb\n\n## Acceptance Criteria\n- one\n- dup\n- dup\n## Retries2\n- after2\n## Issues: x\n- hist\n";

fn files_of(p: &Path) -> Vec<(String, PathBuf)> {
    vec![("t.md".to_owned(), p.to_owned())]
}

#[test]
fn check_refusals() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("t.md");
    fs::write(&p, TASK).unwrap();
    let files = files_of(&p);
    let why = |e: Edit| check(&e, &files).unwrap();
    assert_eq!(
        why(edit("u.md", "- one", "- 1")).as_deref(),
        Some("file is not this task or a pending task of the same brief")
    );
    assert_eq!(
        why(edit("t.md", " \u{1c}\n\u{2028}", "x")).as_deref(),
        Some("empty old text")
    );
    assert_eq!(
        why(edit("t.md", "- one", "- one")).as_deref(),
        Some("old and new are identical")
    );
    assert_eq!(
        why(edit("t.md", "- dup", "- d")).as_deref(),
        Some("old text occurs 2 times, must occur exactly once")
    );
    assert_eq!(
        why(edit("t.md", "- missing", "- d")).as_deref(),
        Some("old text occurs 0 times, must occur exactly once")
    );
    // ends exactly at `## Issues:` (allowed), one byte past it (refused);
    // `## Retries2` is not a history heading (`\b`)
    assert_eq!(why(edit("t.md", "## Retries2\n- after2\n", "x")), None);
    assert_eq!(
        why(edit("t.md", "- after2\n#", "x")).as_deref(),
        Some("edit reaches into the evaluator history, which is never rewritten")
    );
    fs::write(&p, "- a\n## Retries\n1\n").unwrap();
    assert_eq!(
        why(edit("t.md", "1", "2")).as_deref(),
        Some("edit reaches into the evaluator history, which is never rewritten")
    );
    assert_eq!(why(edit("t.md", "- a\n", "- b\n")), None);
}

// ── apply ──────────────────────────────────────────────────────────────────

fn proposal(d: &Path, files: &[&Path], edits: &[Edit]) -> PathBuf {
    let files: Vec<(String, String)> = files
        .iter()
        .map(|p| {
            let s = p.display().to_string();
            (s.rsplit('/').next().unwrap().to_owned(), s)
        })
        .collect();
    let j = d.join("p.json");
    fs::write(&j, pyjson::dump(&files, edits)).unwrap();
    j
}

#[test]
fn apply_all_or_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let (a, b) = (d.join("a.md"), d.join("b.md"));
    fs::write(&a, "- one\r\n- two\r\n").unwrap();
    fs::write(&b, "- three\n").unwrap();
    fs::set_permissions(&a, fs::Permissions::from_mode(0o640)).unwrap();

    // the second file went stale: nothing changes
    let j = proposal(
        d,
        &[&a, &b],
        &[edit("a.md", "- one", "- 1"), edit("b.md", "- gone", "- 3")],
    );
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(apply(&j, &mut out, &mut err), 1);
    assert!(out.is_empty());
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "refused, nothing applied: b.md: old text occurs 0 times, must occur exactly once\n"
    );
    assert_eq!(fs::read(&a).unwrap(), b"- one\r\n- two\r\n");
    assert_eq!(fs::read(&b).unwrap(), b"- three\n");

    // overlapping edits on one file
    let j = proposal(
        d,
        &[&a],
        &[
            edit("a.md", "- one\n- t", "- 1\n- t"),
            edit("a.md", "one\n- two", "x"),
        ],
    );
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(apply(&j, &mut out, &mut err), 1);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "refused, nothing applied: a.md: edits overlap\n"
    );
    assert_eq!(fs::read(&a).unwrap(), b"- one\r\n- two\r\n");

    // success: mode kept, CRLF comes back LF, first-touch order
    let j = proposal(
        d,
        &[&b, &a],
        &[
            edit("b.md", "- three", "- 3"),
            edit("a.md", "- two", "- 2"),
            edit("b.md", "- 3", "- III"),
        ],
    );
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        apply(&j, &mut out, &mut err),
        1,
        "the re-check sees `- 3` absent"
    );
    assert_eq!(fs::read(&b).unwrap(), b"- three\n");
    let j = proposal(
        d,
        &[&b, &a],
        &[edit("b.md", "- three", "- 3"), edit("a.md", "- two", "- 2")],
    );
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        apply(&j, &mut out, &mut err),
        0,
        "{}",
        String::from_utf8_lossy(&err)
    );
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!("edited {}\nedited {}\n", b.display(), a.display())
    );
    assert_eq!(fs::read(&a).unwrap(), b"- one\n- 2\n");
    assert_eq!(fs::read(&b).unwrap(), b"- 3\n");
    assert_eq!(
        fs::metadata(&a).unwrap().permissions().mode() & 0o7777,
        0o640
    );
    let left: Vec<_> = fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 3, "no temp left: {left:?}");
}

/// Ruling 1: a non-UTF-8 task file is Python's UnicodeDecodeError (exit 1,
/// traceback); Rust exits 1 with one line, and writes nothing.
#[test]
fn non_utf8_task_exits_1_with_one_line() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let task = d.join("t.md");
    fs::write(&task, b"- a\xff\n").unwrap();
    let raw = d.join("raw");
    fs::write(
        &raw,
        "===CAUSE===\nwhy\n===EDIT t.md===\n---OLD---\n- a\n---NEW---\n- b\n===END EDIT===\n",
    )
    .unwrap();
    let (md, json) = (d.join("t.proposal"), d.join("t.proposal.json"));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(
        build(
            &raw,
            std::slice::from_ref(&task),
            &md,
            &json,
            "# H",
            &mut out,
            &mut err
        ),
        1
    );
    assert!(out.is_empty());
    let err = String::from_utf8(err).unwrap();
    assert_eq!(
        err,
        format!(
            "ai-propose: cannot read {}: invalid UTF-8\n",
            task.display()
        )
    );
    assert!(!md.exists() && !json.exists());
}
