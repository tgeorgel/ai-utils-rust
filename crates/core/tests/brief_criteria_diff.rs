//! `brief_criteria_issues` == bash `ai-brief`'s: each draft validated by the
//! extracted bash function and by Rust, stdout bytes compared.
#[macro_use]
mod support;

use ai_core::brief::criteria::brief_criteria_issues;
use pretty_assertions::assert_eq;
use support::brief::bash_fn;
use support::launcher::Fixture;

/// Markers, one per message.
const GIT: &str = "git working-tree assertion";
const ABBR: &str = "abbreviated command";
const PHRASE: &str = "phrase search";
const MISSING: &str = "missing nonempty";
const DELIM: &str = "malformed task delimiters";
const ALL: [&str; 5] = [GIT, ABBR, PHRASE, MISSING, DELIM];

struct Case {
    name: &'static str,
    body: Vec<u8>,
    /// Count of each marker in bash's stdout; empty means bash prints nothing.
    expect: &'static [(&'static str, usize)],
}

fn case(name: &'static str, body: Vec<u8>, expect: &'static [(&'static str, usize)]) -> Case {
    Case { name, body, expect }
}

/// The Python test's `draft(criterion, name)`.
fn draft_named(criterion: &str, name: &str) -> Vec<u8> {
    format!(
        "===TASK_FILE_BEGIN: {name}===\n## Project\ndemo\n## Tasks\n1. Write report.md.\n## Acceptance Criteria\n{criterion}\n===TASK_FILE_END===\n"
    )
    .into_bytes()
}

fn d(criterion: &str) -> Vec<u8> {
    draft_named(criterion, "2026-09-20_report.md")
}

fn raw(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

fn cases() -> Vec<Case> {
    vec![
        // ── the Python cases ──────────────────────────────────────────────
        case("py-git-wc", d("- `git diff -- src/ | wc -l` returns 0"), &[(GIT, 1)]),
        case(
            "py-git-multiline",
            d("1. `git -C /repo diff -- src/ |\n   wc -l` returns `0`"),
            &[(GIT, 1)],
        ),
        case(
            "py-git-must-be-clean",
            d("* Report `git status --porcelain`; it must be clean"),
            &[(GIT, 1)],
        ),
        case(
            "py-git-status-grep",
            d("- `git -C /repo status --porcelain | grep src/` returns no output"),
            &[(GIT, 1)],
        ),
        case("py-git-quiet", d("- `git diff --quiet -- src/` exits 0"), &[(GIT, 1)]),
        case("py-ok-grep-c", d("- `grep -c '^Q1:' report.md` prints 1"), &[]),
        case(
            "py-ok-record",
            d("- Record `git -C /repo status --porcelain` output for diagnosis"),
            &[],
        ),
        case(
            "py-ok-diff-grep-c",
            d("- `git diff -- src/ | grep -c forbiddenMarker` returns 0"),
            &[],
        ),
        case(
            "py-ok-diff-grep-q",
            d("- `git diff -- src/ | grep -q expectedMarker` exits 0"),
            &[],
        ),
        case(
            "py-ok-fingerprints",
            d("- Record matching execution-time SHA-256 fingerprints for config"),
            &[],
        ),
        case(
            "py-ok-tr-newline",
            d("- `pdftotext report.pdf - | tr '\\n' ' ' | grep -F 'Two Words'` exits 0"),
            &[],
        ),
        case("py-ok-one-word", d("- `pdftotext report.pdf - | grep -F 'Word'` exits 0"), &[]),
        case(
            "py-phrase",
            d("- `pdftotext out.pdf - | grep -F 'Two Words'` exits 0"),
            &[(PHRASE, 1)],
        ),
        case("py-abbreviated", d("- `grep -c Sources ...` returns 1"), &[(ABBR, 1)]),
        case("py-missing", d(""), &[(MISSING, 1)]),
        case(
            "py-no-end",
            raw(&String::from_utf8(d("- exists"))
                .unwrap()
                .replace("===TASK_FILE_END===", "")),
            &[(DELIM, 1)],
        ),
        case("py-touch", d("- `touch /nonexistent/should-not-exist` succeeds"), &[]),
        // ── block structure ───────────────────────────────────────────────
        case(
            "two-tasks-one-bad",
            [
                draft_named("- `test -f a` succeeds", "a.md"),
                draft_named("- `git status` is empty", "b.md"),
            ]
            .concat(),
            &[(GIT, 1)],
        ),
        case(
            "no-criteria-section",
            raw("===TASK_FILE_BEGIN: a.md===\n## Tasks\n- do it\n===TASK_FILE_END===\n"),
            &[(MISSING, 1)],
        ),
        case(
            "nested-begin",
            raw("===TASK_FILE_BEGIN: a.md===\n## Acceptance Criteria\n- `git status` is clean\n===TASK_FILE_BEGIN: b.md===\n## Acceptance Criteria\n- ok\n===TASK_FILE_END===\n"),
            &[(DELIM, 1)],
        ),
        case(
            "nested-begin-flushed",
            raw("===TASK_FILE_BEGIN: a.md===\n## Acceptance Criteria\n- `git status` is clean\n## Notes\n===TASK_FILE_BEGIN: b.md===\n## Acceptance Criteria\n===TASK_FILE_END===\n"),
            &[(GIT, 1), (DELIM, 1), (MISSING, 1)],
        ),
        case(
            "end-without-begin",
            [raw("===TASK_FILE_END===\n"), d("- ok")].concat(),
            &[(DELIM, 1)],
        ),
        case(
            "end-twice",
            [d("- ok"), raw("===TASK_FILE_END=== trailing\n")].concat(),
            &[(DELIM, 1)],
        ),
        case("no-blocks", raw("# A brief\n- `git status` is clean\n"), &[(DELIM, 1)]),
        case("empty-draft", Vec::new(), &[(DELIM, 1)]),
        case(
            "eof-while-active-item-dropped",
            raw("===TASK_FILE_BEGIN: a.md===\n## Acceptance Criteria\n- `git status` is clean"),
            &[(DELIM, 1)],
        ),
        case(
            "text-around-blocks",
            [raw("Here are the tasks:\n\n"), d("- `git status` is empty"), raw("\nDone.\n")].concat(),
            &[(GIT, 1)],
        ),
        // ── items and continuation lines ──────────────────────────────────
        case(
            "continuation-indented-and-not",
            d("- `git diff -- src/`\n  piped through\n| wc -l returns 0"),
            &[(GIT, 1)],
        ),
        case(
            "continuation-blank-keeps-item",
            d("- `git diff -- src/`\n\n   \nis empty"),
            &[(GIT, 1)],
        ),
        case(
            "continuation-heading-like",
            d("- `git status`\n# is clean\n### lists nothing"),
            &[(GIT, 1)],
        ),
        case(
            "continuation-without-item",
            d("Some prose first: `git status` is clean\n- ok"),
            &[],
        ),
        case(
            "item-plus-and-paren",
            d("+ `git status` is clean\n2) `git ls-files` unchanged\n10. `git diff` is byte-identical"),
            &[(GIT, 3)],
        ),
        case("item-tab-after-marker", d("-\t`git status` is clean"), &[(MISSING, 1)]),
        case("item-no-space-after-number", d("1.`git status` is clean"), &[(MISSING, 1)]),
        case(
            "item-tab-indented",
            d("\t- `git status` is clean\t\t"),
            &[(GIT, 1)],
        ),
        case(
            "section-closed-by-heading",
            d("- ok\n## Notes\n- `git status` is clean"),
            &[],
        ),
        case(
            "second-criteria-header",
            d("- `git status`\n## Acceptance Criteria\nis clean"),
            &[(GIT, 1)],
        ),
        case(
            "criteria-header-suffix",
            raw("===TASK_FILE_BEGIN: a.md===\n## Acceptance Criteria Notes\n- `git status` is clean\n===TASK_FILE_END===\n"),
            &[(MISSING, 1)],
        ),
        case(
            "criteria-header-trailing-space",
            raw("===TASK_FILE_BEGIN: a.md===\n## Acceptance Criteria \t\n- `git status` is clean\n===TASK_FILE_END===\n"),
            &[(GIT, 1)],
        ),
        case(
            "crlf",
            raw("===TASK_FILE_BEGIN: a.md===\r\n## Acceptance Criteria\r\n- `git status` is clean\r\n===TASK_FILE_END===\r\n"),
            &[(GIT, 1)],
        ),
        // ── names and `read` with IFS=tab ─────────────────────────────────
        case("empty-name", draft_named("- `git status` is clean", ""), &[]),
        case("empty-name-missing", draft_named("", ""), &[]),
        case(
            "empty-name-delimiters",
            raw("===TASK_FILE_BEGIN: ===\n===TASK_FILE_BEGIN: b.md===\n## Acceptance Criteria\n- ok\n===TASK_FILE_END===\n"),
            &[],
        ),
        case("tab-in-name", draft_named("- `git status` is clean", "a\tb.md"), &[(GIT, 1)]),
        case("tab-in-name-missing", draft_named("", "a\tb.md"), &[]),
        case(
            "name-inner-delimiter",
            draft_named("- `git status` is clean", "a.md=== "),
            &[(GIT, 1)],
        ),
        case(
            "name-trailing-spaces",
            raw("===TASK_FILE_BEGIN: a.md===  \n## Acceptance Criteria\n- `git status` is clean\n===TASK_FILE_END===\n"),
            &[(GIT, 1)],
        ),
        case(
            "tab-in-item",
            d("- `git status`\tis clean\t"),
            &[(GIT, 1)],
        ),
        case(
            "nul-byte",
            [
                b"===TASK_FILE_BEGIN: a\0.md===\n## Acceptance Criteria\n- `git st\0atus` is clean\n".as_slice(),
                b"===TASK_FILE_END===\n",
            ]
            .concat(),
            &[(GIT, 1)],
        ),
        case(
            "non-utf8",
            raw_bytes(b"===TASK_FILE_BEGIN: n\xffo.md===\n## Acceptance Criteria\n- `git status` \xc3 is clean\n===TASK_FILE_END===\n"),
            &[(GIT, 1)],
        ),
        case(
            "backslash-percent",
            d("- `printf '%s\\n' x | git status` is clean \\t %d"),
            &[(GIT, 1)],
        ),
        // ── the git rule ──────────────────────────────────────────────────
        case("git-C-quiet-exits-0", d("- `git -C /r diff --quiet` exits 0"), &[(GIT, 1)]),
        case("git-C-quiet-succeeds", d("- `git -C /r diff --quiet` succeeds"), &[(GIT, 1)]),
        case(
            "git-exit-code-exits-with-0",
            d("- `git diff --exit-code -- a` exits with `0`"),
            &[(GIT, 1)],
        ),
        case("git-quiet-no-backtick", d("- git diff --quiet exits 0"), &[]),
        case("git-wc-returns", d("- `git diff | wc -l` returns 0"), &[(GIT, 1)]),
        case("git-wc-no-assert", d("- `git diff | wc -l` is reported"), &[]),
        case("git-wc-must", d("- `git ls-files | wc  -l` MUST be 3"), &[(GIT, 1)]),
        case(
            "git-grep-status",
            d("- `git status | grep x` is empty"),
            &[(GIT, 1)],
        ),
        case("git-grep-diff", d("- `git diff | grep x` is empty"), &[]),
        case("git-semicolon", d("- `git ; diff` is empty"), &[]),
        case("git-caps-clean", d("- `git status` IS CLEAN"), &[(GIT, 1)]),
        case("git-diffstat", d("- `git diffstat` is empty"), &[]),
        case("git-word-boundary", d("- `digit status` is clean"), &[]),
        // ── the abbreviation rule ─────────────────────────────────────────
        case("abbr-end-of-line", d("- `ls ..."), &[(ABBR, 1)]),
        case("abbr-four-dots", d("- `ls ....` works"), &[]),
        case("abbr-outside-backticks", d("- see ... `ls`"), &[]),
        // ── the phrase rule, against the lint's ───────────────────────────
        case(
            "phrase-pdfinfo-lint-only",
            d("- `pdfinfo a.pdf | grep 'Page size'` exits 0"),
            &[],
        ),
        case(
            "phrase-tr-d-validator-only",
            d("- `pdftotext a.pdf - | tr -d x | grep -q 'a b'` exits 0"),
            &[(PHRASE, 1)],
        ),
        case(
            "phrase-numbered-validator-only",
            d("1. `pdftotext a.pdf - | grep -q 'a b'` exits 0"),
            &[(PHRASE, 1)],
        ),
        case(
            "phrase-continued-validator-only",
            d("- `pdftotext a.pdf - |\n  grep -q 'a b'` exits 0"),
            &[(PHRASE, 1)],
        ),
        case(
            "phrase-pipe-before-tool",
            d("- `cat x | grep y; pdftotext a.pdf - > t` holds 'a b'"),
            &[],
        ),
        case(
            "phrase-paste",
            d("- `catdoc a.doc | paste -sd ' ' | grep 'a b'`"),
            &[],
        ),
        case(
            "phrase-sed-later",
            d("- `antiword a.doc | grep -v x | grep -c \"a b\"` is positive"),
            &[(PHRASE, 1)],
        ),
        case(
            "phrase-sed-earlier",
            d("- `antiword a.doc | grep -v 'x y' | grep -c tok` is positive"),
            &[],
        ),
        case(
            "phrase-all-three",
            d("- `pdftotext a.pdf - | grep 'a b' ...` then `git diff | wc -l` equals 0"),
            &[(GIT, 1), (ABBR, 1), (PHRASE, 1)],
        ),
    ]
}

fn raw_bytes(b: &[u8]) -> Vec<u8> {
    b.to_vec()
}

fn count(hay: &[u8], needle: &str) -> usize {
    hay.windows(needle.len())
        .filter(|w| *w == needle.as_bytes())
        .count()
}

#[test]
fn issues_match_bash() {
    bashref_test!();
    let fx = Fixture::new();
    let dir = fx.root().join("criteria");
    std::fs::create_dir_all(&dir).unwrap();
    let cases = cases();
    assert!(cases.len() >= 25);

    let mut script = String::new();
    for (i, c) in cases.iter().enumerate() {
        let input = dir.join(format!("in-{i}"));
        std::fs::write(&input, &c.body).unwrap();
        script.push_str(&format!(
            "brief_criteria_issues '{}' > '{}'\n",
            input.display(),
            dir.join(format!("out-{i}")).display()
        ));
    }
    let out = bash_fn(&fx, "brief_criteria_issues", &script);
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "",
        "bash stderr (status {:?})",
        out.status
    );
    assert!(out.status.success(), "bash status {:?}", out.status);
    assert!(
        out.stdout.is_empty(),
        "bash stdout: {:?}",
        String::from_utf8_lossy(&out.stdout)
    );

    let outs: Vec<Vec<u8>> = (0..cases.len())
        .map(|i| std::fs::read(dir.join(format!("out-{i}"))).unwrap())
        .collect();
    for (c, bash) in cases.iter().zip(&outs) {
        // The table's expectation, checked on bash, so a mistyped case
        // cannot pass with both sides silent.
        if c.expect.is_empty() {
            assert_eq!(
                String::from_utf8_lossy(bash),
                "",
                "{}: bash was expected to stay silent",
                c.name
            );
        } else {
            for (marker, n) in c.expect {
                assert_eq!(
                    count(bash, marker),
                    *n,
                    "{}: bash count of {marker:?}",
                    c.name
                );
            }
            let total: usize = ALL.iter().map(|m| count(bash, m)).sum();
            let want: usize = c.expect.iter().map(|(_, n)| n).sum();
            assert_eq!(total, want, "{}: bash messages beyond the expected", c.name);
        }
    }
    for (c, bash) in cases.iter().zip(&outs) {
        let rust = brief_criteria_issues(&c.body);
        assert_eq!(
            String::from_utf8_lossy(&rust),
            String::from_utf8_lossy(bash),
            "{}: stdout",
            c.name
        );
        assert_eq!(&rust, bash, "{}: raw bytes", c.name);
    }
}
