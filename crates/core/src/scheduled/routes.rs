//! The operator routes of an agent monitor (l.351–482): `===MESSAGE===`
//! blocks mailed to the one configured operator address, `===BRIEF===`
//! blocks written into `briefs/`.
//!
//! The recipient is `agent_mail_to` and never a block field. A brief name
//! is reduced as bash reduces it, so no answer can steer a write out of
//! `briefs/`, and an existing brief (in `briefs/` or `briefs/done/`) is
//! never overwritten. Messages go first; a failed send makes the whole run
//! inconclusive and no brief is written.
//!
//! bash runs this with errexit off (the monitor runs inside
//! `( dispatch_monitor … ) || log`): a failed brief write prints the tool's
//! message and the brief still counts as written. Rust prints its own one
//! line instead (the tool-message departure family).

use crate::ctx::Ctx;
use crate::job::Permission;
use crate::run::io_text;
use crate::scheduled::agent::Route;
use crate::scheduled::{JobsDeps, Settings, log};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MESSAGE: &str = "===MESSAGE===";
const BRIEF: &str = "===BRIEF===";

/// The lines of `text`, as awk reads them: split on `\n`, a final line with
/// no newline counting as one.
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let body = text.strip_suffix(b"\n").unwrap_or(text);
    let empty = text.is_empty();
    body.split(|&b| b == b'\n').filter(move |_| !empty)
}

/// `printf '%s\n' "$text" | grep -qx <line>`.
fn has_line(text: &[u8], line: &str) -> bool {
    let mut fed = text.to_vec();
    fed.push(b'\n');
    lines(&fed).any(|l| l == line.as_bytes())
}

/// `split_blocks <start> <dir>` (l.354), on `printf '%s\n' "$text"`: every
/// block opened by a line equal to `start`, up to a line starting
/// `===END===`, or to the next `start` line, or to the end (an
/// unterminated block is kept). Each block is its lines, each ending `\n`.
///
/// awk creates a block's file on its first line, so a block with no line
/// does not exist (the caller's `[ -f ]` skips it before counting it).
/// Blocks come in the glob order of their files (`b-001`, `b-002`, …).
pub fn split_blocks(text: &[u8], start: &str) -> Vec<Vec<u8>> {
    let mut fed = text.to_vec();
    fed.push(b'\n');
    let mut blocks: Vec<(String, Vec<u8>)> = Vec::new();
    let (mut n, mut open) = (0usize, false);
    for line in lines(&fed) {
        if line == start.as_bytes() {
            n += 1;
            open = true;
            continue;
        }
        if open && line.starts_with(b"===END===") {
            open = false;
            continue;
        }
        if open {
            let name = format!("b-{n:03}");
            if blocks.last().is_none_or(|(k, _)| *k != name) {
                blocks.push((name, Vec::new()));
            }
            let cur = &mut blocks.last_mut().expect("a block is open").1;
            cur.extend_from_slice(line);
            cur.push(b'\n');
        }
    }
    blocks.sort_by(|a, b| a.0.cmp(&b.0));
    blocks.into_iter().map(|(_, b)| b).collect()
}

/// `block_field <key> <file>` (l.364) as `$(…)` reads it: the first line of
/// the block (body included) whose text before its first `:` (the whole
/// line when it has none) is `key`, with that prefix, the colon and the
/// spaces after it removed. Empty when no line matches.
pub fn block_field(block: &[u8], key: &str) -> String {
    for line in lines(block) {
        let colon = line.iter().position(|&b| b == b':');
        let head = colon.map_or(line, |i| &line[..i]);
        if head != key.as_bytes() {
            continue;
        }
        let value = match colon {
            None => line,
            Some(i) => {
                let rest = &line[i + 1..];
                let sp = rest.iter().take_while(|&&b| b == b' ').count();
                &rest[sp..]
            }
        };
        return String::from_utf8_lossy(value).into_owned();
    }
    String::new()
}

/// `block_body <file>` (l.365) as `$(…)` reads it: the lines after the
/// first line that is exactly `---`, trailing newlines stripped.
pub fn block_body(block: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut on = false;
    for line in lines(block) {
        if on {
            body.extend_from_slice(line);
            body.push(b'\n');
        }
        if line == b"---" {
            on = true;
        }
    }
    while body.last() == Some(&b'\n') {
        body.pop();
    }
    body
}

/// bash `[[:space:]]` in the C locale.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `[ -z "${body//[[:space:]]/}" ]`.
fn blank(b: &[u8]) -> bool {
    b.iter().all(|&c| is_space(c))
}

/// `send_operator_message <subject> <body>` (l.371): runs `agent_mail_cmd
/// -s <subject> [-S reply-to=<r>] -. <agent_mail_to>` with `<body>\n` on
/// stdin, stdout and stderr discarded, `PATH` set to `path` (the caller's
/// `<home>/.local/bin:<PATH>`) and the rest of the environment inherited.
/// Sent means exit 0; a command that cannot be started is a failed send,
/// as bash's 127 is.
///
/// The subject is bytes: `cut -c1-200` counts bytes and can split a
/// multibyte character, and bash passes what it cut.
pub fn send_operator_message(
    settings: &Settings,
    subject: &[u8],
    body: &[u8],
    path: Option<&OsStr>,
) -> bool {
    let mut cmd = Command::new(&settings.mail_cmd);
    cmd.arg("-s").arg(OsStr::from_bytes(subject));
    if let Some(r) = settings.mail_reply_to.as_deref().filter(|r| !r.is_empty()) {
        cmd.arg("-S").arg(format!("reply-to={r}"));
    }
    cmd.arg("-.")
        .arg(settings.mail_to.as_deref().unwrap_or(""))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(p) = path {
        cmd.env("PATH", p);
    }
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        // A mailer that does not read its input is judged by its status.
        let _ = stdin.write_all(body).and_then(|()| stdin.write_all(b"\n"));
    }
    child.wait().is_ok_and(|s| s.success())
}

/// GNU `basename <name>` with one operand. A name starting with `-` (other
/// than `-` itself) is read as an option, which fails with no output
/// (`--help` and `--version` print text instead: not reproduced).
fn basename(name: &[u8]) -> Vec<u8> {
    if name.len() > 1 && name[0] == b'-' {
        return Vec::new();
    }
    let trimmed = {
        let mut end = name.len();
        while end > 0 && name[end - 1] == b'/' {
            end -= 1;
        }
        &name[..end]
    };
    if trimmed.is_empty() {
        return if name.is_empty() {
            Vec::new()
        } else {
            b"/".to_vec()
        };
    }
    let start = trimmed
        .iter()
        .rposition(|&b| b == b'/')
        .map_or(0, |i| i + 1);
    trimmed[start..].to_vec()
}

/// The brief name of a `slug:` value (l.448): `basename "${name:-x}" | tr
/// -cd 'A-Za-z0-9._-' | sed 's/^\.*//; s/\.md$//; s/-brief$//'`. Empty
/// means no usable name.
pub fn brief_name(slug: &str) -> String {
    let slug = if slug.is_empty() { "x" } else { slug };
    let kept: Vec<u8> = basename(slug.as_bytes())
        .into_iter()
        .filter(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        .collect();
    let s = String::from_utf8(kept).expect("ASCII only");
    let s = s.trim_start_matches('.');
    let s = s.strip_suffix(".md").unwrap_or(s);
    let s = s.strip_suffix("-brief").unwrap_or(s);
    s.to_owned()
}

/// `PATH` for the mail command: bash's `export PATH="$HOME/.local/bin:$PATH"`.
fn mail_path(ctx: &Ctx, path: Option<&OsStr>) -> OsString {
    let mut p = OsString::from(ctx.home.join(".local/bin").as_os_str());
    p.push(":");
    if let Some(rest) = path {
        p.push(rest);
    }
    p
}

/// `ai-scheduled: <path>: <error>` on `err`, where bash prints the failing
/// tool's message and carries on.
fn report(err: &mut dyn Write, path: &Path, e: &std::io::Error) {
    let _ = writeln!(err, "ai-scheduled: {}: {}", path.display(), io_text(e));
}

/// One brief written as l.462–466 writes it, every step run whatever failed
/// before it: `mkdir -p briefs/`, a hidden `.<name>.XXXXXX` temp file (0600)
/// holding `<body>\n`, renamed to `dest`. A failed rename leaves the temp
/// file, as `mv` does.
fn write_brief(briefs: &Path, name: &str, dest: &Path, body: &[u8], err: &mut dyn Write) {
    if let Err(e) = std::fs::create_dir_all(briefs) {
        report(err, briefs, &e);
    }
    let tmp = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .rand_bytes(6)
        .tempfile_in(briefs);
    let mut tmp = match tmp {
        Ok(t) => t,
        Err(e) => {
            // bash goes on with an empty `$tmp`: `> ""` and `mv "" dest`
            // fail too, and nothing is written.
            report(err, briefs, &e);
            return;
        }
    };
    if let Err(e) = tmp.write_all(body).and_then(|()| tmp.write_all(b"\n")) {
        report(err, tmp.path(), &e);
    }
    if let Err(e) = tmp.persist(dest) {
        report(err, dest, &e.error);
        let _ = e.file.keep();
    }
}

/// `deliver_operator_routes <slug> <agent> <perm> <routes> <text>` (l.387).
///
/// `text` is bash's `$text`: the caller strips the answer's trailing
/// newlines first, as its `$(…)` did. Returns `Err(())` for bash's
/// `return 1` (a failed send: the run is inconclusive, nothing else is
/// delivered), else `ROUTES_OUTCOME`: `messages=N`, `briefs=a,b`, both
/// joined by `, `, or `None` when nothing went out.
///
/// `err` takes the one-line errors of a failed brief write, where bash
/// prints the tools' messages on stderr.
#[allow(clippy::too_many_arguments, clippy::result_unit_err)]
pub fn deliver_operator_routes(
    ctx: &Ctx,
    settings: &Settings,
    slug: &str,
    agent: &str,
    perm: Permission,
    routes: &[Route],
    text: &[u8],
    deps: &JobsDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Option<String>, ()> {
    if perm == Permission::Read {
        if has_line(text, MESSAGE) || has_line(text, BRIEF) {
            log(
                out,
                &format!(
                    "job '{slug}': permission 'read' — ===MESSAGE===/===BRIEF=== blocks refused"
                ),
            );
        }
        return Ok(None);
    }
    let (msg_route, brief_route) = (
        routes.contains(&Route::Message),
        routes.contains(&Route::Brief),
    );
    if !msg_route && has_line(text, MESSAGE) {
        log(
            out,
            &format!("job '{slug}': no 'message' in ## Routes — ===MESSAGE=== blocks refused"),
        );
    }
    if !brief_route && has_line(text, BRIEF) {
        log(
            out,
            &format!("job '{slug}': no 'brief' in ## Routes — ===BRIEF=== blocks refused"),
        );
    }
    let messages = if msg_route {
        split_blocks(text, MESSAGE)
    } else {
        Vec::new()
    };
    let briefs = if brief_route {
        split_blocks(text, BRIEF)
    } else {
        Vec::new()
    };

    let path = mail_path(ctx, deps.path);
    let mut sent = 0u64;
    for (i, b) in messages.iter().enumerate() {
        let n = i as u64 + 1;
        if settings.mail_to.as_deref().is_none_or(str::is_empty) {
            log(
                out,
                &format!("job '{slug}': message refused — no agent_mail_to configured"),
            );
            continue;
        }
        if n > settings.messages_max {
            log(
                out,
                &format!(
                    "job '{slug}': message {n} dropped (cap {})",
                    settings.messages_max_raw
                ),
            );
            continue;
        }
        let mut subject: Vec<u8> = block_field(b, "subject")
            .into_bytes()
            .into_iter()
            .filter(|&c| c != b'\r')
            .collect();
        subject.truncate(200);
        let body = block_body(b);
        if subject.is_empty() || blank(&body) {
            log(
                out,
                &format!("job '{slug}': message {n} had no subject or an empty body — not sent"),
            );
            continue;
        }
        let mut full = format!("[{agent}] ").into_bytes();
        full.extend_from_slice(&subject);
        if send_operator_message(settings, &full, &body, Some(&path)) {
            sent += 1;
            let mut line = format!("job '{slug}': message sent to the operator — ").into_bytes();
            line.extend_from_slice(&full);
            let _ = out.write_all(b"ai-scheduled: ");
            let _ = out.write_all(&line);
            let _ = out.write_all(b"\n");
        } else {
            log(
                out,
                &format!(
                    "job '{slug}': message FAILED to send — run treated as inconclusive (no snapshot, no state write)"
                ),
            );
            deps.notifier.critical(
                "ai-scheduled: message failed",
                &format!("{slug}: could not email the operator; the run will be retried."),
            );
            return Err(());
        }
    }

    let briefs_dir: PathBuf = ctx.tree.briefs();
    let done_dir = ctx.tree.briefs_done();
    let mut names: Vec<String> = Vec::new();
    for (i, b) in briefs.iter().enumerate() {
        let n = i as u64 + 1;
        if n > settings.briefs_max {
            log(
                out,
                &format!(
                    "job '{slug}': brief {n} dropped (cap {})",
                    settings.briefs_max_raw
                ),
            );
            continue;
        }
        let name = brief_name(&block_field(b, "slug"));
        let body = block_body(b);
        if name.is_empty() || blank(&body) {
            log(
                out,
                &format!(
                    "job '{slug}': brief {n} had no usable slug or an empty body — not written"
                ),
            );
            continue;
        }
        let file = format!("{name}-brief.md");
        let dest = briefs_dir.join(&file);
        if dest.exists() || done_dir.join(&file).exists() {
            log(
                out,
                &format!("job '{slug}': brief '{file}' already exists — refused, not overwritten"),
            );
            continue;
        }
        write_brief(&briefs_dir, &name, &dest, &body, err);
        names.push(name);
        log(
            out,
            &format!("job '{slug}': wrote brief → {}", dest.display()),
        );
    }

    if !names.is_empty() {
        deps.notifier.normal(
            "ai-scheduled: new brief",
            &format!("{} brief(s) in briefs/ (from '{slug}').", names.len()),
        );
    }
    let mut outcome = Vec::new();
    if sent > 0 {
        outcome.push(format!("messages={sent}"));
    }
    if !names.is_empty() {
        outcome.push(format!("briefs={}", names.join(",")));
    }
    Ok((!outcome.is_empty()).then(|| outcome.join(", ")))
}
