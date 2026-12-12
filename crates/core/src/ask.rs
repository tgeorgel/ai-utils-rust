//! `ai-ask`: list the agents, print an agent's context, ask it one question.
//!
//! One agent call, answered from what the agent layer keeps: the charter,
//! and for each routine its definition (the published copy when there is
//! one), memory ledger, last snapshot and latest report. Writes nothing
//! anywhere and touches no cooldown marker.

use crate::agents::agents_dir;
use crate::ctx::Ctx;
use crate::oneshot;
use crate::picker::providers_dir;
use crate::providers::limit::resets_note;
use crate::providers::load_provider;
use crate::run::io_text;
use crate::scheduled::{concat, cooldown_active, is_space};
use crate::suggest::basename_bytes;
use crate::taskfile::field;
use chrono::{DateTime, Datelike, FixedOffset, Timelike};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// `ai-ask --help` (the script's header block, as `usage` cuts it).
pub const USAGE: &str = r#"Usage:
  ai-ask                        The agents you can ask
  ai-ask AGENT QUESTION...      Ask AGENT (the question may also come on stdin)
  ai-ask AGENT --context        Print what AGENT would be given; no agent call
"#;

/// The `PROMPT=` assignment, around its three interpolations.
const PROMPT_HEAD: &str = "You are the agent '";
const PROMPT_RULES: &str = "'. Your operator is asking you a question about your own work. Below are your charter and, for each of your routines, its definition, its memory ledger (one line per run that completed), its last snapshot and its latest report.

Answer the question using ONLY this material. When the answer depends on a run, give its date from the ledger. When the material does not contain the answer, say so plainly and say what would (a run that has not happened, a source you were not given). Do not run commands, read files or take any action, and do not offer to. Answer in plain text, briefly, without the character '\u{2014}'.

QUESTION: ";
const PROMPT_TAIL: &str = "\n\n";

/// `ASK_TIMEOUT_MIN`.
const TIMEOUT_MIN: u64 = 5;
/// `CAP_CHARTER`, `CAP_ROUTINE`, `CAP_SNAPSHOT`, `CAP_REPORT`, and the
/// ledger's cap.
const CAP_CHARTER: usize = 6000;
const CAP_ROUTINE: usize = 6000;
const CAP_SNAPSHOT: usize = 4000;
const CAP_REPORT: usize = 4000;
const CAP_LEDGER: usize = 100_000;

/// One invocation, after 1c's flag parsing.
pub struct AskArgs<'a> {
    /// The agent; `None` (or empty) lists the agents.
    pub agent: Option<&'a str>,
    /// The question words, joined by 1c with single spaces.
    pub question: &'a str,
    /// `--context`: print the context; no call.
    pub context_only: bool,
    /// Reads stdin to its end; `None` when stdin is a terminal. Called
    /// only where bash runs `QUESTION=$(cat)`: a named agent whose charter
    /// exists, an empty `question`, not `--context`. Never earlier, so an
    /// open pipe (cron, ssh) cannot hang a path bash returns from at once.
    pub stdin: Option<&'a dyn Fn() -> io::Result<Vec<u8>>>,
}

/// What `ai-ask` talks to besides the tree.
pub struct AskDeps<'a> {
    /// `$SCRIPT_DIR/agents`: the agents root when `agents_root` is unset.
    pub default_agents_root: &'a Path,
    /// `date -d "@<epoch>"`'s local time.
    pub local_time: &'a dyn Fn(i64) -> DateTime<FixedOffset>,
    /// `[ -t 2 ]`: print the `asking …` line.
    pub stderr_tty: bool,
    /// The clock the auth cooldown is judged against (`find -mmin`).
    pub now: &'a dyn Fn() -> DateTime<FixedOffset>,
}

/// The prompt: the agent, the question, and the context as `$(ask_context)`
/// leaves it (NULs dropped, trailing newlines stripped).
pub fn prompt(agent: &str, question: &[u8], context: &[u8]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(PROMPT_HEAD.as_bytes());
    p.extend_from_slice(agent.as_bytes());
    p.extend_from_slice(PROMPT_RULES.as_bytes());
    p.extend_from_slice(question);
    p.extend_from_slice(PROMPT_TAIL.as_bytes());
    p.extend_from_slice(context);
    p
}

fn log(err: &mut dyn Write, msg: &str) {
    let _ = writeln!(err, "ai-ask: {msg}");
}

fn bytes(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

/// `$(…)`: NUL bytes dropped (with bash's warning), trailing newlines
/// stripped.
fn substitution(b: &[u8], err: &mut dyn Write) -> Vec<u8> {
    let mut v = b.to_vec();
    if v.contains(&0) {
        log(
            err,
            "warning: command substitution: ignored null byte in input",
        );
        v.retain(|&b| b != 0);
    }
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// `${x//[[:space:]]/}` is empty (C locale).
fn blank(b: &[u8]) -> bool {
    b.iter().all(|&c| is_space(c))
}

/// Bytes as the chars U+0000..U+00FF, so a `&str` parser sees every byte;
/// `unlatin` maps back.
fn latin(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

fn unlatin(s: &str) -> Vec<u8> {
    s.chars().map(|c| c as u32 as u8).collect()
}

/// The names in `dir` a bash `*` matches (dotfiles skipped), unsorted.
fn glob_names(dir: &Path) -> Vec<OsString> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .map(|e| e.file_name())
        .filter(|n| !n.as_bytes().starts_with(b"."))
        .collect()
}

/// `"$AGENTS_DIR"/*/AGENT.md` with `[ -f ]`: the agent names, in glob
/// order (the whole path sorts, so `mail-ops` precedes `mail`).
fn agent_names(root: &Path) -> Vec<OsString> {
    let mut names: Vec<OsString> = glob_names(root)
        .into_iter()
        .filter(|n| concat(root, n).join("AGENT.md").is_file())
        .collect();
    names.sort_by_cached_key(|n| {
        let mut k = n.as_bytes().to_vec();
        k.extend_from_slice(b"/AGENT.md");
        k
    });
    names
}

/// `"$AGENTS_DIR/$name"/routines/*.md` with `[ -f ]`, in glob order.
fn routines(agent_dir: &Path) -> Vec<PathBuf> {
    let dir = concat(agent_dir, "routines");
    let mut names: Vec<OsString> = glob_names(&dir)
        .into_iter()
        .filter(|n| n.as_bytes().ends_with(b".md"))
        .collect();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    names
        .into_iter()
        .map(|n| concat(&dir, n))
        .filter(|p| p.is_file())
        .collect()
}

/// The listing: one line per agent, then the hint.
fn list(ctx: &Ctx, root: &Path, out: &mut dyn Write) -> u8 {
    let mut text = Vec::new();
    let names = agent_names(root);
    for name in &names {
        let dir = concat(root, name);
        let (mut n_routines, mut n_pub) = (0, 0);
        for r in routines(&dir) {
            n_routines += 1;
            if concat(&ctx.tree.scheduled(), r.file_name().unwrap_or_default()).is_file() {
                n_pub += 1;
            }
        }
        let charter = dir.join("AGENT.md");
        let domain = fs::read(&charter)
            .map(|b| unlatin(&field(&latin(&b), "Domain")))
            .unwrap_or_default();
        // `head -n 1 | cut -c1-70`: bytes.
        let domain = &domain[..domain.len().min(70)];
        let name = name.as_bytes();
        text.extend_from_slice(b"  ");
        text.extend_from_slice(name);
        text.resize(text.len() + 22usize.saturating_sub(name.len()), b' ');
        text.extend_from_slice(format!(" {n_routines} routine(s), {n_pub} published  ").as_bytes());
        text.extend_from_slice(domain);
        text.push(b'\n');
    }
    if names.is_empty() {
        text.extend_from_slice(b"No agents defined in ");
        text.extend_from_slice(bytes(root));
        text.extend_from_slice(b".\n");
    }
    text.extend_from_slice(b"\nAsk one with: ai-ask AGENT \"your question\"\n");
    let _ = out.write_all(&text);
    0
}

/// `date -d "@<digits>" '+%Y-%m-%d %H:%M'`. What `date` refuses prints its
/// error and reads as empty.
fn run_date(digits: &[u8], deps: &AskDeps, err: &mut dyn Write) -> Vec<u8> {
    let epoch = std::str::from_utf8(digits)
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&e| DateTime::from_timestamp(e, 0).is_some());
    let Some(epoch) = epoch else {
        let _ = err.write_all(b"date: invalid date '@");
        let _ = err.write_all(digits);
        let _ = err.write_all(b"'\n");
        return Vec::new();
    };
    let t = (deps.local_time)(epoch);
    format!(
        "{}-{:02}-{:02} {:02}:{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute()
    )
    .into_bytes()
}

/// `grep -o 'report=[^,]*' "$mem" | tail -n 1 | sed 's/^report=//'`: the
/// value of the last `report=` match in the ledger.
fn last_report(ledger: &[u8]) -> Vec<u8> {
    let mut last: Option<&[u8]> = None;
    for line in ledger.split(|&b| b == b'\n') {
        let mut i = 0;
        while let Some(at) = line[i..].windows(7).position(|w| w == b"report=") {
            let start = i + at + 7;
            let end = line[start..]
                .iter()
                .position(|&b| b == b',')
                .map_or(line.len(), |k| start + k);
            last = Some(&line[start..end]);
            i = end;
        }
    }
    last.unwrap_or_default().to_vec()
}

/// The context, built for `--context` (`errexit`: bash's `set -e` is
/// live, so a failure stops the script) or for the prompt (inside
/// `$(ask_context)`, where it is not).
struct Context<'a> {
    ctx: &'a Ctx,
    deps: &'a AskDeps<'a>,
    errexit: bool,
    buf: Vec<u8>,
}

/// The script stopped (errexit).
struct Stopped;

impl Context<'_> {
    fn put(&mut self, b: impl AsRef<[u8]>) {
        self.buf.extend_from_slice(b.as_ref());
    }

    /// `capped <file> <n>`: the file, or its first `n` bytes and a marker;
    /// `(none)` when it is not a regular file. An unreadable file fails
    /// `size=$(wc -c < "$file")`.
    fn capped(&mut self, file: &Path, n: usize, err: &mut dyn Write) -> Result<(), Stopped> {
        if !file.is_file() {
            self.put("(none)\n");
            return Ok(());
        }
        match fs::read(file) {
            Ok(b) => {
                self.put(&b[..b.len().min(n)]);
                if b.len() > n {
                    self.put(format!("\n[truncated: {n} of {} bytes shown]\n", b.len()));
                }
                Ok(())
            }
            Err(e) => {
                let why = io_text(&e);
                let f = file.display();
                log(err, &format!("{f}: {why}"));
                if self.errexit {
                    return Err(Stopped);
                }
                let _ = writeln!(err, "head: cannot open '{f}' for reading: {why}");
                log(err, "[: : integer expression expected");
                self.put(format!("\n[truncated: {n} of 0 bytes shown]\n"));
                Ok(())
            }
        }
    }

    /// `ask_context`.
    fn build(&mut self, root: &Path, agent: &str, err: &mut dyn Write) -> Result<(), Stopped> {
        let tree = &self.ctx.tree;
        let (sched, state) = (tree.scheduled(), tree.sched_state());
        let agent_dir = concat(root, agent);
        self.put(format!("=== CHARTER ({agent}) ===\n"));
        self.capped(&agent_dir.join("AGENT.md"), CAP_CHARTER, err)?;
        for r in routines(&agent_dir) {
            let name = r.file_name().unwrap_or_default().as_bytes();
            let slug = OsStr::from_bytes(name.strip_suffix(b".md").unwrap_or(name));
            let with = |suffix: &str| {
                let mut s = slug.to_os_string();
                s.push(suffix);
                s
            };
            let published = concat(&sched, with(".md"));
            self.put(b"\n=== ROUTINE ");
            self.put(slug.as_bytes());
            self.put(b" ===\n");
            let def = if published.is_file() {
                let first = fs::read(concat(&state, with(".run"))).unwrap_or_default();
                let first = first.split(|&b| b == b'\n').next().unwrap_or_default();
                let digits: Vec<u8> = first.iter().copied().filter(u8::is_ascii_digit).collect();
                if digits.is_empty() {
                    self.put("Status: published; never run\n");
                } else {
                    let date = run_date(&digits, self.deps, err);
                    self.put("Status: published; last run ");
                    self.put(date);
                    self.put("\n");
                }
                published
            } else {
                self.put("Status: NOT published (defined only; it does not run)\n");
                r.clone()
            };
            self.put("\n--- definition ---\n");
            self.capped(&def, CAP_ROUTINE, err)?;
            self.put("\n--- memory ledger (one line per conclusive run, oldest first) ---\n");
            let mem = match tree.agent_memory_path(&slug.to_string_lossy()) {
                Some(m) => m,
                None if self.errexit => return Err(Stopped),
                None => PathBuf::new(),
            };
            self.capped(&mem, CAP_LEDGER, err)?;
            self.put("\n--- last snapshot ---\n");
            self.capped(&concat(&state, with(".snapshot.md")), CAP_SNAPSHOT, err)?;
            let report = if mem.is_file() {
                match fs::read(&mem) {
                    Ok(b) => last_report(&b),
                    Err(e) => {
                        let _ = writeln!(err, "grep: {}: {}", mem.display(), io_text(&e));
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            };
            if !report.is_empty() {
                self.put("\n--- latest report (");
                self.put(&report);
                self.put(") ---\n");
                // GNU `basename -x…` rejects the value as an option, on
                // stderr, and the journal directory itself is capped. A
                // `--…` value is not reproduced (roadmap departures).
                if report.len() > 1 && report[0] == b'-' && report[1] != b'-' {
                    let _ = err.write_all(b"basename: invalid option -- '");
                    let _ = err.write_all(&report[1..2]);
                    let _ = err.write_all(b"'\nTry 'basename --help' for more information.\n");
                }
                let journal = concat(&self.ctx.cfg.brain_root(), "personal/journal");
                let file = concat(&journal, OsStr::from_bytes(basename_bytes(&report)));
                self.capped(&file, CAP_REPORT, err)?;
            }
        }
        Ok(())
    }
}

/// `ai-ask [AGENT [--context | QUESTION...]]`, after flag parsing.
/// Returns the exit status.
pub fn run(
    ctx: &Ctx,
    args: &AskArgs,
    deps: &AskDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let root = agents_dir(&ctx.cfg, deps.default_agents_root, err).root;
    let agent = args.agent.unwrap_or("");
    if agent.is_empty() {
        return list(ctx, &root, out);
    }

    // Agent names are directory names; nothing else may reach the path.
    let name_ok = agent
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !name_ok || agent.starts_with('-') {
        log(err, &format!("'{agent}' is not an agent name"));
        return 2;
    }
    if !concat(&root, agent).join("AGENT.md").is_file() {
        log(
            err,
            &format!(
                "no agent '{agent}' in {} (run ai-ask to list them)",
                root.display()
            ),
        );
        return 2;
    }

    if args.context_only {
        let mut c = Context {
            ctx,
            deps,
            errexit: true,
            buf: Vec::new(),
        };
        let r = c.build(&root, agent, err);
        let _ = out.write_all(&c.buf);
        return if r.is_ok() { 0 } else { 1 };
    }

    let mut question = args.question.as_bytes().to_vec();
    if question.is_empty()
        && let Some(read) = args.stdin
    {
        // `$(cat)`: a failed read prints cat's line and reads as empty.
        let bytes = read().unwrap_or_else(|e| {
            let _ = writeln!(err, "cat: -: {}", io_text(&e));
            Vec::new()
        });
        question = substitution(&bytes, err);
    }
    if blank(&question) {
        log(err, &format!("no question for '{agent}'"));
        let _ = err.write_all(USAGE.as_bytes());
        return 2;
    }

    // ── The call ──
    let runner = [ctx.cfg.get("ask_runner"), ctx.cfg.get("default_runner")]
        .into_iter()
        .flatten()
        .find(|v| !v.is_empty())
        .unwrap_or("")
        .to_owned();
    if runner.is_empty() {
        log(err, "no ask_runner or default_runner in config");
        return 1;
    }
    if cooldown_active(ctx, &runner, SystemTime::from((deps.now)())) {
        log(
            err,
            &format!("runner '{runner}' is in auth cooldown, try again later"),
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
    let model = provider.model_alias(ctx.cfg.get("ask_model").unwrap_or(""));

    let mut c = Context {
        ctx,
        deps,
        errexit: false,
        buf: Vec::new(),
    };
    let _ = c.build(&root, agent, err);
    let context = substitution(&c.buf, err);
    let prompt = String::from_utf8_lossy(&prompt(agent, &question, &context)).into_owned();

    if deps.stderr_tty {
        let _ = writeln!(err, "asking {agent} (runner {runner})...");
    }
    let timeout = Duration::from_secs(TIMEOUT_MIN * 60);
    let now = || SystemTime::from((deps.now)());
    let answer = match oneshot::call(
        provider.as_ref(),
        prompt,
        model,
        timeout,
        &now,
        deps.local_time,
    ) {
        Ok(a) => a,
        Err(e) => {
            log(err, &format!("{runner}: {}", io_text(&e)));
            return 1;
        }
    };
    if answer.auth {
        log(err, &format!("auth failure on runner '{runner}'"));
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
        log(err, &format!("no answer within {TIMEOUT_MIN}m"));
        return 1;
    }
    let text = substitution(&answer.raw, err);
    if blank(&text) {
        log(err, &format!("empty answer (exit {})", answer.rc));
        return 1;
    }
    let _ = out.write_all(&text);
    let _ = out.write_all(b"\n");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_report_is_the_last_match() {
        assert_eq!(
            last_report(b"x report=a.md, report=b.md\nreport=c.md, y\nnone\n"),
            b"c.md"
        );
        assert_eq!(last_report(b"report=a.md\nreport=,\n"), b"");
        assert_eq!(last_report(b"nothing\n"), b"");
    }
}
