//! The facts of `ai-history`, in bash's exact `printf` layouts: the
//! project list, the header line, and one project's NOW, RECENT and
//! BRIEFS. Widths pad bytes, cuts cut bytes (C locale).

use super::{Palette, Project, Rows, Where, basename};
use crate::brief::text::{is_space, records};
use crate::ctx::Ctx;
use crate::project::project_files;
use crate::taskfile::field_file;
use crate::worktree::{git_bytes, worktree_action_read_only, worktree_key};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Suggestions named in NOW (`SUGGEST_SHOWN`).
const SUGGEST_SHOWN: usize = 5;
/// Briefs listed in BRIEFS.
const BRIEFS_SHOWN: usize = 10;

/// `printf '%-<w>s'`: `s` padded with spaces to `w` bytes.
fn pad(buf: &mut Vec<u8>, s: &[u8], w: usize) {
    buf.extend_from_slice(s);
    buf.resize(buf.len() + w.saturating_sub(s.len()), b' ');
}

/// `printf '%b'`: backslash escapes expanded as `echo -e` does. `true`
/// when a `\c` ended all output.
fn percent_b(buf: &mut Vec<u8>, s: &[u8]) -> bool {
    let mut i = 0;
    while i < s.len() {
        if s[i] != b'\\' || i + 1 == s.len() {
            buf.push(s[i]);
            i += 1;
            continue;
        }
        let c = s[i + 1];
        i += 2;
        let simple = match c {
            b'a' => Some(7),
            b'b' => Some(8),
            b'e' | b'E' => Some(0x1b),
            b'f' => Some(0x0c),
            b'n' => Some(b'\n'),
            b'r' => Some(b'\r'),
            b't' => Some(b'\t'),
            b'v' => Some(0x0b),
            b'\\' => Some(b'\\'),
            _ => None,
        };
        if let Some(b) = simple {
            buf.push(b);
            continue;
        }
        match c {
            b'c' => return true,
            b'0'..=b'7' => {
                // `\0` takes up to three more octal digits, `\1`-`\7` up
                // to two more (`\101` is `A`); the value wraps to a byte.
                let (first, more) = if c == b'0' {
                    (0, 3)
                } else {
                    (u32::from(c - b'0'), 2)
                };
                let n = s[i..]
                    .iter()
                    .take(more)
                    .take_while(|b| (b'0'..=b'7').contains(b))
                    .count();
                let v = s[i..i + n]
                    .iter()
                    .fold(first, |v, &d| v * 8 + u32::from(d - b'0'));
                buf.push(v as u8);
                i += n;
            }
            b'x' => {
                let n = s[i..]
                    .iter()
                    .take(2)
                    .take_while(|b| b.is_ascii_hexdigit())
                    .count();
                if n == 0 {
                    buf.extend_from_slice(b"\\x");
                } else {
                    let h = std::str::from_utf8(&s[i..i + n]).unwrap();
                    buf.push(u8::from_str_radix(h, 16).unwrap());
                    i += n;
                }
            }
            b'u' | b'U' => {
                let max = if c == b'u' { 4 } else { 8 };
                let n = s[i..]
                    .iter()
                    .take(max)
                    .take_while(|b| b.is_ascii_hexdigit())
                    .count();
                let h = std::str::from_utf8(&s[i..i + n]).unwrap();
                match u32::from_str_radix(h, 16).ok().and_then(char::from_u32) {
                    Some(ch) if n > 0 => {
                        let mut tmp = [0u8; 4];
                        buf.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
                        i += n;
                    }
                    _ => buf.extend_from_slice(&[b'\\', c]),
                }
            }
            _ => buf.extend_from_slice(&[b'\\', c]),
        }
    }
    false
}

/// One `printf` with a `%b` argument: `head`, then `arg` expanded, then
/// `tail` (unless `\c` stopped all further output).
pub(super) fn printf_b(buf: &mut Vec<u8>, head: &[u8], arg: &[u8], tail: &[u8]) {
    buf.extend_from_slice(head);
    if !percent_b(buf, arg) {
        buf.extend_from_slice(tail);
    }
}

/// One `printf` line ending in a `%b` argument.
fn line_b(buf: &mut Vec<u8>, head: &[u8], arg: &[u8]) {
    printf_b(buf, head, arg, b"\n");
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// `${x/#"$HOME"/\~}`.
fn tilde(x: &[u8], home: &Path) -> Vec<u8> {
    let home = home.as_os_str().as_bytes();
    match x.strip_prefix(home) {
        Some(rest) => cat(&[b"~", rest]),
        None => x.to_vec(),
    }
}

/// `[0-9]{n}` at `b[at..]`.
fn digits(b: &[u8], at: usize, n: usize) -> bool {
    b.get(at..at + n)
        .is_some_and(|d| d.iter().all(u8::is_ascii_digit))
}

/// `^[0-9]{4}-[0-9]{2}-[0-9]{2}_`: its length.
fn date_prefix(b: &[u8]) -> Option<usize> {
    let ok = digits(b, 0, 4)
        && b.get(4) == Some(&b'-')
        && digits(b, 5, 2)
        && b.get(7) == Some(&b'-')
        && digits(b, 8, 2)
        && b.get(10) == Some(&b'_');
    ok.then_some(11)
}

/// `[0-9]{2}-[0-9]{2}_` at `b[at..]`.
fn time_at(b: &[u8], at: usize) -> bool {
    digits(b, at, 2)
        && b.get(at + 2) == Some(&b'-')
        && digits(b, at + 3, 2)
        && b.get(at + 5) == Some(&b'_')
}

/// `_display`: `2026-10-30_11-19_2026-10-30_some-task.task.md` ->
/// `some-task`.
pub(crate) fn display(path: &Path) -> Vec<u8> {
    let name = basename(path);
    let mut s = name
        .strip_suffix(b".task.md")
        .or_else(|| name.strip_suffix(b".md"))
        .unwrap_or(name);
    if let Some(n) = date_prefix(s) {
        s = &s[if time_at(s, n) { n + 6 } else { n }..];
    }
    if let Some(n) = date_prefix(s) {
        s = &s[n..];
    }
    s.to_vec()
}

/// `_when` of a basename: `10-30 11:19`, `10-30` and six spaces when the
/// name has no time, else nothing.
pub(crate) fn when(name: &[u8]) -> Vec<u8> {
    if date_prefix(name).is_none() {
        return Vec::new();
    }
    let day = &name[5..10];
    if time_at(name, 11) {
        cat(&[day, b" ", &name[11..13], b":", &name[14..16]])
    } else {
        cat(&[day, b"      "])
    }
}

/// `_section`.
pub(super) fn section(buf: &mut Vec<u8>, pal: &Palette, title: &[u8]) {
    buf.extend_from_slice(&cat(&[
        b"\n",
        pal.bold.as_bytes(),
        pal.cyan.as_bytes(),
        title,
        pal.reset.as_bytes(),
        b"\n",
    ]));
}

/// awk `NF` (default `FS`): a byte other than space and tab.
pub(super) fn has_field(line: &[u8]) -> bool {
    line.iter().any(|&b| b != b' ' && b != b'\t')
}

/// The first non-blank line under the first `heading` (a prefix match),
/// up to the next `## `; with `fences`, lines starting ```` ``` ```` are
/// skipped.
fn first_line_under<'a>(c: &'a [u8], heading: &[u8], fences: bool) -> Option<&'a [u8]> {
    let mut f = false;
    for line in records(c) {
        if line.starts_with(heading) {
            f = true;
        } else if f && line.starts_with(b"## ") {
            return None;
        } else if f && fences && line.starts_with(b"```") {
            continue;
        } else if f && has_field(line) {
            return Some(line);
        }
    }
    None
}

/// `s/^[[:space:]]*([-*]|[0-9]+\.)[[:space:]]+//`.
fn strip_bullet(line: &[u8]) -> &[u8] {
    let mut i = line.iter().take_while(|&&b| is_space(b)).count();
    match line.get(i) {
        Some(b'-' | b'*') => i += 1,
        Some(d) if d.is_ascii_digit() => {
            i += line[i..].iter().take_while(|b| b.is_ascii_digit()).count();
            if line.get(i) != Some(&b'.') {
                return line;
            }
            i += 1;
        }
        _ => return line,
    }
    let n = line[i..].iter().take_while(|&&b| is_space(b)).count();
    if n == 0 { line } else { &line[i + n..] }
}

/// `s/<pat>//g`, left to right, non-overlapping.
fn remove_all(s: &[u8], pat: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with(pat) {
            i += pat.len();
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

/// `_first_sentence`: the subject of the report's `## Suggested Commit
/// Message`, else the first line of its `## Summary`; bullet and markup
/// dropped, cut after the first sentence, at most 110 bytes (107 and
/// `...`).
pub(crate) fn first_sentence(report: &Path) -> Vec<u8> {
    let Ok(c) = fs::read(report) else {
        return Vec::new();
    };
    let line = first_line_under(&c, b"## Suggested Commit Message", true)
        .or_else(|| first_line_under(&c, b"## Summary", false))
        .unwrap_or(b"");
    let line = remove_all(&remove_all(strip_bullet(line), b"**"), b"`");
    let end = line
        .windows(2)
        .position(|w| matches!(w[0], b'.' | b'!' | b'?') && is_space(w[1]))
        .map_or(line.len(), |i| i + 1);
    let mut line = line[..end].to_vec();
    if line.len() > 110 {
        line.truncate(107);
        line.extend_from_slice(b"...");
    }
    line
}

/// The project list: one line per project file, the most recently
/// finished first. Always 0.
pub fn list(ctx: &Ctx, rows: &Rows, pal: &Palette, out: &mut dyn Write) -> u8 {
    if !ctx.tree.projects().is_dir() {
        return 0;
    }
    let mut last_done: HashMap<&str, &[u8]> = HashMap::new();
    let mut n_open: HashMap<&str, usize> = HashMap::new();
    for ((p, place), path) in rows.projects.iter().zip(&rows.wheres).zip(&rows.paths) {
        match place {
            Where::Done => {
                let b = basename(path);
                let last = last_done.entry(p).or_default();
                if b > *last {
                    *last = b;
                }
            }
            Where::Inbox | Where::Run | Where::Review => *n_open.entry(p).or_default() += 1,
            _ => {}
        }
    }
    let mut lines: Vec<(Vec<u8>, String)> = project_files(&ctx.tree)
        .into_iter()
        .map(|(p, _)| {
            let last = last_done.get(p.as_str()).copied().unwrap_or(b"");
            let last = if last.is_empty() { b"0" } else { last };
            (last.to_vec(), p)
        })
        .collect();
    if lines.is_empty() {
        return 0;
    }
    // `sort -r` on "<last>\t<project>".
    lines.sort_by(|a, b| {
        let line = |(l, p): &(Vec<u8>, String)| cat(&[l, b"\t", p.as_bytes()]);
        line(b).cmp(&line(a))
    });
    let mut buf = pal.dim.as_bytes().to_vec();
    pad(&mut buf, b"PROJECT", 24);
    buf.extend_from_slice(b"  ");
    pad(&mut buf, b"LAST DONE", 12);
    buf.extend_from_slice(b"  OPEN");
    buf.extend_from_slice(pal.reset.as_bytes());
    buf.push(b'\n');
    for (last, p) in &lines {
        let when = if last == b"0" {
            b"never".to_vec()
        } else {
            when(last)
        };
        let open = n_open.get(p.as_str()).copied().unwrap_or(0);
        let open = if open > 0 {
            format!("{}{open}{}", pal.yellow, pal.reset)
        } else {
            open.to_string()
        };
        let mut head = Vec::new();
        pad(&mut head, p.as_bytes(), 24);
        head.extend_from_slice(b"  ");
        pad(&mut head, &when, 12);
        head.extend_from_slice(b"  ");
        line_b(&mut buf, &head, open.as_bytes());
    }
    let _ = out.write_all(&buf);
    0
}

/// The project's first line: its name, working directory (`~` for
/// `$HOME`) and, for a worktree project, the isolation and base.
pub fn print_header(ctx: &Ctx, p: &Project, pal: &Palette, out: &mut dyn Write) {
    let wd =
        p.wd.as_ref()
            .map(|w| w.as_os_str().as_bytes())
            .unwrap_or(b"");
    let mut info = tilde(wd, &ctx.home);
    if p.iso == "worktree" {
        info.extend_from_slice(b"   worktree isolation");
        if !p.base.is_empty() {
            info.extend_from_slice(format!(", base {}", p.base).as_bytes());
        }
    }
    let buf = cat(&[
        pal.bold.as_bytes(),
        p.name.as_bytes(),
        pal.reset.as_bytes(),
        b"   ",
        pal.dim.as_bytes(),
        &info,
        pal.reset.as_bytes(),
        b"\n",
    ]);
    let _ = out.write_all(&buf);
}

/// `git -C <dir> <args>`, stdout with trailing newlines dropped; `None`
/// on any failure. `optional_locks` false is bash's `GIT_OPTIONAL_LOCKS=0`.
fn git(dir: &Path, args: &[&str], optional_locks: bool) -> Option<Vec<u8>> {
    let mut v = git_bytes(dir, args, optional_locks)?;
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    Some(v)
}

/// The worktree keys of `files`, counted (`worktree_key`; a task with no
/// key is not counted).
fn key_counts(files: &[PathBuf]) -> HashMap<String, usize> {
    let mut m = HashMap::new();
    for f in files {
        let c = fs::read(f)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        if let Some(k) = worktree_key(f, &c) {
            *m.entry(k).or_default() += 1;
        }
    }
    m
}

/// The brief branches of a worktree project, with `worktree_action`'s
/// next step. A relative working directory is never resolved (bash would
/// read it against its own working directory).
fn branches(p: &Project, pal: &Palette, buf: &mut Vec<u8>) {
    let Some(wd) = p.wd.as_ref().filter(|w| w.is_absolute()) else {
        return;
    };
    let top = git(wd, &["rev-parse", "--show-toplevel"], true).unwrap_or_default();
    if top.is_empty() {
        return;
    }
    let top = PathBuf::from(OsString::from_vec(top));
    let live = key_counts(&p.queued);
    let rev = key_counts(&p.review);
    let refs = git(
        &top,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/ai/",
        ],
        false,
    )
    .unwrap_or_default();
    for line in refs.split(|&b| b == b'\n') {
        let line = line.strip_prefix(b"ai/").unwrap_or(line);
        let key = String::from_utf8_lossy(line.trim_ascii()).into_owned();
        if key.is_empty() {
            continue;
        }
        let kbase = brief_base(p, &key);
        let action = worktree_action_read_only(
            &top,
            &key,
            &kbase,
            live.get(&key).copied().unwrap_or(0),
            rev.get(&key).copied().unwrap_or(0),
        );
        let (colour, text) = match action {
            "fix" => (&pal.red, "✗ a task failed review".to_owned()),
            "commit" => (
                &pal.yellow,
                "⚠ uncommitted changes, no task left".to_owned(),
            ),
            "merge" => (
                &pal.yellow,
                format!("⇢ ready to merge into {kbase}: git merge ai/{key}"),
            ),
            "prune" => (
                &pal.dim,
                "· finished, worktree removed by the next sweep".to_owned(),
            ),
            "wait" => (&pal.dim, "⏳ tasks still to run".to_owned()),
            _ => continue,
        };
        let head = format!("  branch ai/{key}  ");
        let arg = format!("{colour}{text}{}", pal.reset);
        line_b(buf, head.as_bytes(), arg.as_bytes());
    }
}

/// `brief_base`: the brief's own `## Base Branch`, else the project's,
/// else `HEAD`. A relative brief path is not read.
fn brief_base(p: &Project, key: &str) -> String {
    let b = p
        .briefs
        .get(key.as_bytes())
        .map(|b| PathBuf::from(OsString::from_vec(b.path.clone())))
        .filter(|path| path.is_absolute())
        .map(|path| field_file(&path, "Base Branch").replace('`', ""))
        .unwrap_or_default();
    if !b.is_empty() {
        b
    } else if !p.base.is_empty() {
        p.base.clone()
    } else {
        "HEAD".to_owned()
    }
}

/// `ls -t`: newest first, ties by name.
fn newest_first(files: &[PathBuf]) -> Vec<&PathBuf> {
    let mtime = |p: &Path| {
        fs::metadata(p).map_or(0i128, |m| {
            i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec())
        })
    };
    let mut v: Vec<(i128, &PathBuf)> = files.iter().map(|f| (mtime(f), f)).collect();
    v.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.as_os_str().as_bytes().cmp(b.1.as_os_str().as_bytes()))
    });
    v.into_iter().map(|(_, f)| f).collect()
}

/// A suggestion's title: its first `# ` line, else its name.
fn suggestion_title(f: &Path) -> Vec<u8> {
    let title = fs::read(f)
        .ok()
        .and_then(|c| {
            c.split(|&b| b == b'\n')
                .find(|l| l.starts_with(b"# "))
                .map(|l| l[2..].to_vec())
        })
        .unwrap_or_default();
    if !title.is_empty() {
        return title;
    }
    let name = basename(f);
    match name.strip_suffix(b".md") {
        Some(stem) if !stem.is_empty() => stem.to_vec(),
        _ => name.to_vec(),
    }
}

/// NOW, RECENT and BRIEFS of one project, in `pal`'s colours. `recent`
/// finished tasks are listed; `recent_raw` is how the heading names them.
pub fn print_facts(
    ctx: &Ctx,
    p: &Project,
    recent: usize,
    recent_raw: &str,
    pal: &Palette,
    out: &mut dyn Write,
) {
    let (dim, reset) = (pal.dim.as_bytes(), pal.reset.as_bytes());
    let mut buf = Vec::new();
    section(&mut buf, pal, b"NOW");
    buf.extend_from_slice(
        format!(
            "  queued {} · in review {} · awaiting your review {} · suggestions {}\n",
            p.queued.len(),
            p.review.len(),
            p.backlog.len(),
            p.suggestions.len()
        )
        .as_bytes(),
    );
    for f in &p.review {
        buf.extend_from_slice(&cat(&[
            b"  ",
            pal.red.as_bytes(),
            "✗".as_bytes(),
            reset,
            b" ",
            &display(f),
            b"  ",
            dim,
            b"(failed, in review/)",
            reset,
            b"\n",
        ]));
    }
    let run_dir = ctx.tree.run();
    for f in &p.queued {
        let state: &[u8] = if f.parent() == Some(run_dir.as_path()) {
            b"running"
        } else {
            b"queued"
        };
        buf.extend_from_slice(&cat(&[
            b"  ",
            dim,
            "⏳".as_bytes(),
            reset,
            b" ",
            &display(f),
            b"  ",
            dim,
            b"(",
            state,
            b")",
            reset,
            b"\n",
        ]));
    }
    for f in &p.backlog {
        buf.extend_from_slice(&cat(&[
            b"  ",
            pal.yellow.as_bytes(),
            "●".as_bytes(),
            reset,
            b" ",
            &display(f),
            b"  ",
            dim,
            b"(waiting for your review in backlog-for-review/)",
            reset,
            b"\n",
        ]));
    }
    if !p.suggestions.is_empty() {
        for f in newest_first(&p.suggestions).into_iter().take(SUGGEST_SHOWN) {
            buf.extend_from_slice(&cat(&[
                b"  ",
                dim,
                "›".as_bytes(),
                reset,
                b" ",
                &suggestion_title(f),
                b"  ",
                dim,
                b"(suggestion)",
                reset,
                b"\n",
            ]));
        }
        if p.suggestions.len() > SUGGEST_SHOWN {
            let dir = tilde(ctx.tree.suggestions().as_os_str().as_bytes(), &ctx.home);
            buf.extend_from_slice(&cat(&[
                b"  ",
                dim,
                format!("  … and {} more in ", p.suggestions.len() - SUGGEST_SHOWN).as_bytes(),
                &dir,
                b"/",
                reset,
                b"\n",
            ]));
        }
    }
    if p.iso == "worktree" {
        branches(p, pal, &mut buf);
    }

    section(
        &mut buf,
        pal,
        format!("RECENT   (last {recent_raw} finished)").as_bytes(),
    );
    if p.done.is_empty() {
        buf.extend_from_slice(&cat(&[b"  ", dim, b"nothing finished yet", reset, b"\n"]));
    } else {
        let mut done: Vec<&PathBuf> = p.done.iter().collect();
        done.sort_by(|a, b| b.as_os_str().as_bytes().cmp(a.as_os_str().as_bytes()));
        for f in done.into_iter().take(recent) {
            let path = f.as_os_str().as_bytes();
            let stem = path.strip_suffix(b".task.md").unwrap_or(path);
            let report = PathBuf::from(OsString::from_vec(cat(&[stem, b".md"])));
            buf.extend_from_slice(&cat(&[b"  ", &when(basename(f)), b"  "]));
            buf.extend_from_slice(&cat(&[pal.green.as_bytes(), "✓".as_bytes(), reset, b" "]));
            pad(&mut buf, &display(f), 44);
            buf.extend_from_slice(b"  ");
            buf.extend_from_slice(&first_sentence(&report));
            buf.push(b'\n');
        }
    }

    if !p.briefs.is_empty() {
        section(&mut buf, pal, b"BRIEFS");
        let mut lines: Vec<(Vec<u8>, &Vec<u8>)> = p
            .briefs
            .iter()
            .map(|(br, b)| (cat(&[&b.first, b"\t", br]), br))
            .collect();
        lines.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, br) in lines.into_iter().take(BRIEFS_SHOWN) {
            let b = &p.briefs[br];
            let colour = if b.done == b.total {
                &pal.green
            } else {
                &pal.yellow
            };
            let mark = format!("{colour}{}/{} done{}", b.done, b.total, pal.reset);
            let name = br
                .strip_prefix(format!("{}-", p.name).as_bytes())
                .unwrap_or(br);
            let name = name.strip_suffix(b"-brief").unwrap_or(name);
            let w = when(&b.first);
            let mut head = cat(&[b"  ", &w[..w.len().min(5)], b"  "]);
            pad(&mut head, name, 48);
            head.extend_from_slice(b"  ");
            line_b(&mut buf, &head, mark.as_bytes());
        }
    }
    let _ = out.write_all(&buf);
}
