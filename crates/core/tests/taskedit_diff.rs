//! Task-file writers == bash `lib.sh`: each run on its own copy, bytes equal.
#[macro_use]
mod support;

use ai_core::taskedit::{set_awaiting_eval, strip_awaiting_eval_section};
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};
use support::bashref::call;

/// `(name, body)`: hand-made edge cases, then every task fixture.
fn cases() -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = [
        (
            "crlf",
            "# t\r\n## Awaiting-Eval\r\nr.md\r\n## Next\r\nk\r\n",
        ),
        ("crlf-heading-only", "# t\r\n## Awaiting-Eval\r\n"),
        ("no-trailing-newline", "# t\n## Awaiting-Eval\nr.md"),
        ("no-trailing-newline-no-section", "# t\nbody"),
        (
            "section-at-end",
            "# t\n\n## Notes\nn\n\n## Awaiting-Eval\nr.md\n",
        ),
        ("section-first", "## Awaiting-Eval\nr.md\n## Notes\nn\n"),
        (
            "evaluation-heading",
            "# t\n## Awaiting-Evaluation\nx\n## Next\n",
        ),
        ("colon-heading", "# t\n## Awaiting-Eval:\nx\n## Next\n"),
        (
            "tab-after-heading",
            "# t\n## Awaiting-Eval\tnote\nx\n## Next\n",
        ),
        (
            "subheading-inside",
            "# t\n## Awaiting-Eval\nr.md\n### sub\ny\n##not-space\nz\n## Next\n",
        ),
        (
            "two-sections",
            "## Awaiting-Eval\na\n## X\n## Awaiting-Eval\nb\n",
        ),
        ("empty", ""),
        ("blank-lines", "\n\n"),
    ]
    .into_iter()
    .map(|(n, b)| (n.to_owned(), b.as_bytes().to_vec()))
    .collect();
    v.push((
        "non-utf8".to_owned(),
        b"# \xff\xfe\n## Awaiting-Eval\n\xc3(\n## Next\n".to_vec(),
    ));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tasks");
    let mut fixtures: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    fixtures.sort();
    for f in fixtures {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        v.push((name, std::fs::read(&f).unwrap()));
    }
    v
}

fn pair(dir: &Path, name: &str, body: &[u8]) -> (PathBuf, PathBuf) {
    let ours = dir.join(format!("rust-{name}"));
    let theirs = dir.join(format!("bash-{name}"));
    std::fs::write(&ours, body).unwrap();
    std::fs::write(&theirs, body).unwrap();
    (ours, theirs)
}

#[test]
fn strip_awaiting_eval_matches_bash() {
    bashref_test!();
    let tmp = tempfile::tempdir().unwrap();
    for (name, body) in cases() {
        let (ours, theirs) = pair(tmp.path(), &name, &body);
        strip_awaiting_eval_section(&ours).unwrap();
        let out = call(
            "strip_awaiting_eval_section",
            &[theirs.to_str().unwrap()],
            &[],
        );
        assert_eq!(out.status, 0, "{name}: {}", out.stderr);
        assert_eq!(
            String::from_utf8_lossy(&std::fs::read(&ours).unwrap()),
            String::from_utf8_lossy(&std::fs::read(&theirs).unwrap()),
            "{name}"
        );
        assert_eq!(
            std::fs::read(&ours).unwrap(),
            std::fs::read(&theirs).unwrap(),
            "{name}"
        );
    }
}

#[test]
fn set_awaiting_eval_matches_bash() {
    bashref_test!();
    let tmp = tempfile::tempdir().unwrap();
    let reports = [
        "2026-12-06_09-41_t.md",
        "../x y.md",
        "/abs/dir/r.md",
        "dir/",
        "",
        "/",
        "$%^",
        "é.md",
    ];
    for (name, body) in cases() {
        for (i, report) in reports.iter().enumerate() {
            let (ours, theirs) = pair(tmp.path(), &format!("{i}-{name}"), &body);
            let written = set_awaiting_eval(&ours, report).unwrap();
            let out = call(
                "set_awaiting_eval",
                &[theirs.to_str().unwrap(), report],
                &[],
            );
            let ctx = format!("{name} / {report:?}");
            assert_eq!(written, out.status == 0, "{ctx}: {}", out.stderr);
            assert_eq!(
                String::from_utf8_lossy(&std::fs::read(&ours).unwrap()),
                String::from_utf8_lossy(&std::fs::read(&theirs).unwrap()),
                "{ctx}"
            );
            assert_eq!(
                std::fs::read(&ours).unwrap(),
                std::fs::read(&theirs).unwrap(),
                "{ctx}"
            );
        }
    }
}

#[test]
fn missing_file_fails_like_bash() {
    bashref_test!();
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("nope.md");
    let s = p.to_str().unwrap();
    assert_eq!(call("strip_awaiting_eval_section", &[s], &[]).status, 1);
    assert_eq!(call("set_awaiting_eval", &[s, "r.md"], &[]).status, 1);
    assert!(strip_awaiting_eval_section(&p).is_err());
    assert!(set_awaiting_eval(&p, "r.md").is_err());
    assert!(!p.exists());
}
