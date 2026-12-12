//! WHERE THINGS STAND: one paragraph an agent writes from the plain facts
//! and the latest report summaries, cached in `.history/<project>.md` with
//! a fingerprint of the project's task files and branch states, and
//! rewritten only when that fingerprint changes (or on `--refresh`).
//!
//! The cache is shared with bash `ai-history`: same header lines, same
//! fingerprint, same paragraph rules, so either side shows what the other
//! wrote without a call. A failed call leaves the cache bytes untouched and
//! shows the old paragraph marked STALE; no cooldown marker is ever
//! written. Text is bytes throughout (C locale, as bash's tools cut it).

use super::facts::{display, printf_b, section, when};
use super::{HistoryDeps, Palette, Project, basename};
use crate::brief::text::{is_space, records};
use crate::ctx::Ctx;
use crate::oneshot;
use crate::picker::providers_dir;
use crate::providers::limit::resets_note;
use crate::providers::load_provider;
use crate::run::io_text;
use crate::scheduled::{concat, cooldown_active};
use crate::taskfile::task_slug_from_name;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// The `prompt=` assignment of `history_generate`, around `$PROJECT` and
/// `$(history_input)`.
const PROMPT_HEAD: &str =
    r#"You are writing a short status note for a person who comes back to the project '"#;
const PROMPT_REST: &str = r#"' after some time away and has forgotten where it stands. Below are the facts of the task pipeline for this project and the summaries of its latest finished tasks.

Write ONE paragraph of at most 6 sentences and 120 words, in plain prose: no heading, no list, no markdown, no '—' character. Keep only what matters most: the person can read the full facts below your paragraph. Say, in this order: what was done most recently and why it mattered; what is in progress or queued; what is waiting on the person (a review, a merge, a decision, a command to run), naming the task or branch; and any open follow-up the summaries mention. Use task and brief names exactly as given. Use ONLY the information below: do not run commands, do not read files, do not guess. If nothing is in progress or waiting, say so plainly.

"#;

/// `HISTORY_TIMEOUT_MIN`.
const TIMEOUT_MIN: u64 = 5;
/// `HISTORY_REPORTS`: the finished tasks whose summaries the prompt carries.
const REPORTS: usize = 8;
/// `head -c 2500` on each summary.
const SUMMARY_CAP: usize = 2500;
/// `fold -s -w 78`.
const FOLD_WIDTH: usize = 78;

/// The prompt: `project` and the input as `$(history_input)` leaves it.
pub fn prompt(project: &str, input: &[u8]) -> Vec<u8> {
    [
        PROMPT_HEAD.as_bytes(),
        project.as_bytes(),
        PROMPT_REST.as_bytes(),
        input,
    ]
    .concat()
}

/// `history_fingerprint`: the `sha256sum` hex of the sorted paths of the
/// project's done, queued, review and backlog task files (one merged byte
/// sort; with none at all, `printf '%s\n'` still prints one newline), then
/// the plain facts' lines starting `  branch `.
pub fn fingerprint(p: &Project, facts_plain: &[u8]) -> String {
    let mut paths: Vec<&[u8]> = [&p.done, &p.queued, &p.review, &p.backlog]
        .into_iter()
        .flatten()
        .map(|f| f.as_os_str().as_bytes())
        .collect();
    if paths.is_empty() {
        paths.push(b"");
    }
    paths.sort();
    let mut h = Sha256::new();
    for path in paths {
        h.update(path);
        h.update(b"\n");
    }
    let mut facts = facts_plain.to_vec();
    facts.push(b'\n');
    for line in records(&facts) {
        if line.starts_with(b"  branch ") {
            h.update(line);
            h.update(b"\n");
        }
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// `awk '/^## Summary/{s=1; next} s && /^## /{exit} s' | head -c 2500`.
fn summary(report: &[u8], buf: &mut Vec<u8>) {
    let mut out = Vec::new();
    let mut s = false;
    for line in records(report) {
        if line.starts_with(b"## Summary") {
            s = true;
        } else if s && line.starts_with(b"## ") {
            break;
        } else if s {
            out.extend_from_slice(line);
            out.push(b'\n');
            if out.len() >= SUMMARY_CAP {
                break;
            }
        }
    }
    out.truncate(SUMMARY_CAP);
    buf.extend_from_slice(&out);
}

/// `ls "$DONE_DIR"/*_"$slug".md | sort | tail -n 1`: the last report of a
/// slug in `done/` (a dotfile is not matched by `*`).
fn last_report(ctx: &Ctx, slug: &str) -> Option<PathBuf> {
    let want = format!("_{slug}.md");
    let dir = ctx.tree.done();
    let mut names: Vec<Vec<u8>> = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.file_name().as_bytes().to_vec())
        .filter(|n| !n.starts_with(b".") && n.ends_with(want.as_bytes()))
        .collect();
    names.sort();
    let name = names.pop()?;
    Some(concat(&dir, std::ffi::OsStr::from_bytes(&name)))
}

/// `history_input`: the plain facts, then the summaries of the newest
/// finished tasks and of each review task's last report.
fn input(ctx: &Ctx, p: &Project, facts_plain: &[u8]) -> Vec<u8> {
    let mut buf = facts_plain.to_vec();
    buf.push(b'\n');
    buf.extend_from_slice(b"\n=== LATEST REPORT SUMMARIES (newest first) ===\n");
    let mut done: Vec<&PathBuf> = p.done.iter().collect();
    done.sort_by(|a, b| b.as_os_str().as_bytes().cmp(a.as_os_str().as_bytes()));
    for f in done.into_iter().take(REPORTS) {
        let path = f.as_os_str().as_bytes();
        let stem = path.strip_suffix(b".task.md").unwrap_or(path);
        let report = PathBuf::from(std::ffi::OsStr::from_bytes(&[stem, b".md"].concat()));
        buf.extend_from_slice(b"\n--- ");
        buf.extend_from_slice(&display(f));
        buf.extend_from_slice(b" (");
        buf.extend_from_slice(&when(basename(f)));
        buf.extend_from_slice(b") ---\n");
        summary(&fs::read(&report).unwrap_or_default(), &mut buf);
    }
    for f in &p.review {
        let slug = task_slug_from_name(&String::from_utf8_lossy(basename(f)));
        let Some(report) = last_report(ctx, &slug).filter(|r| !r.is_dir()) else {
            continue;
        };
        buf.extend_from_slice(format!("\n--- {slug} (FAILED, in review/) ---\n").as_bytes());
        summary(&fs::read(&report).unwrap_or_default(), &mut buf);
    }
    buf
}

/// The answer as `history_generate` keeps it: blank lines dropped, lines
/// joined by spaces, every whitespace run one space, trimmed.
fn normalise(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    for &b in raw.iter().filter(|&&b| b != 0) {
        if is_space(b) {
            if out.last() != Some(&b' ') {
                out.push(b' ');
            }
        } else {
            out.push(b);
        }
    }
    let start = usize::from(out.first() == Some(&b' '));
    if out.len() > start && out.last() == Some(&b' ') {
        out.pop();
    }
    out[start..].to_vec()
}

/// `history_runner`, else `default_runner`, else empty.
fn runner(ctx: &Ctx) -> String {
    [ctx.cfg.get("history_runner"), ctx.cfg.get("default_runner")]
        .into_iter()
        .flatten()
        .find(|v| !v.is_empty())
        .unwrap_or("")
        .to_owned()
}

/// `history_generate`: the paragraph, or the reason it could not be
/// written (the last line bash's generator prints on stderr).
fn generate(
    ctx: &Ctx,
    p: &Project,
    facts_plain: &[u8],
    runner: &str,
    deps: &HistoryDeps,
) -> Result<Vec<u8>, String> {
    if runner.is_empty() {
        return Err("no history_runner or default_runner in config".to_owned());
    }
    if cooldown_active(ctx, runner, SystemTime::from((deps.now)())) {
        return Err(format!("runner '{runner}' is in auth cooldown"));
    }
    let Ok(provider) = load_provider(
        runner,
        Some(&providers_dir(ctx)),
        &ctx.cfg,
        ctx.cli_path.as_deref(),
    ) else {
        return Err(format!("runner '{runner}' has no usable provider"));
    };
    let model = provider.model_alias(ctx.cfg.get("history_model").unwrap_or(""));
    // `$(history_input)`: NULs dropped (bash's warning goes to the
    // generator's stderr, which is shown only when it fails, and then its
    // last line is never the warning), trailing newlines stripped.
    let mut input = input(ctx, p, facts_plain);
    input.retain(|&b| b != 0);
    while input.last() == Some(&b'\n') {
        input.pop();
    }
    let prompt = String::from_utf8_lossy(&prompt(&p.name, &input)).into_owned();
    let timeout = Duration::from_secs(TIMEOUT_MIN * 60);
    let now = || SystemTime::from((deps.now)());
    let answer = oneshot::call(
        provider.as_ref(),
        prompt,
        model,
        timeout,
        &now,
        deps.local_time,
    )
    .map_err(|e| format!("{runner}: {}", io_text(&e)))?;
    if answer.auth {
        return Err(format!("auth failure on runner '{runner}'"));
    }
    if let Some(l) = &answer.limit {
        let note = resets_note(l, deps.local_time);
        return Err(format!("runner '{runner}' hit its usage limit ({note})"));
    }
    if answer.rc == 124 {
        return Err(format!("timed out after {TIMEOUT_MIN}m"));
    }
    let text = normalise(&answer.raw);
    if text.is_empty() {
        return Err(format!("empty answer (exit {})", answer.rc));
    }
    Ok(text)
}

/// `cache_field`: the value of the first `<key>: ` line of the header
/// (`sed -n "s/^<key>: //p; /^$/q" | head -n 1`).
fn cache_field(cache: &[u8], key: &str) -> Vec<u8> {
    let prefix = format!("{key}: ");
    for line in records(cache) {
        if let Some(v) = line.strip_prefix(prefix.as_bytes()) {
            return v.to_vec();
        }
        if line.is_empty() {
            break;
        }
    }
    Vec::new()
}

/// `cache_text`: `sed '1,/^$/d'`, everything after the first blank line
/// that follows line 1 (line 1 itself is never the end of the range);
/// nothing when there is none.
fn cache_text(cache: &[u8]) -> &[u8] {
    let Some(nl) = cache.iter().position(|&b| b == b'\n') else {
        return b"";
    };
    let mut pos = nl + 1;
    while pos < cache.len() {
        if cache[pos] == b'\n' {
            return &cache[pos + 1..];
        }
        match cache[pos..].iter().position(|&b| b == b'\n') {
            Some(n) => pos += n + 1,
            None => break,
        }
    }
    b""
}

/// GNU `fold`'s column rule (bytes, C locale).
fn adjust_column(column: usize, c: u8) -> usize {
    match c {
        0x08 => column.saturating_sub(1),
        b'\r' => 0,
        b'\t' => column + 8 - column % 8,
        _ => column + 1,
    }
}

/// `fold -s -w <width>`, GNU's loop: a line that would pass `width` breaks
/// after its last blank (the blank stays on the line), else at `width`.
pub(crate) fn fold(text: &[u8], width: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + text.len() / width + 1);
    let mut line: Vec<u8> = Vec::new();
    let mut column = 0;
    for &c in text {
        if c == b'\n' {
            line.push(c);
            out.append(&mut line);
            column = 0;
            continue;
        }
        loop {
            column = adjust_column(column, c);
            if column <= width {
                line.push(c);
                break;
            }
            if let Some(blank) = line.iter().rposition(|&b| b == b' ' || b == b'\t') {
                let rest = line.split_off(blank + 1);
                out.append(&mut line);
                out.push(b'\n');
                line = rest;
                column = line.iter().fold(0, |col, &b| adjust_column(col, b));
                continue;
            }
            if line.is_empty() {
                line.push(c);
                break;
            }
            out.append(&mut line);
            out.push(b'\n');
            column = 0;
        }
    }
    out.append(&mut line);
    out
}

/// `sed 's/^/  /'`: every line indented by two spaces (a last line with
/// no newline too).
fn indent(text: &[u8], buf: &mut Vec<u8>) {
    for line in records(text) {
        buf.extend_from_slice(b"  ");
        buf.extend_from_slice(line);
        buf.push(b'\n');
    }
    if !text.is_empty() && !text.ends_with(b"\n") {
        buf.pop();
    }
}

/// Writes the paragraph through a dotfile temp in `.history/`, then a
/// rename (`mktemp` gives it mode 0600, which the rename keeps).
fn write_cache(
    ctx: &Ctx,
    p: &Project,
    fp: &str,
    runner: &str,
    text: &[u8],
    deps: &HistoryDeps,
) -> std::io::Result<()> {
    let dir = ctx.tree.history();
    fs::create_dir_all(&dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!(".{}.", p.name))
        .rand_bytes(6)
        .tempfile_in(&dir)?;
    let model = ctx
        .cfg
        .get("history_model")
        .filter(|m| !m.is_empty())
        .unwrap_or("default");
    let mut body = format!(
        "fingerprint: {fp}\nwritten: {}\ntasks: {}\nrunner: {runner}\nmodel: {model}\n\n",
        (deps.now)().format("%Y-%m-%d %H:%M"),
        p.done.len()
    )
    .into_bytes();
    body.extend_from_slice(text);
    body.push(b'\n');
    tmp.write_all(&body)?;
    tmp.persist(concat(&dir, format!("{}.md", p.name)))
        .map_err(|e| e.error)?;
    Ok(())
}

/// `show_where_things_stand`: refreshes the cache when the fingerprint
/// changed (or `refresh`), then prints the section in `deps.palette`.
/// `Err(status)` where bash's errexit ends the script: a cache it cannot
/// read (`sed`, status 2), or a `.history/` it cannot write (`mkdir`,
/// `mktemp`, status 1); one line on `err` says why.
pub fn show(
    ctx: &Ctx,
    p: &Project,
    facts_plain: &[u8],
    refresh: bool,
    deps: &HistoryDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), u8> {
    let pal: &Palette = deps.palette;
    let cache = concat(&ctx.tree.history(), format!("{}.md", p.name));
    let read = |err: &mut dyn Write| -> Result<Vec<u8>, u8> {
        if !cache.is_file() {
            return Ok(Vec::new());
        }
        fs::read(&cache).map_err(|e| {
            let _ = writeln!(
                err,
                "ai-history: cannot read {}: {}",
                cache.display(),
                io_text(&e)
            );
            2
        })
    };
    let fp = fingerprint(p, facts_plain);
    let mut old_fp = cache_field(&read(err)?, "fingerprint");
    let mut why = String::new();
    if refresh || fp.as_bytes() != old_fp.as_slice() {
        let runner = runner(ctx);
        if deps.stderr_tty {
            let _ = writeln!(
                err,
                "{}writing the summary with {runner}...{}",
                pal.dim, pal.reset
            );
        }
        match generate(ctx, p, facts_plain, &runner, deps) {
            Ok(text) => {
                if let Err(e) = write_cache(ctx, p, &fp, &runner, &text, deps) {
                    let _ = writeln!(
                        err,
                        "ai-history: cannot write {}: {}",
                        ctx.tree.history().display(),
                        io_text(&e)
                    );
                    return Err(1);
                }
                old_fp = fp.clone().into_bytes();
            }
            Err(w) => why = w,
        }
    }
    let why = if why.is_empty() {
        "unknown error"
    } else {
        why.as_str()
    };

    let mut buf = Vec::new();
    section(&mut buf, pal, b"WHERE THINGS STAND");
    if !cache.is_file() {
        let line = format!("  {}no summary yet: {why}{}\n", pal.yellow, pal.reset);
        buf.extend_from_slice(line.as_bytes());
        let _ = out.write_all(&buf);
        return Ok(());
    }
    let bytes = fs::read(&cache).unwrap_or_default();
    let mut note = [
        b"written ".as_slice(),
        &cache_field(&bytes, "written"),
        b", from ",
        &cache_field(&bytes, "tasks"),
        b" finished tasks",
    ]
    .concat();
    if old_fp != fp.as_bytes() {
        note = [
            pal.yellow.as_bytes(),
            b"STALE",
            pal.reset.as_bytes(),
            pal.dim.as_bytes(),
            b", ",
            &note,
            b"; could not refresh: ",
            why.as_bytes(),
        ]
        .concat();
    }
    let head = [b"  ", pal.dim.as_bytes(), b"("].concat();
    let tail = [b")", pal.reset.as_bytes(), b"\n"].concat();
    printf_b(&mut buf, &head, &note, &tail);
    indent(&fold(cache_text(&bytes), FOLD_WIDTH), &mut buf);
    let _ = out.write_all(&buf);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_like_gnu() {
        let a78 = "a".repeat(78);
        assert_eq!(
            fold(format!("{a78} next word\n").as_bytes(), 78),
            format!("{a78}\n next word\n").as_bytes()
        );
        let b80 = "b".repeat(80);
        assert_eq!(
            fold(format!("aaa {b80} bbb\n").as_bytes(), 78),
            format!("aaa \n{}\nbb bbb\n", "b".repeat(78)).as_bytes()
        );
        let c75 = "c".repeat(75);
        assert_eq!(
            fold(format!("x\ty\tz {c75}\n").as_bytes(), 78),
            format!("x\ty\tz \n{c75}\n").as_bytes()
        );
        assert_eq!(fold(b"ab\x08c\rdef", 3), b"ab\x08c\rdef");
        assert_eq!(fold(b"no newline at end", 5), b"no \nnewli\nne \nat \nend");
    }

    #[test]
    fn indent_like_sed() {
        let mut b = Vec::new();
        indent(b"no \nnewli\nne", &mut b);
        assert_eq!(b, b"  no \n  newli\n  ne");
        let mut b = Vec::new();
        indent(b"x\n\n", &mut b);
        assert_eq!(b, b"  x\n  \n");
    }

    #[test]
    fn cache_text_like_sed_range() {
        assert_eq!(cache_text(b"l1\n\nbody1\nbody2\n"), b"body1\nbody2\n");
        assert_eq!(cache_text(b"\nh2\n\nbody\n"), b"body\n");
        assert_eq!(cache_text(b"h1\nh2\nbody\n"), b"");
        assert_eq!(cache_text(b"h1\r\n\r\nbody\r\n"), b"");
        assert_eq!(cache_text(b"h1"), b"");
        assert_eq!(cache_text(b"h1\n\n"), b"");
    }

    #[test]
    fn cache_field_stops_at_the_blank_line() {
        let c = b"fingerprint: a\nfingerprint: b\n\nwritten: c\n";
        assert_eq!(cache_field(c, "fingerprint"), b"a");
        assert_eq!(cache_field(c, "written"), b"");
        assert_eq!(cache_field(b"\nfingerprint: c\n", "fingerprint"), b"");
    }

    #[test]
    fn normalise_like_sed_tr() {
        assert_eq!(normalise(b"  a\n\n \t\nb  c \r\n\n"), b"a b c");
        assert_eq!(normalise(b" \n\t "), b"");
        assert_eq!(normalise(b"x\0y"), b"xy");
    }
}
