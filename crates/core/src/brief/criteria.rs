//! The draft validator: `brief_criteria_issues` of `ai-brief`.
//!
//! Two stages, as in bash. An awk pass turns the draft into `name\titem`
//! rows (one per checklist item, joined continuation lines included, plus
//! the delimiter and missing-checklist sentinels). A `while IFS=$'\t' read
//! -r name criterion` loop then re-splits each row and runs every rule on
//! it. The rules are this function's own `grep -E` patterns, matched on
//! bytes as in the C locale; they are not the lint's.

use std::sync::LazyLock;

use regex::bytes::Regex;

use super::text::{ere, from_last_grep, is_space, records};

const INVALID: &[u8] = b"INVALID_TASK_DELIMITERS";
const MISSING: &[u8] = b"MISSING_ACCEPTANCE_CRITERIA";

const MSG_DELIMITERS: &[u8] = b": missing or malformed task delimiters.\n";
const MSG_MISSING: &[u8] = b": missing nonempty acceptance checklist.\n";
const MSG_GIT: &[u8] = b": git working-tree assertion; use execution-time preservation evidence or task-owned content checks.\n  ";
const MSG_ABBREVIATED: &[u8] =
    b": abbreviated command; provide the complete command and explicit target path.\n  ";
const MSG_PHRASE: &[u8] =
    b": phrase search on wrapped extracted text; normalize whitespace before matching.\n  ";

const BEGIN: &[u8] = b"===TASK_FILE_BEGIN: ";
const END: &[u8] = b"===TASK_FILE_END===";

static CRITERIA_HEAD: LazyLock<Regex> =
    LazyLock::new(|| ere(r"^## Acceptance Criteria[[:space:]]*$", false));
static ITEM: LazyLock<Regex> = LazyLock::new(|| ere(r"^[[:space:]]*([-*+] |[0-9]+[.)] )", false));

static GIT_CMD: LazyLock<Regex> =
    LazyLock::new(|| ere(r"\bgit[[:space:]][^`|;]*(diff|status|ls-files)\b", false));
static PIPE_GREP: LazyLock<Regex> = LazyLock::new(|| ere(r"\|[[:space:]]*grep\b", false));
static GIT_STATUS: LazyLock<Regex> =
    LazyLock::new(|| ere(r"\bgit[[:space:]][^`|;]*status\b", false));
static CLEAN: LazyLock<Regex> = LazyLock::new(|| {
    ere(
        r"is clean|must be clean|lists nothing|no output|returns nothing|is empty|shows no change|unchanged|byte-identical|diff[^`]*--(quiet|exit-code)[^`]*`[^`]*(exits? (with )?`?0|succeeds)",
        true,
    )
});
static WC_L: LazyLock<Regex> = LazyLock::new(|| ere(r"\|[[:space:]]*wc[[:space:]]+-l", false));
static ASSERTS: LazyLock<Regex> = LazyLock::new(|| ere(r"returns?|equals?|must|==|exactly", true));
static ABBREVIATED: LazyLock<Regex> =
    LazyLock::new(|| ere(r"`[^`]*[[:space:]]\.\.\.([[:space:]`]|$)", false));
static EXTRACT_GREP: LazyLock<Regex> = LazyLock::new(|| {
    ere(
        r"\b(pdftotext|catdoc|antiword)\b.*\|[[:space:]]*grep\b",
        false,
    )
});
static LINE_JOIN: LazyLock<Regex> = LazyLock::new(|| {
    ere(
        r"\btr[^|]*\\n|\bpaste[[:space:]]+-sd|\bgrep[^|]*[[:space:]]-[A-Za-z]*z|\bawk[^|]*RS=|\bsed[^|]*[[:space:]]-[A-Za-z]*z",
        false,
    )
});
static SPACED_QUOTE: LazyLock<Regex> =
    LazyLock::new(|| ere(r#"'[^']*[[:space:]][^']*'|"[^"]*[[:space:]][^"]*""#, false));

fn row(name: &[u8], item: &[u8]) -> Vec<u8> {
    [name, b"\t", item].concat()
}

/// The awk program: one `name\titem` row per line it prints.
fn awk_rows(draft: &[u8]) -> Vec<Vec<u8>> {
    let mut rows = Vec::new();
    let mut name: Vec<u8> = Vec::new();
    let mut item: Vec<u8> = Vec::new();
    let (mut active, mut criteria, mut begins, mut count) = (false, false, 0usize, 0usize);
    // `flush()`.
    let flush = |rows: &mut Vec<Vec<u8>>, name: &[u8], item: &mut Vec<u8>, count: &mut usize| {
        if !item.is_empty() {
            rows.push(row(name, item));
            *count += 1;
            item.clear();
        }
    };
    for rec in records(draft) {
        if rec.starts_with(BEGIN) {
            if active {
                rows.push(row(&name, INVALID));
            }
            begins += 1;
            let rest = &rec[BEGIN.len()..];
            name = rest.strip_suffix(b"===").unwrap_or(rest).to_vec();
            active = true;
            criteria = false;
            count = 0;
            item.clear();
            continue;
        }
        if rec.starts_with(END) {
            if !active {
                rows.push(row(b"draft", INVALID));
            }
            flush(&mut rows, &name, &mut item, &mut count);
            if active && count == 0 {
                rows.push(row(&name, MISSING));
            }
            active = false;
            criteria = false;
            continue;
        }
        if !active {
            continue;
        }
        if CRITERIA_HEAD.is_match(rec) {
            criteria = true;
            continue;
        }
        if rec.starts_with(b"## ") {
            flush(&mut rows, &name, &mut item, &mut count);
            criteria = false;
            continue;
        }
        if criteria && ITEM.is_match(rec) {
            flush(&mut rows, &name, &mut item, &mut count);
            item = rec.to_vec();
            continue;
        }
        if criteria && !item.is_empty() && rec.iter().any(|&b| !is_space(b)) {
            item.push(b' ');
            item.extend_from_slice(rec);
        }
    }
    if active || begins == 0 {
        rows.push(row(b"draft", INVALID));
    }
    rows
}

/// `IFS=$'\t' read -r name criterion` on one row: NUL bytes dropped, tabs
/// (IFS whitespace) trimmed at both ends and between the two fields; the
/// rest of the row, inner tabs included, is `criterion`.
fn read_row(row: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let line: Vec<u8> = row.iter().copied().filter(|&b| b != 0).collect();
    let start = line.iter().position(|&b| b != b'\t').unwrap_or(line.len());
    let line = &line[start..];
    let Some(tab) = line.iter().position(|&b| b == b'\t') else {
        return (line.to_vec(), Vec::new());
    };
    let name = line[..tab].to_vec();
    let mut rest = &line[tab..];
    while let [b'\t', tail @ ..] = rest {
        rest = tail;
    }
    while let [head @ .., b'\t'] = rest {
        rest = head;
    }
    (name, rest.to_vec())
}

/// `printf '%s' "$criterion" | grep -q…`: no line at all for an empty
/// criterion, so nothing matches.
fn grep(re: &Regex, criterion: &[u8]) -> bool {
    !criterion.is_empty() && re.is_match(criterion)
}

fn report(out: &mut Vec<u8>, name: &[u8], msg: &[u8], criterion: &[u8]) {
    out.extend_from_slice(name);
    out.extend_from_slice(msg);
    out.extend_from_slice(criterion);
    out.push(b'\n');
}

/// The rules on one re-split row, in bash's order.
fn check(name: &[u8], c: &[u8], out: &mut Vec<u8>) {
    if c == INVALID {
        out.extend_from_slice(name);
        out.extend_from_slice(MSG_DELIMITERS);
    }
    if c == MISSING {
        out.extend_from_slice(name);
        out.extend_from_slice(MSG_MISSING);
    }
    // Include git -C/--git-dir variants and multiline checklist items.
    // Merely saying "report" must not hide a simultaneous clean-tree demand.
    if grep(&GIT_CMD, c)
        && (((!grep(&PIPE_GREP, c) || grep(&GIT_STATUS, c)) && grep(&CLEAN, c))
            || (grep(&WC_L, c) && grep(&ASSERTS, c)))
    {
        report(out, name, MSG_GIT, c);
    }
    if grep(&ABBREVIATED, c) {
        report(out, name, MSG_ABBREVIATED, c);
    }
    if grep(&EXTRACT_GREP, c) && !grep(&LINE_JOIN, c) && grep(&SPACED_QUOTE, &from_last_grep(c)) {
        report(out, name, MSG_PHRASE, c);
    }
}

/// The stdout of bash's `brief_criteria_issues` on a draft: every printed
/// line, each `\n`-terminated; empty when the draft passes. Callers strip
/// trailing newlines where bash's `$(…)` does.
pub fn brief_criteria_issues(draft: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for r in awk_rows(draft) {
        let (name, criterion) = read_row(&r);
        check(&name, &criterion, &mut out);
    }
    out
}
