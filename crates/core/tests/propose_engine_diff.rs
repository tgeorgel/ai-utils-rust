//! Differential: Rust's `propose::engine::{build, apply}` against the Python
//! heredoc cut from `reference/ai-utils/ai-propose` (`python3 -I - build …`
//! and `… apply …`, the program on stdin as bash feeds it), on twin fixture
//! trees. Compared: stdout, stderr (a Python traceback and Rust's one
//! `ai-propose: …` line both mask to `<TRACEBACK>`, Ruling 1), the status,
//! and every file of the tree, bytes and mode, the proposal and its JSON
//! included.

#[macro_use]
mod support;

use ai_core::propose::difflib::unified_diff;
use ai_core::propose::engine::{apply, build};
use pretty_assertions::assert_eq;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, PartialEq, Eq)]
struct Out {
    stdout: String,
    stderr: String,
    status: i32,
}

fn python(args: &[&Path]) -> Out {
    let mut cmd = Command::new("python3");
    cmd.arg("-I").arg("-").args(args).env_clear();
    if let Some(p) = std::env::var_os("PATH") {
        cmd.env("PATH", p);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run python3");
    let script = support::bashref::propose_engine_py();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    Out {
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        status: o.status.code().unwrap_or(-1),
    }
}

fn replace_bytes(b: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

/// stdout/stderr with the tree path masked; a Python traceback (from its
/// `Traceback` line to the end) or a lone `ai-propose: …` line (Rust)
/// becomes `<TRACEBACK>`, and whatever precedes it is kept.
fn masked(o: Out, tree: &Path) -> Out {
    let t = tree.display().to_string();
    let err = if let Some(at) = o.stderr.find("Traceback (most recent call last):") {
        eprintln!(
            "  masked stderr: {}",
            o.stderr.trim_end().lines().last().unwrap_or("")
        );
        format!("{}<TRACEBACK>\n", o.stderr[..at].replace(&t, "<TREE>"))
    } else if o.stderr.starts_with("ai-propose: ") && o.stderr.lines().count() == 1 {
        eprintln!("  masked stderr: {}", o.stderr.trim_end());
        "<TRACEBACK>\n".to_owned()
    } else {
        o.stderr.replace(&t, "<TREE>")
    };
    Out {
        stdout: o.stdout.replace(&t, "<TREE>"),
        stderr: err,
        status: o.status,
    }
}

/// Every file under `tree`: relative path, bytes (tree path masked), mode.
fn snapshot(tree: &Path) -> Vec<(String, Vec<u8>, u32)> {
    fn walk(dir: &Path, tree: &Path, out: &mut Vec<(String, Vec<u8>, u32)>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let meta = fs::symlink_metadata(&p).unwrap();
            if meta.is_dir() {
                walk(&p, tree, out);
                continue;
            }
            let bytes = replace_bytes(
                &fs::read(&p).unwrap(),
                tree.display().to_string().as_bytes(),
                b"<TREE>",
            );
            out.push((
                p.strip_prefix(tree).unwrap().display().to_string(),
                bytes,
                meta.permissions().mode() & 0o7777,
            ));
        }
    }
    let mut out = Vec::new();
    walk(tree, tree, &mut out);
    out.sort();
    out
}

struct Case<'a> {
    name: &'a str,
    /// (relative path, bytes, mode)
    files: Vec<(&'a str, Vec<u8>, u32)>,
    /// the FILES list: this task first, then its pending siblings
    list: Vec<&'a str>,
    answer: Vec<u8>,
    /// run on each tree after `build`, before `apply`
    between: Option<&'a dyn Fn(&Path)>,
}

const HEADER: &str =
    "# Fix proposal: 2026-11-06_first\n\nDrafted 2026-12-07 10:00 by stub. Nothing is applied.";
const MD: &str = "review/2026-11-06_first.proposal";
const JSON: &str = "review/2026-11-06_first.proposal.json";

struct Side {
    tree: PathBuf,
    raw: PathBuf,
    files: PathBuf,
}

fn side(root: &Path, case: &Case) -> Side {
    let tree = root.join("tree");
    let aux = root.join("aux");
    for d in ["review", "inbox", "backlog-for-review"] {
        fs::create_dir_all(tree.join(d)).unwrap();
    }
    fs::create_dir_all(&aux).unwrap();
    for (rel, bytes, mode) in &case.files {
        let p = tree.join(rel);
        fs::write(&p, bytes).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(*mode)).unwrap();
    }
    let raw = aux.join("raw");
    fs::write(&raw, &case.answer).unwrap();
    let files = aux.join("files");
    let list: String = case
        .list
        .iter()
        .map(|r| format!("{}\n", tree.join(r).display()))
        .collect();
    fs::write(&files, list).unwrap();
    Side { tree, raw, files }
}

fn rust_build(s: &Side, case: &Case) -> Out {
    let files: Vec<PathBuf> = case.list.iter().map(|r| s.tree.join(r)).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = build(
        &s.raw,
        &files,
        &s.tree.join(MD),
        &s.tree.join(JSON),
        HEADER,
        &mut out,
        &mut err,
    );
    Out {
        stdout: String::from_utf8(out).unwrap(),
        stderr: String::from_utf8(err).unwrap(),
        status: rc.into(),
    }
}

fn rust_apply(s: &Side) -> Out {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = apply(&s.tree.join(JSON), &mut out, &mut err);
    Out {
        stdout: String::from_utf8(out).unwrap(),
        stderr: String::from_utf8(err).unwrap(),
        status: rc.into(),
    }
}

/// Runs build then (when a JSON was kept) apply on both sides; returns the
/// Python build and apply outputs for case-specific assertions.
fn run_case(case: &Case) -> (Out, Option<Out>) {
    eprintln!("case {}", case.name);
    let tmp = tempfile::tempdir().unwrap();
    let (py, rs) = (
        side(&tmp.path().join("py"), case),
        side(&tmp.path().join("rs"), case),
    );
    let header = PathBuf::from(HEADER);
    let p = python(&[
        Path::new("build"),
        &py.raw,
        &py.files,
        &py.tree.join(MD),
        &py.tree.join(JSON),
        &header,
    ]);
    let p = masked(p, &py.tree);
    let r = masked(rust_build(&rs, case), &rs.tree);
    assert_eq!(r, p, "{}: build output", case.name);
    assert_eq!(
        snapshot(&rs.tree),
        snapshot(&py.tree),
        "{}: tree after build",
        case.name
    );
    if !py.tree.join(JSON).exists() {
        return (p, None);
    }
    if let Some(f) = case.between {
        f(&py.tree);
        f(&rs.tree);
    }
    let pa = masked(python(&[Path::new("apply"), &py.tree.join(JSON)]), &py.tree);
    let ra = masked(rust_apply(&rs), &rs.tree);
    assert_eq!(ra, pa, "{}: apply output", case.name);
    assert_eq!(
        snapshot(&rs.tree),
        snapshot(&py.tree),
        "{}: tree after apply",
        case.name
    );
    (p, Some(pa))
}

const FIRST: &str = "## Project
demo

## Brief
/tasks/briefs/done/demo-brief.md

## Acceptance Criteria
- sed -n '31,62p' cols prints 32 names
- dup line
- dup line

## Evaluator Feedback (Attempt 1)
- [FAIL] sed -n '31,62p' starts at the CREATE line

## Retries
1
";
const SECOND: &str = "## Brief
/tasks/briefs/done/demo-brief.md

## Acceptance Criteria
- sed -n '31,62p' cols again
";
const OTHER: &str = "## Brief
/tasks/briefs/done/another-brief.md

## Acceptance Criteria
- sed -n '31,62p' unrelated
";
/// `tests/test_propose.sh`'s first answer, verbatim.
const ANSWER: &str = "===CAUSE===
category: bad-criterion
Line 31 is the CREATE TABLE line; the columns are on 32-63.
===EDIT 2026-11-06_first.md===
---OLD---
- sed -n '31,62p' cols prints 32 names
---NEW---
- sed -n '32,63p' cols prints 32 names
===END EDIT===
===EDIT 2026-11-06_second.md===
---OLD---
- sed -n '31,62p' cols again
---NEW---
- sed -n '32,63p' cols again
===END EDIT===
===EDIT 2026-11-06_first.md===
---OLD---
- dup line
---NEW---
- single line
===END EDIT===
===EDIT 2026-11-06_other.md===
---OLD---
- sed -n '31,62p' unrelated
---NEW---
- changed
===END EDIT===
===EDIT 2026-11-06_first.md===
---OLD---
- [FAIL] sed -n '31,62p' starts at the CREATE line
---NEW---
- [PASS] rewritten history
===END EDIT===
===EDIT ../../etc/2026-11-06_first.md===
---OLD---
## Project
demo
---NEW---
## Project
DEMO
===END EDIT===
===COMMANDS===
none
===END===
";

fn base_files(first: &[u8]) -> Vec<(&'static str, Vec<u8>, u32)> {
    vec![
        ("review/2026-11-06_first.md", first.to_vec(), 0o644),
        ("inbox/2026-11-06_second.md", SECOND.into(), 0o644),
        ("inbox/2026-11-06_other.md", OTHER.into(), 0o644),
    ]
}

const LIST: [&str; 2] = ["review/2026-11-06_first.md", "inbox/2026-11-06_second.md"];

#[test]
fn engine_matches_python() {
    bashref_test!();

    // test_propose.sh's draft and apply
    let (b, a) = run_case(&Case {
        name: "test_propose answer",
        files: base_files(FIRST.as_bytes()),
        list: LIST.to_vec(),
        answer: ANSWER.into(),
        between: None,
    });
    assert_eq!(b.stdout, "3 edit(s) kept, 3 rejected\n");
    assert_eq!(a.unwrap().status, 0);

    // a target edited by hand after the draft: refused, nothing written
    let stale = |t: &Path| {
        let p = t.join("inbox/2026-11-06_second.md");
        fs::write(&p, SECOND.replace("again", "edited by hand")).unwrap();
    };
    let (_, a) = run_case(&Case {
        name: "stale sibling",
        files: base_files(FIRST.as_bytes()),
        list: LIST.to_vec(),
        answer: ANSWER.into(),
        between: Some(&stale),
    });
    assert_eq!(a.unwrap().status, 1);

    // a target deleted after the draft: Python raises (FileNotFoundError)
    let gone = |t: &Path| fs::remove_file(t.join("inbox/2026-11-06_second.md")).unwrap();
    let (_, a) = run_case(&Case {
        name: "deleted sibling",
        files: base_files(FIRST.as_bytes()),
        list: LIST.to_vec(),
        answer: ANSWER.into(),
        between: Some(&gone),
    });
    assert_eq!(a.unwrap().stderr, "<TRACEBACK>\n");

    // Review Focus: hostile targets. Traversal, padded name, empty name,
    // another brief's task, and one basename pending in both inbox/ and
    // backlog-for-review/ (the later in the list wins)
    let mut files = base_files(FIRST.as_bytes());
    files.push(("inbox/dup.md", b"- in inbox\n".to_vec(), 0o644));
    files.push((
        "backlog-for-review/dup.md",
        b"- in backlog\n".to_vec(),
        0o600,
    ));
    let hostile = "===CAUSE===\nwhy\n\
===EDIT ../../inbox/2026-11-06_second.md===\n---OLD---\n- sed -n '31,62p' cols again\n---NEW---\n- via traversal\n===END EDIT===\n\
===EDIT   2026-11-06_first.md  ===\n---OLD---\n- dup line\n- dup line\n---NEW---\n- one line\n===END EDIT===\n\
===EDIT  ===\n---OLD---\n## Project\n---NEW---\n## P\n===END EDIT===\n\
===EDIT 2026-11-06_other.md===\n---OLD---\n- sed -n '31,62p' unrelated\n---NEW---\n- x\n===END EDIT===\n\
===EDIT dup.md===\n---OLD---\n- in backlog\n---NEW---\n- B\n===END EDIT===\n\
===EDIT dup.md===\n---OLD---\n- in inbox\n---NEW---\n- I\n===END EDIT===\n";
    let mut list = LIST.to_vec();
    list.extend(["inbox/dup.md", "backlog-for-review/dup.md"]);
    let (b, _) = run_case(&Case {
        name: "hostile targets",
        files,
        list,
        answer: hostile.into(),
        between: None,
    });
    assert_eq!(b.stdout, "3 edit(s) kept, 3 rejected\n");

    // CRLF task file (comes back LF), mode 0640 kept
    let crlf = FIRST.replace('\n', "\r\n");
    let mut files = base_files(crlf.as_bytes());
    files[0].2 = 0o640;
    run_case(&Case {
        name: "CRLF task",
        files,
        list: LIST.to_vec(),
        answer: ANSWER.into(),
        between: None,
    });

    // CRLF answer, with a lone CR too
    run_case(&Case {
        name: "CRLF answer",
        files: base_files(FIRST.as_bytes()),
        list: LIST.to_vec(),
        answer: ANSWER
            .replace('\n', "\r\n")
            .replacen("\r\n", "\r", 3)
            .into(),
        between: None,
    });

    // U+2028 inside `old` (a line break to splitlines, not to the regexes),
    // and old text ending exactly at the history heading, and one past it
    let first = FIRST.replace("- dup line\n- dup line\n", "- a\u{2028}b \u{85}c\n- dup\n");
    let answer = "===CAUSE===\nwhy\n\
===EDIT 2026-11-06_first.md===\n---OLD---\n- a\u{2028}b \u{85}c\n---NEW---\n- a b\u{2029}c\n===END EDIT===\n\
===EDIT 2026-11-06_first.md===\n---OLD---\n- dup\n\n\n---NEW---\n- dedup\n\n===END EDIT===\n\
===EDIT 2026-11-06_second.md===\n---OLD---\n- sed -n '31,62p' cols again\n#\n---NEW---\n- x\n===END EDIT===\n\
===EDIT 2026-11-06_first.md===\n---OLD---\nnames\n- a\u{2028}b \u{85}c\n- dup\n\n#\n---NEW---\nx\n===END EDIT===\n";
    let (b, _) = run_case(&Case {
        name: "U+2028 and the history boundary",
        files: base_files(first.as_bytes()),
        list: LIST.to_vec(),
        answer: answer.into(),
        between: None,
    });
    assert_eq!(b.stdout, "2 edit(s) kept, 2 rejected\n");

    // no CAUSE: nothing written, a stale JSON stays
    let mut files = base_files(FIRST.as_bytes());
    files.push((JSON, b"{}\n".to_vec(), 0o644));
    let (b, _) = run_case(&Case {
        name: "no cause",
        files,
        list: LIST.to_vec(),
        answer: b"===EDIT 2026-11-06_first.md===\n===END===\n".to_vec(),
        between: None,
    });
    assert_eq!(b.status, 1);

    // nothing kept: the stale JSON is removed
    let mut files = base_files(FIRST.as_bytes());
    files.push((JSON, b"{}\n".to_vec(), 0o644));
    run_case(&Case {
        name: "nothing kept",
        files,
        list: LIST.to_vec(),
        answer: b"===CAUSE===\ncategory: implementation\nx\n===END===\n".to_vec(),
        between: None,
    });

    // a non-UTF-8 task file: Python's UnicodeDecodeError (Ruling 1)
    let mut bad = FIRST.as_bytes().to_vec();
    bad.extend(b"caf\xe9\n");
    let (b, _) = run_case(&Case {
        name: "non-UTF-8 task",
        files: base_files(&bad),
        list: LIST.to_vec(),
        answer: ANSWER.into(),
        between: None,
    });
    assert_eq!((b.status, b.stderr.as_str()), (1, "<TRACEBACK>\n"));

    // a non-UTF-8 answer: the same (Ruling 1 names the answer too)
    let mut answer = ANSWER.as_bytes().to_vec();
    answer.extend(b"caf\xe9\n");
    let (b, _) = run_case(&Case {
        name: "non-UTF-8 answer",
        files: base_files(FIRST.as_bytes()),
        list: LIST.to_vec(),
        answer,
        between: None,
    });
    assert_eq!((b.status, b.stderr.as_str()), (1, "<TRACEBACK>\n"));
}

/// A tiny deterministic generator (no extra dependency).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }
}

/// `SequenceMatcher` is too intricate for a handful of literals: a few
/// hundred seeded pairs (small alphabets so lines repeat; a quarter of them
/// 200 lines or more so the popular-element rule applies) through one
/// python3 process.
#[test]
fn difflib_bulk_matches_python() {
    bashref_test!();
    let mut g = Lcg(7);
    let mut cases: Vec<(Vec<String>, Vec<String>)> = Vec::new();
    for k in 0..400 {
        let len = if k % 4 == 0 {
            200 + g.next(120)
        } else {
            g.next(40)
        };
        let alpha = 2 + g.next(30);
        let a: Vec<String> = (0..len).map(|_| format!("l{}", g.next(alpha))).collect();
        let mut b = a.clone();
        for _ in 0..1 + g.next(8) {
            let at = g.next(b.len() + 1);
            match g.next(3) {
                0 if at < b.len() => {
                    b.remove(at);
                }
                1 => b.insert(at, format!("l{}", g.next(alpha + 3))),
                _ if at < b.len() => b[at] = format!("n{}", g.next(5)),
                _ => b.push("tail".into()),
            }
        }
        cases.push((a, b));
    }
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("cases.json");
    fs::write(&input, serde_json::to_string(&cases).unwrap()).unwrap();
    let out = Command::new("python3")
        .args([
            "-I",
            "-c",
            "import difflib, json, sys\n\
             cases = json.load(open(sys.argv[1]))\n\
             json.dump([list(difflib.unified_diff(a, b, 'before', 'after', lineterm='')) for a, b in cases], sys.stdout)",
        ])
        .arg(&input)
        .output()
        .expect("run python3");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let want: Vec<Vec<String>> = serde_json::from_slice(&out.stdout).unwrap();
    // Coverage: the popular-element rule (len(b) >= 200) and diffs with
    // several hunks are both exercised.
    assert!(cases.iter().filter(|(_, b)| b.len() >= 200).count() >= 50);
    let hunks = |w: &Vec<String>| w.iter().filter(|l| l.starts_with("@@")).count();
    assert!(want.iter().filter(|w| hunks(w) > 1).count() >= 20);
    let mut differ = 0;
    for ((a, b), w) in cases.iter().zip(&want) {
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        let b: Vec<&str> = b.iter().map(String::as_str).collect();
        assert_eq!(&unified_diff(&a, &b, "before", "after"), w, "{a:?} → {b:?}");
        differ += usize::from(!w.is_empty());
    }
    eprintln!("difflib: {} pairs, {differ} with a diff", cases.len());
}
