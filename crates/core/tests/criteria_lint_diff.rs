//! `lint_task_criteria` == bash `ai-brief`'s: each task file linted by the
//! extracted bash function and by Rust, resulting bytes compared.
#[macro_use]
mod support;

use ai_core::brief::lint::{has_warnings_section, lint_task_criteria};
use pretty_assertions::assert_eq;
use support::brief::bash_fn;
use support::launcher::Fixture;

/// Shape markers, one per warning headline.
const S1: &str = "asserted integer";
const S2: &str = "is also prescribed literally";
const S3: &str = "multi-match in one file";
const S4: &str = "git working-tree state";
const S5: &str = "phrase grep on extracted text";

struct Case {
    name: &'static str,
    body: Vec<u8>,
    /// Count of each marker bash appends; empty means bash leaves the file
    /// byte-identical.
    expect: &'static [(&'static str, usize)],
}

/// A task file: `## Tasks` holding `tasks`, then `## Acceptance Criteria`
/// holding `crit`.
fn doc(tasks: &str, crit: &str) -> Vec<u8> {
    format!("# t\n\n## Tasks\n{tasks}\n## Acceptance Criteria\n{crit}").into_bytes()
}

/// `doc` with no fence under `## Tasks`.
fn plain(crit: &str) -> Vec<u8> {
    doc("1. Do the work.\n", crit)
}

/// `doc` with `fenced` inside a fence under `## Tasks`.
fn fenced(fenced: &str, crit: &str) -> Vec<u8> {
    doc(&format!("1. Write this:\n```\n{fenced}\n```\n"), crit)
}

fn case(name: &'static str, body: Vec<u8>, expect: &'static [(&'static str, usize)]) -> Case {
    Case { name, body, expect }
}

fn cases() -> Vec<Case> {
    vec![
        // ── shape 1: asserted integer, and its exemption ──────────────────
        case("s1-returns", plain("- `wc -l < out.txt` returns 24\n"), &[(S1, 1)]),
        case("s1-report", plain("- report what `wc -l < out.txt` returns 24\n"), &[]),
        case("s1-record", plain("- record it: `wc -l < f` equals 3\n"), &[]),
        case("s1-observed", plain("- observed `wc -l < f` == 4\n"), &[]),
        case("s1-reported-prefix", plain("- returns 3, as reported\n"), &[]),
        case("s1-unreported", plain("- returns 3, unreported\n"), &[(S1, 1)]),
        case("s1-backtick", plain("- the count is exactly `12`\n"), &[(S1, 1)]),
        case("s1-caps", plain("- the output IS EXACTLY 7 lines\n"), &[(S1, 1)]),
        case("s1-multibyte", plain("- the command returns \u{e9}5\n"), &[]),
        case("s1-no-space", plain("- returns24\n"), &[]),
        // ── shape 3: multi-match in one file ──────────────────────────────
        case("s3-twice", plain("- a.txt matches twice\n"), &[(S3, 1)]),
        case("s3-at-least-three", plain("- a.txt Matches at least three\n"), &[(S3, 1)]),
        case("s3-matches-2", plain("- a.txt: matches 2\n"), &[(S3, 1)]),
        // `matches?` is `matche` plus an optional `s`: a bare `match` is silent.
        case("s3-match-no-e", plain("- a.txt: match 2\n"), &[]),
        case("s3-once", plain("- a.txt matches once\n"), &[]),
        // ── shape 4: git working-tree state, and its exemptions ───────────
        case(
            "s4-wc",
            plain("- `git diff -- src/ | grep -E '^[+-]' | wc -l` returns 0\n"),
            &[(S1, 1), (S4, 1)],
        ),
        case(
            "s4-grep-c-permitted",
            plain("- `git diff -- src/ | grep -c 'TODO'` returns 0\n"),
            &[(S1, 1)],
        ),
        case("s4-is-clean", plain("- `git status --porcelain` is clean\n"), &[(S4, 1)]),
        case(
            "s4-report",
            plain("- report what `git status --porcelain` shows; it is clean\n"),
            &[],
        ),
        case("s4-git-C", plain("- `git -C x diff` gives no output\n"), &[]),
        case("s4-unchanged-caps", plain("- `git ls-files` output UNCHANGED\n"), &[(S4, 1)]),
        case("s4-diffstat", plain("- `git diffstat` is empty\n"), &[]),
        case("s4-no-assertion", plain("- `git status` lists src/a.rs\n"), &[]),
        // ── shape 5: phrase grep on extracted text, and the joins ─────────
        case(
            "s5-raw",
            plain("- `pdftotext out.pdf - | grep -F -q 'Two Words'` exits 0\n"),
            &[(S5, 1)],
        ),
        case(
            "s5-tr-newline",
            plain("- `pdftotext out.pdf - | tr '\\n' ' ' | grep -F -q 'Two Words'` exits 0\n"),
            &[],
        ),
        case("s5-tr-d", plain("- `pdftotext a.pdf - | tr -d x | grep -q 'a b'` exits 0\n"), &[]),
        case("s5-paste", plain("- `pdftotext a.pdf - | paste -sd ' ' | grep -q 'a b'`\n"), &[]),
        case("s5-grep-z", plain("- `pdftotext a.pdf - | grep -zq 'a b'`\n"), &[]),
        case("s5-awk-rs", plain("- `catdoc a.doc | awk 'BEGIN{RS=\"\"}1' | grep 'a b'`\n"), &[]),
        case("s5-sed-z", plain("- `antiword a.doc | sed -z 's/x/y/' | grep 'a b'`\n"), &[]),
        case("s5-single-token", plain("- `pdftotext out.pdf - | grep -F -q 'Handover'`\n"), &[]),
        case("s5-double-quoted", plain("- `catdoc a.doc | grep -q \"two words\"`\n"), &[(S5, 1)]),
        case("s5-caps-tool", plain("- `PDFTOTEXT a | grep 'a b'`\n"), &[]),
        case("s5-no-pipe", plain("- `pdftotext a.pdf -` output holds 'a b'\n"), &[]),
        case(
            "s5-sed-earlier-phrase",
            plain("- `pdftotext a.pdf - | grep -v 'x y' | grep -c tok` is positive\n"),
            &[],
        ),
        case(
            "s5-sed-later-phrase",
            plain("- `pdftotext a.pdf - | grep -v x | grep -c 'a b'` is positive\n"),
            &[(S5, 1)],
        ),
        case("s5-grepfoo-last", plain("- `pdftotext a.pdf - | grep 'a b' | grepfoo z`\n"), &[]),
        case("s5-across-quotes", plain("- `pdftotext a.pdf - | grep 'a' 'b'`\n"), &[(S5, 1)]),
        // ── shape 2: a counting grep prescribed under ## Tasks ────────────
        case(
            "s2-prose-only",
            doc(
                "1. Add the line 'Hello World' to x.\n",
                "- `grep -c 'Hello World' x` is positive\n",
            ),
            &[],
        ),
        case(
            "s2-fenced",
            fenced("Hello World", "- `grep -c 'Hello World' x` is positive\n"),
            &[(S2, 1)],
        ),
        // The `[^']+` may cross a backtick: the first match runs from the
        // first `grep -c` to the opening quote of `'beta'`, so its second
        // "pattern" is ` a` and `grep -c ` and `beta` is never extracted.
        case(
            "s2-two-separated",
            fenced(
                "alpha beta",
                "- `grep -c 'alpha' a` and `grep -c 'beta' b` are positive\n",
            ),
            &[(S2, 1)],
        ),
        case(
            "s2-two-joined",
            fenced("alpha beta", "- `grep -c 'alpha' a | grep -c 'beta'` is positive\n"),
            &[(S2, 2)],
        ),
        case(
            "s2-spread-quotes",
            fenced("a b c", "- `grep -c 'a' x 'b' y 'c'` is positive\n"),
            &[(S2, 3)],
        ),
        case(
            "s2-empty-quotes",
            fenced("a b", "- `grep -c '' 'b'` is positive\n"),
            &[(S2, 1)],
        ),
        case(
            "s2-quote-after-backtick",
            fenced("bar", "- `grep -c foo` then 'bar'\n"),
            &[],
        ),
        case(
            "s2-backtick-in-quotes",
            fenced("a`b", "- grep -c 'a`b' f is positive\n"),
            &[(S2, 1)],
        ),
        case(
            "s2-same-twice",
            fenced("x y", "- `grep -c 'x y' a` vs `grep -c 'x y' b`\n"),
            &[(S2, 1)],
        ),
        case(
            "s2-same-twice-quoted-between",
            fenced("x y", "- `grep -c 'x y' a | grep -c 'x y' b`\n"),
            &[(S2, 2)],
        ),
        case(
            "s2-not-in-fence",
            fenced("other", "- `grep -c 'Hello' x` is positive\n"),
            &[],
        ),
        case(
            "s2-blank-fence",
            doc("```\n\n\n```\n", "- `grep -c ' ' x` is positive\n"),
            &[],
        ),
        case(
            "s2-space-fence",
            doc("```\n \n```\n", "- `grep -c ' ' x` is positive\n"),
            &[(S2, 1)],
        ),
        case(
            "s2-fence-cut-by-heading",
            doc(
                "```\nkeep\n## Notes\n```\nlost\n```\n",
                "- `grep -c 'lost' x` is positive\n- `grep -c 'keep' y` is positive\n",
            ),
            &[(S2, 1)],
        ),
        case(
            "s2-indented-fence",
            doc("  ```sh\n  echo Hello\n  ```\n", "- `grep -c 'Hello' x` is positive\n"),
            &[(S2, 1)],
        ),
        case(
            "s2-multibyte",
            fenced("caf\u{e9} au lait", "- `grep -c 'caf\u{e9}' x` is positive\n"),
            &[(S2, 1)],
        ),
        case(
            "s2-non-utf8",
            [
                b"# t\n\n## Tasks\n```\nn\xffo\n```\n## Acceptance Criteria\n".as_slice(),
                b"- `grep -c 'n\xffo' x` returns 1 \xc3\n",
            ]
            .concat(),
            &[(S1, 1), (S2, 1)],
        ),
        case(
            "s2-no-tasks-section",
            b"# t\n\n## Acceptance Criteria\n- `grep -c 'Hello' x` is positive\n```\nHello\n```\n"
                .to_vec(),
            &[],
        ),
        // ── line gates ────────────────────────────────────────────────────
        case("gate-star", plain("* `wc -l f` returns 5\n"), &[(S1, 1)]),
        case("gate-bold", plain("**Count** returns 5\n"), &[(S1, 1)]),
        case("gate-numbered", plain("1. `wc -l f` returns 5\n"), &[]),
        case("gate-indented", plain("  - `wc -l f` returns 5\n"), &[]),
        case("gate-tab", plain("\t- `wc -l f` returns 5\n"), &[]),
        // ── several shapes on one line: order 1, 3, 4, 5, 2 ───────────────
        case(
            "order-all-five",
            fenced(
                "a b",
                "- `pdftotext a.pdf - | grep -c 'a b'` returns 0, `git diff -- x | wc -l` matches twice\n",
            ),
            &[(S1, 1), (S2, 1), (S3, 1), (S4, 1), (S5, 1)],
        ),
        // ── section shapes ───────────────────────────────────────────────
        case(
            "notes-prefix",
            b"# t\n\n## Acceptance Criteria Notes\n- returns 5\n".to_vec(),
            &[(S1, 1)],
        ),
        case(
            "second-header-continues",
            b"## Acceptance Criteria\n- returns 1\n## Acceptance Criteria Notes\n- returns 2\n## Other\n- returns 3\n"
                .to_vec(),
            &[(S1, 2)],
        ),
        case(
            "whitespace-only",
            b"# t\n## Acceptance Criteria\n  \n\t\n\x0b\x0c\r\n## Other\n- returns 3\n".to_vec(),
            &[],
        ),
        case(
            "no-final-newline",
            b"# t\n## Acceptance Criteria\n- returns 4".to_vec(),
            &[(S1, 1)],
        ),
        case(
            "crlf",
            b"# t\r\n\r\n## Tasks\r\n```\r\nHello\r\n```\r\n## Acceptance Criteria\r\n- `grep -c 'Hello' f` returns 1\r\n- plain\r\n"
                .to_vec(),
            &[(S1, 1), (S2, 1)],
        ),
        case(
            "criteria-before-tasks",
            b"## Acceptance Criteria\n- `grep -c 'Hi' f` is positive\n\n## Tasks\n```\nHi\n```\n"
                .to_vec(),
            &[(S2, 1)],
        ),
        case(
            "already-warned",
            b"## Acceptance Criteria\n- returns 9\n\n## Criteria Warnings\n\nold\n".to_vec(),
            &[(S1, 1)],
        ),
        case(
            "backslashes-and-percent",
            plain("- `printf '%s\\n' x | wc -l` returns 1 \\t %d\n"),
            &[(S1, 1)],
        ),
        case("empty-file", Vec::new(), &[]),
        case("no-criteria", b"# t\n\n## Tasks\n1. Do it.\n".to_vec(), &[]),
    ]
}

fn count(hay: &[u8], needle: &str) -> usize {
    hay.windows(needle.len())
        .filter(|w| *w == needle.as_bytes())
        .count()
}

#[test]
fn lint_matches_bash() {
    bashref_test!();
    let fx = Fixture::new();
    let dir = fx.root().join("lint");
    std::fs::create_dir_all(&dir).unwrap();
    let cases = cases();
    assert!(cases.len() >= 30);

    let mut script = String::new();
    for c in &cases {
        let bash = dir.join(format!("bash-{}.md", c.name));
        let rust = dir.join(format!("rust-{}.md", c.name));
        std::fs::write(&bash, &c.body).unwrap();
        std::fs::write(&rust, &c.body).unwrap();
        script.push_str(&format!(
            "lint_task_criteria '{p}' || true\nif grep -q '^## Criteria Warnings' '{p}' 2>/dev/null; then echo '{n} 1'; else echo '{n} 0'; fi\n",
            p = bash.display(),
            n = c.name,
        ));
    }
    let out = bash_fn(&fx, "lint_task_criteria", &script);
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "",
        "bash stderr (status {:?})",
        out.status
    );
    assert!(out.status.success(), "bash status {:?}", out.status);
    let sections: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();

    for (c, section) in cases.iter().zip(&sections) {
        let bash = std::fs::read(dir.join(format!("bash-{}.md", c.name))).unwrap();
        let rust_path = dir.join(format!("rust-{}.md", c.name));
        lint_task_criteria(&rust_path).unwrap();
        let rust = std::fs::read(&rust_path).unwrap();

        // The table's expectation, checked on bash, so a mistyped case
        // cannot pass with both sides silent.
        let appended = &bash[c.body.len().min(bash.len())..];
        if c.expect.is_empty() {
            assert_eq!(bash, c.body, "{}: bash was expected to stay silent", c.name);
        } else {
            for (marker, n) in c.expect {
                assert_eq!(
                    count(appended, marker),
                    *n,
                    "{}: bash count of {marker:?}",
                    c.name
                );
            }
            let total: usize = [S1, S2, S3, S4, S5]
                .iter()
                .map(|m| count(appended, m))
                .sum();
            let want: usize = c.expect.iter().map(|(_, n)| n).sum();
            assert_eq!(total, want, "{}: bash warnings beyond the expected", c.name);
        }

        assert_eq!(
            String::from_utf8_lossy(&rust),
            String::from_utf8_lossy(&bash),
            "{}: file bytes",
            c.name
        );
        assert_eq!(rust, bash, "{}: raw bytes", c.name);
        let flag = if has_warnings_section(&rust_path) {
            1
        } else {
            0
        };
        assert_eq!(
            *section,
            format!("{} {flag}", c.name),
            "has_warnings_section"
        );
    }
    assert_eq!(sections.len(), cases.len());
}
