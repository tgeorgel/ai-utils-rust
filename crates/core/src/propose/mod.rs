//! `ai-propose`: draft checked task-file edits for a task in `review/`, and
//! apply them on `--apply`.

pub mod difflib;
pub mod engine;
pub mod pyjson;

use crate::ctx::Ctx;
use crate::locks::{LockError, lock_exclusive};
use crate::notify::Notifier;
use crate::oneshot;
use crate::picker::providers_dir;
use crate::providers::limit::resets_note;
use crate::providers::load_provider;
use crate::run::io_text;
use crate::scheduled::{concat, cooldown_active, is_space};
use crate::taskfile::{model_from_task_file, runner_from_task_file, section};
use crate::unblock::{clean_slug, fnmatch};
use chrono::{DateTime, FixedOffset};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// `ai-propose --help` (the script's header block, as `usage` cuts it).
pub const USAGE: &str = r"Usage:
  ai-propose SLUG             Draft a proposal for the task SLUG in review/
  ai-propose --apply SLUG     Apply the checked edits of SLUG's proposal
  ai-propose --context SLUG   Print the prompt that would be sent; no call
";

/// The quoted `INSTRUCTIONS` heredoc, as `read -r -d ''` leaves it
/// (trailing newline stripped).
pub const INSTRUCTIONS: &str = r"FIX PROPOSAL MODE. The task below failed grading and was moved to review/. A human will read your proposal and decide whether to apply it. You change nothing yourself: do not run commands, do not edit files.

Diagnose why it failed, from the evaluator feedback sections, the retry strategies and the report. Classify the cause as exactly one of:
- bad-criterion: an acceptance criterion that no correct run can pass (wrong range, conflicting criteria, a count measured before the task changes it, a check on shared state the task does not own).
- wrong-assumption: the Context or Tasks state something false about the system, found out by the run.
- missing-precondition: the task needs something only the human can supply (a secret, a file, an access).
- implementation: the task file is right and the work is wrong.

Then propose replacement blocks that fix the TASK FILE, and the same defect in any pending task of the same brief shown below. Rules:
- Fix what the criterion is meant to check; never weaken it until anything passes. Deleting a criterion is a last resort and must be explained in the cause.
- Copy each OLD text verbatim from the file, with enough lines to occur exactly once. Edits that do not match exactly once are discarded.
- Never edit an Evaluator Feedback, Issues, Retry Strategy or Retries section: they are history.
- For missing-precondition, add a ## Precondition section (one read-only shell command per line, exiting 0 only when the input is in place, never printing a secret) and say what the human must provide.
- For implementation, propose no edit unless an instruction in Tasks caused the mistake.
- Edit a pending task only for the same defect, never to improve it otherwise.
- No character U+2014 (long dash) in your text.

Answer in exactly this format and nothing else:

===CAUSE===
category: <one of the four>
<two to six lines: what failed, the evidence, why the change fixes it>
===EDIT <file basename>===
---OLD---
<exact text>
---NEW---
<replacement text>
===END EDIT===
(repeat ===EDIT=== blocks as needed, or none)
===COMMANDS===
<commands the human should run besides the edits, for example what to install for a precondition; or: none>
===END===";

/// What the invocation does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Draft a proposal (one agent call).
    Draft,
    /// `--apply`: apply the checked edits of the proposal.
    Apply,
    /// `--context`: print the prompt; no call.
    Context,
}

/// What `ai-propose` talks to besides the tree.
pub struct ProposeDeps<'a> {
    pub notifier: &'a dyn Notifier,
    /// Read wherever bash calls `date`.
    pub now: &'a dyn Fn() -> DateTime<FixedOffset>,
    /// The local time of an epoch: a usage limit's reset time.
    pub local_time: &'a dyn Fn(i64) -> DateTime<FixedOffset>,
    /// `--apply`'s wait for `inbox.lock` (`flock -w 30`: 30 s in production).
    pub lock_wait: Duration,
}

/// `CAP_TASK`, `CAP_REPORT`, `CAP_SIBLING`, `MAX_SIBLINGS`.
const CAP_TASK: usize = 40000;
const CAP_REPORT: usize = 8000;
const CAP_SIBLING: usize = 12000;
const MAX_SIBLINGS: usize = 8;

fn log(w: &mut dyn Write, msg: &str) {
    let _ = writeln!(w, "ai-propose: {msg}");
}

/// A failed file operation, where bash's `set -e` stops on the tool's own
/// message: one line, exit 1.
fn fail(err: &mut dyn Write, path: &Path, e: &io::Error) -> u8 {
    log(err, &format!("{}: {}", path.display(), io_text(e)));
    1
}

fn by_bytes(a: &Path, b: &Path) -> std::cmp::Ordering {
    a.as_os_str().as_bytes().cmp(b.as_os_str().as_bytes())
}

/// `find <dir> -maxdepth 1 -type f \( -name <p> -o … \)`: regular files
/// (symlinks not followed) whose name matches one of `pats`, as
/// `<dir>/<name>`, unsorted. A missing directory lists nothing.
fn find_files(dir: &Path, pats: &[&[u8]], not: Option<&[u8]>) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| {
            let name = e.file_name();
            let n = name.as_bytes();
            pats.iter().any(|p| fnmatch(p, n)) && !not.is_some_and(|p| fnmatch(p, n))
        })
        .map(|e| concat(dir, e.file_name()))
        .collect()
}

/// `basename <path>`.
fn base(p: &Path) -> &OsStr {
    p.file_name().unwrap_or(p.as_os_str())
}

/// `brief_of`: the first line of `## Brief` holding a non-space byte,
/// trimmed of C-locale spaces. Compared as bytes, as bash compares them:
/// the file is read one char per byte (U+0000..U+00FF), so two different
/// invalid UTF-8 lines never read as the same brief.
fn brief_of(path: &Path) -> String {
    let Ok(bytes) = fs::read(path) else {
        return String::new();
    };
    let text: String = bytes.iter().map(|&b| char::from(b)).collect();
    section(&text, "Brief")
        .split('\n')
        .find(|l| l.bytes().any(|b| !is_space(b)))
        .map(|l| l.trim_matches(|c: char| c.is_ascii() && is_space(c as u8)))
        .unwrap_or("")
        .to_owned()
}

/// `capped <file> <n>`: the file, or its last `n` bytes after a
/// `[... first K bytes cut ...]` line. Byte cuts, as `tail -c`. An
/// unreadable file leaves `size` empty, so bash prints `-n` bytes cut and
/// nothing after it (its three error lines become one here).
fn capped(buf: &mut Vec<u8>, path: &Path, n: usize, err: &mut dyn Write) {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            log(err, &format!("{}: {}", path.display(), io_text(&e)));
            buf.extend_from_slice(format!("[... first -{n} bytes cut ...]\n").as_bytes());
            return;
        }
    };
    if bytes.len() <= n {
        buf.extend_from_slice(&bytes);
    } else {
        buf.extend_from_slice(
            format!("[... first {} bytes cut ...]\n", bytes.len() - n).as_bytes(),
        );
        buf.extend_from_slice(&bytes[bytes.len() - n..]);
    }
}

/// `${name#*_}`: everything after the first `_`, or the name.
fn after_underscore(name: &str) -> &str {
    name.split_once('_').map_or(name, |(_, rest)| rest)
}

/// `propose_timeout_min`, raw (what the 124 line prints), and its minutes
/// as `$((PROPOSE_TIMEOUT_MIN * 60))` reads them: empty, non-digit or `0`
/// is `10`; a leading `0` is octal, and `None` when that is not a valid
/// octal number (bash's `value too great for base`).
fn timeout_min(ctx: &Ctx) -> (String, Option<u64>) {
    let raw = ctx
        .cfg
        .get("propose_timeout_min")
        .filter(|v| !v.is_empty() && *v != "0" && v.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or("10");
    let minutes = match raw.strip_prefix('0') {
        Some(oct) if !oct.is_empty() => u64::from_str_radix(oct, 8).ok(),
        Some(_) => Some(0),
        None => Some(raw.parse().unwrap_or(u64::MAX / 60)),
    };
    (raw.to_owned(), minutes)
}

/// Clears `review/*.proposal` and `review/*.proposal.json` whose task
/// (`<b>.md`, `b` the name less `.json` then less `.proposal`) has left
/// `review/`. Dotfiles are not globbed; `[ -f ]` follows symlinks.
fn clear_orphans(review: &Path, err: &mut dyn Write) -> Result<(), u8> {
    let Ok(rd) = fs::read_dir(review) else {
        return Ok(());
    };
    let mut names: Vec<OsString> = rd.flatten().map(|e| e.file_name()).collect();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    for suffix in [b".proposal".as_slice(), b".proposal.json"] {
        for name in &names {
            let n = name.as_bytes();
            if n.starts_with(b".") || !n.ends_with(suffix) {
                continue;
            }
            let p = concat(review, name);
            if !p.is_file() {
                continue;
            }
            let b = n.strip_suffix(b".json").unwrap_or(n);
            let b = b.strip_suffix(b".proposal").unwrap_or(b);
            let mut md = b.to_vec();
            md.extend_from_slice(b".md");
            if concat(review, OsStr::from_bytes(&md)).is_file() {
                continue;
            }
            match fs::remove_file(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(fail(err, &p, &e)),
            }
        }
    }
    Ok(())
}

/// `ai-propose [--apply|--context] SLUG`, after flag parsing. Returns the
/// exit status.
pub fn run(
    ctx: &Ctx,
    mode: Mode,
    slug: &str,
    deps: &ProposeDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    // ── Resolve the task in review/ ──
    let review = ctx.tree.review();
    let slug = clean_slug(slug);
    let (plain, dated) = (format!("{slug}.md"), format!("*_{slug}.md"));
    let mut matches = find_files(&review, &[plain.as_bytes(), dated.as_bytes()], None);
    matches.sort_by(|a, b| by_bytes(a, b));
    let review_s = review.display();
    if matches.is_empty() {
        log(err, &format!("no task matching '{slug}' in {review_s}"));
        return 1;
    }
    if matches.len() > 1 {
        log(
            err,
            &format!(
                "ambiguous: '{slug}' matches {} files in {review_s}, pass the full basename",
                matches.len()
            ),
        );
        return 1;
    }
    let task_file = matches.remove(0);
    let file_name = base(&task_file).to_string_lossy().into_owned();
    let task_name = match file_name.strip_suffix(".md") {
        Some(s) if !s.is_empty() => s.to_owned(),
        _ => file_name.clone(),
    };
    let proposal = concat(&review, format!("{task_name}.proposal"));
    let edits_json = concat(&review, format!("{task_name}.proposal.json"));

    if mode == Mode::Apply {
        return apply(ctx, &task_name, &proposal, &edits_json, deps, out, err);
    }

    // ── Gather the context ──
    let brief = brief_of(&task_file);
    let mut siblings: Vec<PathBuf> = Vec::new();
    if !brief.is_empty() {
        let mut pending = find_files(&ctx.tree.inbox(), &[b"*.md"], None);
        pending.extend(find_files(&ctx.tree.backlog_review(), &[b"*.md"], None));
        pending.sort_by(|a, b| by_bytes(a, b));
        for f in pending {
            if f == task_file || brief_of(&f) != brief {
                continue;
            }
            siblings.push(f);
            if siblings.len() >= MAX_SIBLINGS {
                break;
            }
        }
    }
    let report_pat = format!("*_{task_name}.md");
    let mut reports = find_files(
        &ctx.tree.done(),
        &[report_pat.as_bytes()],
        Some(b"*.task.md"),
    );
    reports.sort_by(|a, b| by_bytes(a, b));

    let mut context: Vec<u8> = Vec::new();
    context.extend_from_slice(format!("=== TASK FILE: {file_name} (in review/) ===\n").as_bytes());
    capped(&mut context, &task_file, CAP_TASK, err);
    context.extend_from_slice(b"\n=== LATEST REPORT ===\n");
    match reports.last() {
        Some(r) => capped(&mut context, r, CAP_REPORT, err),
        None => context.extend_from_slice(b"(none)\n"),
    }
    for f in &siblings {
        let dir = f.parent().map(base).unwrap_or_default();
        context.extend_from_slice(
            format!(
                "\n=== PENDING TASK OF THE SAME BRIEF: {} (in {}/) ===\n",
                base(f).to_string_lossy(),
                dir.to_string_lossy()
            )
            .as_bytes(),
        );
        capped(&mut context, f, CAP_SIBLING, err);
    }
    // `$(context)`: NUL bytes dropped, trailing newlines stripped.
    if context.contains(&0) {
        log(
            err,
            "warning: command substitution: ignored null byte in input",
        );
        context.retain(|&b| b != 0);
    }
    while context.last() == Some(&b'\n') {
        context.pop();
    }
    let mut prompt = format!("{INSTRUCTIONS}\n\n").into_bytes();
    prompt.extend_from_slice(&context);

    if mode == Mode::Context {
        let _ = out.write_all(&prompt);
        let _ = out.write_all(b"\n");
        return 0;
    }

    // ── The call ──
    if let Err(rc) = clear_orphans(&review, err) {
        return rc;
    }
    let Some(runner) = runner_from_task_file(&task_file, ctx.cfg.default_runner().as_deref())
    else {
        log(err, &format!("no runner for {task_name}"));
        return 1;
    };
    if cooldown_active(ctx, &runner, SystemTime::from((deps.now)())) {
        log(
            err,
            &format!("runner '{runner}' is in auth cooldown, no proposal for {task_name}"),
        );
        return 1;
    }
    let Ok(provider) = load_provider(
        &runner,
        Some(&providers_dir(ctx)),
        &ctx.cfg,
        ctx.cli_path.as_deref(),
    ) else {
        log(err, &format!("runner '{runner}' has no usable provider"));
        return 1;
    };
    let mut model = provider.model_alias(&model_from_task_file(&task_file));
    if model.is_empty() {
        model = provider.model_alias(ctx.cfg.default_model().as_deref().unwrap_or(""));
    }
    let (timeout_raw, minutes) = timeout_min(ctx);
    let prompt = String::from_utf8_lossy(&prompt).into_owned();
    let answer = match minutes {
        // The arithmetic fails, so `ai_run` never runs and `RC` is 1; the
        // empty captures then read as an empty answer.
        None => {
            log(
                err,
                &format!(
                    "{timeout_raw}: value too great for base (error token is \"{timeout_raw}\")"
                ),
            );
            Ok(oneshot::Oneshot {
                rc: 1,
                auth: false,
                limit: None,
                raw: Vec::new(),
            })
        }
        Some(m) => {
            let timeout = Duration::from_secs(m.saturating_mul(60));
            let now = || SystemTime::from((deps.now)());
            oneshot::call(
                provider.as_ref(),
                prompt,
                model,
                timeout,
                &now,
                deps.local_time,
            )
        }
    };
    let answer = match answer {
        Ok(a) => a,
        Err(e) => {
            log(err, &format!("{runner}: {}", io_text(&e)));
            return 1;
        }
    };
    if answer.auth {
        log(
            err,
            &format!("auth failure on runner '{runner}', no proposal for {task_name}"),
        );
        return 1;
    }
    if let Some(l) = &answer.limit {
        let note = resets_note(l, deps.local_time);
        log(
            err,
            &format!("runner '{runner}' hit its usage limit ({note})"),
        );
        return 1;
    }
    if answer.rc == 124 {
        log(
            err,
            &format!("no answer within {timeout_raw}m for {task_name}"),
        );
        return 1;
    }
    if !answer.raw.iter().any(|&b| !is_space(b)) {
        log(
            err,
            &format!(
                "empty answer (exit {}), no proposal for {task_name}",
                answer.rc
            ),
        );
        return 1;
    }
    let raw = match tempfile::NamedTempFile::new().and_then(|mut f| {
        f.write_all(&answer.raw)?;
        Ok(f)
    }) {
        Ok(f) => f,
        Err(e) => {
            log(err, &format!("mktemp: {}", io_text(&e)));
            return 1;
        }
    };

    // The files an edit may target: this task and the pending siblings.
    let mut files = vec![task_file.clone()];
    files.extend(siblings);
    let now = (deps.now)().format("%Y-%m-%d %H:%M");
    let short = after_underscore(&task_name);
    let header = format!(
        "# Fix proposal: {task_name}\n\nDrafted {now} by runner {runner}. Nothing has been applied.\nRead the edits, then: ai-propose --apply {short} && ai-task --unblock {short}"
    );
    let mut result = Vec::new();
    let rc = engine::build(
        raw.path(),
        &files,
        &proposal,
        &edits_json,
        &header,
        &mut result,
        err,
    );
    drop(raw);
    if rc != 0 {
        log(
            err,
            &format!("unusable answer, no proposal for {task_name}"),
        );
        return 1;
    }
    let result = String::from_utf8_lossy(&result);
    let result = result.trim_end_matches('\n');
    let proposal_s = proposal.display();
    log(
        out,
        &format!("{task_name}: proposal written to {proposal_s} ({result})"),
    );
    deps.notifier.normal(
        "ai-propose: Fix Proposal Ready",
        &format!("{task_name}: {result}. Read {proposal_s}"),
    );
    0
}

/// `--apply`: the engine re-checks and applies every edit under
/// `inbox.lock` (siblings sit in `inbox/`), all or nothing; then the
/// proposal is marked applied and its JSON removed.
fn apply(
    ctx: &Ctx,
    task_name: &str,
    proposal: &Path,
    edits_json: &Path,
    deps: &ProposeDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    if !edits_json.is_file() {
        log(
            err,
            &format!(
                "no checked edits for {task_name} (read {})",
                proposal.display()
            ),
        );
        return 1;
    }
    let locks = ctx.tree.locks();
    if let Err(e) = fs::create_dir_all(&locks) {
        return fail(err, &locks, &e);
    }
    let rc = {
        let lock = ctx.tree.inbox_lock();
        let _guard = match lock_exclusive(&lock, deps.lock_wait) {
            Ok(g) => g,
            Err(LockError::Timeout) => {
                log(err, "inbox lock busy, try again");
                return 1;
            }
            Err(LockError::Io(e)) => return fail(err, &lock, &e),
        };
        engine::apply(edits_json, out, err)
    };
    if rc != 0 {
        return rc;
    }
    let line = format!("\n_Applied {}._\n", (deps.now)().format("%Y-%m-%d %H:%M"));
    let appended = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(proposal)
        .and_then(|mut f| f.write_all(line.as_bytes()));
    if let Err(e) = appended {
        return fail(err, proposal, &e);
    }
    match fs::remove_file(edits_json) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return fail(err, edits_json, &e),
    }
    let _ = writeln!(
        out,
        "Next: ai-task --unblock {}",
        after_underscore(task_name)
    );
    0
}

/// `ai-propose SLUG`: what `ai-task`'s proposal launcher and the queued job
/// call.
pub fn draft(
    ctx: &Ctx,
    slug: &str,
    deps: &ProposeDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    run(ctx, Mode::Draft, slug, deps, out, err)
}
