//! Recurring jobs: `ai-scheduled` (spec §5 `scheduled.rs`).
//!
//! One sweep over `scheduled/*.md` (l.928–1042): each job is resolved
//! (kind, schedule, project, model, agent, permission, runner), its runner's
//! provider checked, its due-ness decided by `job::is_due` against
//! `scheduled/.state/<slug>.run`, and the due ones dispatched to their
//! kind. The config readout is l.110–147.
//!
//! Silent and exit 0 on an empty or absent `scheduled/`: this runs on a
//! timer. The sweep and the template kind run with bash `set -e` live, so a
//! failed write there ends the sweep ([`JobsOutcome::Aborted`]); Rust
//! prints its own one-line error where bash prints the tool's.

pub mod agent;
pub mod monitor;
pub mod routes;
pub mod template;

use crate::config::Config;
use crate::ctx::Ctx;
use crate::job::{Due, Permission, agent_from_job, is_due, permission_from_job, read_last_run};
use crate::notify::Notifier;
use crate::picker::providers_dir;
use crate::providers::load_provider;
use crate::run::io_text;
use crate::taskfile::field;
use chrono::{DateTime, FixedOffset};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The config readout of l.110–141, as the kinds use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// `scheduled_timeout_min` as a number (a non-numeric value: 30).
    pub timeout_min: u64,
    /// `${scheduled_timeout_min:-30}`, as written (printed in log lines).
    pub timeout_min_raw: String,
    /// `${plan_ahead_max:-5}`, as written (the planner prompt; a
    /// non-numeric value never caps).
    pub plan_ahead_max_raw: String,
    /// `agent_memory_lines` as bash's `tail -n` reads it: empty,
    /// non-digit or exactly `0` mean 40; `00` stays 0 (no memory at all);
    /// a count past `u32::MAX` saturates, as GNU `tail` does.
    pub memory_lines: u32,
    pub brain_root: PathBuf,
    pub mail_to: Option<String>,
    pub mail_reply_to: Option<String>,
    /// `${agent_mail_cmd:-s-nail}`.
    pub mail_cmd: String,
    /// `agent_messages_max`: empty or a non-digit gives 3.
    pub messages_max: u64,
    /// `$AGENT_MESSAGES_MAX` as text (`03` stays `03`): the routes spec
    /// prints it.
    pub messages_max_raw: String,
    /// `agent_briefs_max`: empty or a non-digit gives 2.
    pub briefs_max: u64,
    /// `$AGENT_BRIEFS_MAX` as text.
    pub briefs_max_raw: String,
}

/// `${key:-default}`, then `case … in ''|*[!0-9]*) default`, as text.
fn digits_raw_or(cfg: &Config, key: &str, default: &str) -> String {
    cfg.get(key)
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or(default)
        .to_owned()
}

/// `AGENT_MEMORY_LINES` (l.143–145): `''|*[!0-9]*|0) 40`. Bash keeps `00`,
/// which `tail -n` reads as 0, so this is read from the raw value and not
/// from `Config::agent_memory_lines`.
fn memory_lines(cfg: &Config) -> u32 {
    let raw = digits_raw_or(cfg, "agent_memory_lines", "40");
    if raw == "0" {
        return 40;
    }
    raw.parse::<u64>()
        .map_or(u32::MAX, |n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// `${key:-default}`, then `case … in ''|*[!0-9]*) default`.
fn digits_or(cfg: &Config, key: &str, default: u64) -> u64 {
    cfg.get(key)
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .map_or(default, |v| v.parse().unwrap_or(u64::MAX))
}

impl Settings {
    pub fn from_config(cfg: &Config) -> Settings {
        let non_empty = |k: &str| cfg.get(k).filter(|v| !v.is_empty()).map(str::to_owned);
        Settings {
            timeout_min: cfg.scheduled_timeout_min(),
            timeout_min_raw: cfg.scheduled_timeout_min_raw().to_owned(),
            plan_ahead_max_raw: cfg.plan_ahead_max_raw().to_owned(),
            memory_lines: memory_lines(cfg),
            brain_root: cfg.brain_root(),
            mail_to: cfg.agent_mail_to(),
            mail_reply_to: non_empty("agent_mail_reply_to"),
            mail_cmd: non_empty("agent_mail_cmd").unwrap_or_else(|| "s-nail".to_owned()),
            messages_max: digits_or(cfg, "agent_messages_max", 3),
            messages_max_raw: digits_raw_or(cfg, "agent_messages_max", "3"),
            briefs_max: digits_or(cfg, "agent_briefs_max", 2),
            briefs_max_raw: digits_raw_or(cfg, "agent_briefs_max", "2"),
        }
    }
}

/// One `ai-scheduled` invocation. An empty `runner_flag` or `job_filter`
/// means absent, as bash's `[ -n ]` reads it.
#[derive(Debug, Clone, Copy, Default)]
pub struct JobsArgs<'a> {
    /// `--runner NAME`: acts as this runner for every job.
    pub runner_flag: Option<&'a str>,
    /// `--job SLUG`: only that job (due-ness still applies).
    pub job_filter: Option<&'a str>,
    /// `--force`: due-ness (and so the schedule) is not checked.
    pub force: bool,
    /// `--dry-run`: report only; no write, no agent call, no stamp.
    pub dry_run: bool,
    /// `--show-prompt` (with `--dry-run`; 1c refuses it alone).
    pub show_prompt: bool,
}

/// What the sweep talks to besides the tree.
pub struct JobsDeps<'a> {
    pub notifier: &'a dyn Notifier,
    /// Read wherever bash calls `date`.
    pub now: &'a dyn Fn() -> DateTime<FixedOffset>,
    /// The inherited `PATH`; the call env and the mail command get
    /// `<home>/.local/bin:<path>`.
    pub path: Option<&'a OsStr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobsOutcome {
    /// Every job looked at (an absent `scheduled/` included).
    Swept,
    /// `scheduled_enabled=0`: nothing read, nothing printed.
    Disabled,
    /// A `set -e` stop; `status` is the failing command's exit status.
    Aborted { message: String, status: u8 },
}

/// The process exit status of a sweep.
pub fn exit_code(o: &JobsOutcome) -> u8 {
    match o {
        JobsOutcome::Swept | JobsOutcome::Disabled => 0,
        JobsOutcome::Aborted { status, .. } => *status,
    }
}

/// A job's `## Kind`. The planner arrives with its own task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Template,
    Monitor,
}

impl Kind {
    /// The lowercased `## Kind` value.
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "template" => Some(Kind::Template),
            "monitor" => Some(Kind::Monitor),
            _ => None,
        }
    }
}

/// A job as the loop resolves it and hands it to its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedJob {
    pub path: PathBuf,
    /// The file name without `.md`, raw (lossy when not UTF-8).
    pub slug: String,
    /// `## Project`'s first token, raw (no `canonical_project`).
    pub project: Option<String>,
    pub runner: String,
    /// `## Model` as written, for `ai_model_alias`.
    pub model_raw: String,
    /// `None`: a plain job, and no agent-layer behaviour at all.
    pub agent: Option<String>,
    /// Set exactly when `agent` is.
    pub perm: Option<Permission>,
}

/// `log`: `ai-scheduled: <msg>` on stdout.
pub(crate) fn log(out: &mut dyn Write, msg: &str) {
    let _ = writeln!(out, "ai-scheduled: {msg}");
}

/// `PATH` for the agent call and the mail command: bash's
/// `export PATH="$HOME/.local/bin:$PATH"`. With no inherited `PATH` there
/// is no trailing `:`, whose empty entry would search the current
/// directory.
pub(crate) fn call_path(ctx: &Ctx, path: Option<&OsStr>) -> OsString {
    let mut p = OsString::from(ctx.home.join(".local/bin").as_os_str());
    if let Some(rest) = path.filter(|r| !r.is_empty()) {
        p.push(":");
        p.push(rest);
    }
    p
}

/// `ai-scheduled: <path>: <error>` on `err`: bash's `set -e` stops here.
fn abort(err: &mut dyn Write, path: &Path, e: &io::Error) -> JobsOutcome {
    let message = format!("{}: {}", path.display(), io_text(e));
    let _ = writeln!(err, "ai-scheduled: {message}");
    JobsOutcome::Aborted { message, status: 1 }
}

/// awk `$1` of a one-line value.
fn first_token(v: &str) -> &str {
    v.split([' ', '\t']).find(|s| !s.is_empty()).unwrap_or("")
}

/// bash `[[:space:]]` in the C locale.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `printf '%s' "$RUNNER_FLAG" | tr -d '[:space:]' | tr '[:upper:]' '[:lower:]'`.
fn normalise_runner(flag: &str) -> String {
    flag.chars()
        .filter(|c| !c.is_ascii() || !is_space(*c as u8))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// `grep -qE '^##[[:space:]]+(Kind|Schedule)[:[:space:]]'`.
fn looks_like_job(c: &[u8]) -> bool {
    c.split(|&b| b == b'\n').any(|line| {
        let Some(rest) = line.strip_prefix(b"##") else {
            return false;
        };
        let n = rest.iter().take_while(|&&b| is_space(b)).count();
        if n == 0 {
            return false;
        }
        let name = &rest[n..];
        [&b"Kind"[..], b"Schedule"].iter().any(|k| {
            name.strip_prefix(*k)
                .and_then(|after| after.first())
                .is_some_and(|&b| b == b':' || is_space(b))
        })
    })
}

/// The entries of `scheduled/` a bash glob sees: no dotfiles, in byte
/// order (the C locale). An unreadable directory globs nothing.
fn glob(dir: &Path) -> Vec<OsString> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<OsString> = rd
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| !n.as_bytes().starts_with(b"."))
        .collect();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    names
}

/// A job file as the readers see it.
struct JobFile {
    content: Vec<u8>,
    /// bash `[ -r ]`: false only when the file cannot be opened. A
    /// directory is readable, with no content.
    readable: bool,
}

/// Reads a job. bash's readers give an unreadable file nothing, silently;
/// a directory passes `[ -r ]` and awk warns on each field read: Rust
/// prints one line instead (the tool-message departure family).
fn read_job(path: &Path, err: &mut dyn Write) -> JobFile {
    match std::fs::read(path) {
        Ok(content) => JobFile {
            content,
            readable: true,
        },
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
            ) =>
        {
            JobFile {
                content: Vec::new(),
                readable: false,
            }
        }
        Err(e) => {
            let _ = writeln!(err, "ai-scheduled: {}: {}", path.display(), io_text(&e));
            JobFile {
                content: Vec::new(),
                readable: true,
            }
        }
    }
}

/// `ai-scheduled [--runner NAME] [--job SLUG] [--force] [--dry-run]
/// [--show-prompt]`.
pub fn jobs_run(
    ctx: &Ctx,
    args: &JobsArgs,
    deps: &JobsDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> JobsOutcome {
    if !ctx.cfg.scheduled_enabled() {
        return JobsOutcome::Disabled;
    }
    let dir = ctx.tree.scheduled();
    if !dir.is_dir() {
        return JobsOutcome::Swept;
    }
    let names = glob(&dir);
    let path_of = |n: &OsStr| {
        let mut p = OsString::from(dir.as_os_str());
        p.push("/");
        p.push(n);
        PathBuf::from(p)
    };

    // A job file the glob cannot see (no .md) is named on every sweep.
    for name in &names {
        let path = path_of(name);
        if name.as_bytes().ends_with(b".md") || !path.is_file() {
            continue;
        }
        if std::fs::read(&path).is_ok_and(|c| looks_like_job(&c)) {
            log(
                out,
                &format!(
                    "WARNING: '{}' looks like a job but has no .md extension — IGNORED. Rename it to enable it.",
                    name.to_string_lossy()
                ),
            );
        }
    }

    let runner_flag = args.runner_flag.filter(|f| !f.is_empty());
    let job_filter = args.job_filter.filter(|f| !f.is_empty());
    let default_runner = ctx.cfg.default_runner();
    let settings = Settings::from_config(&ctx.cfg);
    let providers = providers_dir(ctx);

    for name in names.iter().filter(|n| n.as_bytes().ends_with(b".md")) {
        let path = path_of(name);
        let slug = String::from_utf8_lossy(&name.as_bytes()[..name.len() - 3]).into_owned();
        if job_filter.is_some_and(|f| f != slug) {
            continue;
        }

        let file = read_job(&path, err);
        let text = String::from_utf8_lossy(&file.content);
        let kind = field(&text, "Kind").to_ascii_lowercase();
        let schedule = field(&text, "Schedule");
        let project = first_token(&field(&text, "Project")).to_owned();
        let model_raw = field(&text, "Model");

        // The agent layer: an empty agent means a plain job, and every
        // agent-layer behaviour is gated on it. An unrecognised permission
        // is a hard skip, never a default.
        let agent = if file.readable {
            agent_from_job(&text)
        } else {
            None
        };
        let perm = match &agent {
            None => None,
            Some(_) => match permission_from_job(&text) {
                Ok(p) => Some(p),
                Err(_) => {
                    log(
                        out,
                        &format!(
                            "job '{slug}': unrecognised ## Permission — skipping (fix the routine file)"
                        ),
                    );
                    continue;
                }
            },
        };

        // --runner wins, else the job's ## Runner, else default_runner.
        let runner = match runner_flag {
            Some(f) => Some(normalise_runner(f)),
            None if file.readable => crate::job::runner_from_job(&text, default_runner.as_deref()),
            None => None,
        }
        .filter(|r| !r.is_empty());
        let Some(runner) = runner else {
            log(
                out,
                &format!(
                    "job '{slug}': no ## Runner and no default_runner in config — skipping (config error, not a job error)"
                ),
            );
            continue;
        };

        if kind.is_empty() {
            log(out, &format!("job '{slug}': missing ## Kind — skipping"));
            continue;
        }
        let Some(k) = Kind::parse(&kind) else {
            log(
                out,
                &format!("job '{slug}': unknown ## Kind '{kind}' — skipping"),
            );
            continue;
        };

        // A template stamps this runner onto a task: one with no provider
        // would make work no run can claim.
        if load_provider(&runner, Some(&providers), &ctx.cfg).is_err() {
            log(
                out,
                &format!(
                    "job '{slug}': unknown runner '{runner}' (no providers/{runner}.sh) — skipping"
                ),
            );
            continue;
        }

        if !args.force {
            match is_due(&schedule, read_last_run(&ctx.tree, &slug), (deps.now)()) {
                Err(_) => {
                    log(
                        out,
                        &format!(
                            "job '{slug}': invalid or missing ## Schedule ('{schedule}') — skipping"
                        ),
                    );
                    continue;
                }
                Ok(Due::NotDue) => continue,
                Ok(Due::Due) => {}
            }
        }

        let job = ResolvedJob {
            path,
            slug,
            project: (!project.is_empty()).then_some(project),
            runner,
            model_raw,
            agent,
            perm,
        };
        match k {
            Kind::Template => {
                if let Err((p, e)) = template::dispatch(ctx, args, deps, &job, &file.content, out) {
                    return abort(err, &p, &e);
                }
            }
            // bash runs it in `( … ) || log`: errexit is off inside, and
            // only the subshell's status reaches the loop.
            Kind::Monitor => {
                if let monitor::DispatchStatus::Failed(n) =
                    monitor::dispatch(ctx, &settings, &job, args, deps, out, err)
                {
                    log(
                        out,
                        &format!(
                            "job '{}': monitor dispatch failed (exit {n}) — no state write",
                            job.slug
                        ),
                    );
                }
            }
        }
    }
    JobsOutcome::Swept
}
