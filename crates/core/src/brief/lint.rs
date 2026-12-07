//! The acceptance-criteria lint: `lint_task_criteria` of `ai-brief`.
//!
//! Appends a `## Criteria Warnings` section to an emitted task file when a
//! criterion matches one of five shapes that have produced an unsatisfiable
//! check before. It warns and never rejects. Every pattern is the bash
//! `grep -E` pattern, matched on bytes as in the C locale, one line at a time.

use std::io::{self, Write};
use std::path::Path;
use std::sync::LazyLock;

use regex::bytes::{Regex, RegexBuilder};

const WARN_ASSERTED: &str = "  - asserted integer: re-derive it with a command, or assert the invariant and report the number instead.\n    ";
const WARN_MULTI: &str = "  - multi-match in one file: confirm that file owns every match, else name each file and assert one each.\n    ";
const WARN_GIT_STATE: &str = "  - git working-tree state: forbidden in every form, and a baseline cannot license one (the tree is shared with tasks that run concurrently). Assert changed-line CONTENT with a pattern instead of counting lines, or have the run sha256sum the paths first and sha256sum -c them last.\n    ";
const WARN_PHRASE: &str = "  - phrase grep on extracted text: pdftotext hard-wraps its output, so a phrase that renders correctly in the document is still split across two lines and the grep fails for every correct run. Join the extraction first, for example by piping through tr with a newline argument, or grep a single word that cannot wrap.\n    ";

const SECTION_HEAD: &str = "\n## Criteria Warnings\n\nWritten by ai-brief's lint, for the human reviewing this batch. Each line\nis a criterion shape that has produced an unsatisfiable check before. None\nof them is automatically wrong; check each before promoting this task.\n\n";

/// A `grep -E` (or `grep -iE` when `fold`) pattern on bytes, C locale.
fn ere(pattern: &str, fold: bool) -> Regex {
    RegexBuilder::new(pattern)
        .unicode(false)
        .case_insensitive(fold)
        .build()
        .expect("lint pattern compiles")
}

/// `grep -qiE "(returns|…)[[:space:]]+.?\`?[0-9]+"`: the backtick is literal
/// (escaped inside a double-quoted bash string).
static ASSERTED_INT: LazyLock<Regex> = LazyLock::new(|| {
    ere(
        r"(returns|equals|is exactly|exactly|==)[[:space:]]+.?`?[0-9]+",
        true,
    )
});
static OBSERVE: LazyLock<Regex> = LazyLock::new(|| ere(r"\b(report|record|observ)", true));
static MULTI_MATCH: LazyLock<Regex> =
    LazyLock::new(|| ere(r"matches? (at least )?(twice|[2-9]|two|three)", true));
static GIT_CMD: LazyLock<Regex> =
    LazyLock::new(|| ere(r"\bgit[[:space:]]+(diff|status|ls-files)\b", false));
static WC_L: LazyLock<Regex> = LazyLock::new(|| ere(r"\|[[:space:]]*wc[[:space:]]+-l", false));
static NOTHING: LazyLock<Regex> = LazyLock::new(|| {
    ere(
        r"is clean|lists nothing|no output|returns nothing|is empty|shows no change|unchanged|byte-identical",
        true,
    )
});
static EXTRACT_TOOL: LazyLock<Regex> =
    LazyLock::new(|| ere(r"\b(pdftotext|pdftoppm|pdfinfo|catdoc|antiword)\b", false));
static PIPE_GREP: LazyLock<Regex> = LazyLock::new(|| ere(r"\|[[:space:]]*grep\b", false));
static LINE_JOIN: LazyLock<Regex> = LazyLock::new(|| {
    ere(
        r"\btr[^|]*\\n|\btr[[:space:]]+-d|\bpaste[[:space:]]+-sd|\bgrep[^|]*[[:space:]]-[A-Za-z]*z|\bawk[^|]*RS=|\bsed[^|]*[[:space:]]-[A-Za-z]*z",
        false,
    )
});
static SPACED_QUOTE: LazyLock<Regex> =
    LazyLock::new(|| ere(r#"'[^']*[[:space:]][^']*'|"[^"]*[[:space:]][^"]*""#, false));
/// `grep -oE "grep -c[^\`]*'[^']+'"`. Leftmost-first and POSIX
/// leftmost-longest agree here: the greedy `[^`]*` backtracks from the last
/// quote, which gives the longest match.
static COUNTING_GREP: LazyLock<Regex> = LazyLock::new(|| ere(r"grep -c[^`]*'[^']+'", false));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| ere(r"'[^']+'", false));

/// `[[:space:]]` in the C locale: space and 0x09 to 0x0D.
fn is_space(b: u8) -> bool {
    b == b' ' || (0x09..=0x0d).contains(&b)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

/// awk records: lines split on `\n`, no empty record after a final newline.
fn records(content: &[u8]) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = content.split(|&b| b == b'\n').collect();
    if content.is_empty() || content.ends_with(b"\n") {
        v.pop();
    }
    v
}

/// `$(…)` around the printed records: NUL bytes dropped, trailing newlines
/// stripped.
fn substitution(lines: Vec<&[u8]>) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for l in lines {
        out.extend_from_slice(l);
        out.push(b'\n');
    }
    out.retain(|&b| b != 0);
    while out.last() == Some(&b'\n') {
        out.pop();
    }
    out
}

/// `awk '/^## Acceptance Criteria/{f=1;next} f&&/^## /{exit} f{print}'`.
fn criteria_section(content: &[u8]) -> Vec<u8> {
    let mut lines = Vec::new();
    let mut inside = false;
    for rec in records(content) {
        if rec.starts_with(b"## Acceptance Criteria") {
            inside = true;
            continue;
        }
        if inside && rec.starts_with(b"## ") {
            break;
        }
        if inside {
            lines.push(rec);
        }
    }
    substitution(lines)
}

/// The fenced text under `## Tasks`: `awk '/^## Tasks/{f=1;next}
/// f&&/^## /{exit} f&&/^[[:space:]]*```/{inb=!inb;next} f&&inb{print}'`.
fn fenced_tasks(content: &[u8]) -> Vec<u8> {
    let mut lines = Vec::new();
    let (mut inside, mut fence) = (false, false);
    for rec in records(content) {
        if rec.starts_with(b"## Tasks") {
            inside = true;
            continue;
        }
        if inside && rec.starts_with(b"## ") {
            break;
        }
        if inside {
            let start = rec.iter().position(|&b| !is_space(b)).unwrap_or(rec.len());
            if rec[start..].starts_with(b"```") {
                fence = !fence;
                continue;
            }
            if fence {
                lines.push(rec);
            }
        }
    }
    substitution(lines)
}

/// `sed 's/.*|[[:space:]]*grep/grep/'`: from the last `|`, optional
/// whitespace and `grep` onwards (BRE: the `|` is literal, no `\b`).
fn from_last_grep(line: &[u8]) -> Vec<u8> {
    for (i, _) in line.iter().enumerate().rev().filter(|(_, b)| **b == b'|') {
        let mut j = i + 1;
        while j < line.len() && is_space(line[j]) {
            j += 1;
        }
        if line[j..].starts_with(b"grep") {
            return line[j..].to_vec();
        }
    }
    line.to_vec()
}

fn warn(out: &mut Vec<u8>, head: &str, line: &[u8]) {
    out.extend_from_slice(head.as_bytes());
    out.extend_from_slice(line);
    out.push(b'\n');
}

/// The warnings of one criterion line, in bash's order (1, 3, 4, 5, 2).
fn lint_line(line: &[u8], tasks: &[u8], out: &mut Vec<u8>) {
    let observed = OBSERVE.is_match(line);
    // (1) an asserted integer literal.
    if ASSERTED_INT.is_match(line) && !observed {
        warn(out, WARN_ASSERTED, line);
    }
    // (3) more than one match demanded from a single named file.
    if MULTI_MATCH.is_match(line) {
        warn(out, WARN_MULTI, line);
    }
    // (4) a git working-tree state assertion.
    if GIT_CMD.is_match(line) && !observed && (WC_L.is_match(line) || NOTHING.is_match(line)) {
        warn(out, WARN_GIT_STATE, line);
    }
    // (5) a multi-word phrase greped against raw extracted document text.
    if EXTRACT_TOOL.is_match(line)
        && PIPE_GREP.is_match(line)
        && !LINE_JOIN.is_match(line)
        && SPACED_QUOTE.is_match(&from_last_grep(line))
    {
        warn(out, WARN_PHRASE, line);
    }
    // (2) a counting grep whose pattern is dictated by ## Tasks itself.
    if !tasks.is_empty() && contains(line, b"grep -c") {
        for outer in COUNTING_GREP.find_iter(line) {
            for quoted in QUOTED.find_iter(outer.as_bytes()) {
                let pat: Vec<u8> = quoted
                    .as_bytes()
                    .iter()
                    .copied()
                    .filter(|&b| b != b'\'')
                    .collect();
                if !pat.is_empty() && contains(tasks, &pat) {
                    out.extend_from_slice(b"  - pattern ");
                    out.extend_from_slice(&pat);
                    out.extend_from_slice(b" is also prescribed literally under ## Tasks, so following the instruction changes this count.\n    ");
                    out.extend_from_slice(line);
                    out.push(b'\n');
                }
            }
        }
    }
}

/// The text bash collects in `warns` for a task file's `content`, trailing
/// newlines stripped; empty when nothing fires.
pub fn lint_warnings(content: &[u8]) -> Vec<u8> {
    let crit = criteria_section(content);
    if crit.iter().all(|&b| is_space(b)) {
        return Vec::new();
    }
    let tasks = fenced_tasks(content);
    let mut warns = Vec::new();
    for line in crit.split(|&b| b == b'\n') {
        if matches!(line.first(), Some(b'-' | b'*')) {
            lint_line(line, &tasks, &mut warns);
        }
    }
    while warns.last() == Some(&b'\n') {
        warns.pop();
    }
    warns
}

/// Appends the `## Criteria Warnings` block to `path` when a criterion fires,
/// as bash does, and otherwise leaves the file untouched. A path that is not
/// a regular file, or cannot be read, is `Ok(())`: bash returns 0 for both.
/// Only a failed append is an error (bash's `|| true` caller ignores it).
pub fn lint_task_criteria(path: &Path) -> io::Result<()> {
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return Ok(());
    }
    let Ok(content) = std::fs::read(path) else {
        return Ok(());
    };
    let warns = lint_warnings(&content);
    if warns.iter().all(|&b| is_space(b)) {
        return Ok(());
    }
    let mut block = SECTION_HEAD.as_bytes().to_vec();
    block.extend_from_slice(&warns);
    block.push(b'\n');
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(&block)
}

/// `grep -q '^## Criteria Warnings' FILE 2>/dev/null`.
pub fn has_warnings_section(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|c| {
        c.split(|&b| b == b'\n')
            .any(|l| l.starts_with(b"## Criteria Warnings"))
    })
}
