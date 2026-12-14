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
pub mod planner;
pub mod routes;
pub mod template;

use crate::config::Config;
use crate::ctx::Ctx;
use crate::job::{
    Due, Permission, agent_from_job, is_due, permission_from_job, read_last_run, stamp_job_run,
};
use crate::notify::Notifier;
use crate::picker::providers_dir;
use crate::providers::limit::{call_limit, effective_reset, local_minute, pause_runner};
use crate::providers::{RunRequest, load_provider};
use crate::run::io_text;
use crate::taskfile::field;
use chrono::{DateTime, FixedOffset};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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
    /// The local time of an epoch: a usage limit's reset time.
    pub local_time: &'a dyn Fn(i64) -> DateTime<FixedOffset>,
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

/// A job's `## Kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Template,
    Monitor,
    Planner,
}

impl Kind {
    /// The lowercased `## Kind` value.
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "template" => Some(Kind::Template),
            "monitor" => Some(Kind::Monitor),
            "planner" => Some(Kind::Planner),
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
    jobs_path(&ctx.home, path)
}

/// `<home>/.local/bin`, then `:<path>` when `path` is set and non-empty:
/// bash `ai-scheduled`'s `export PATH="$HOME/.local/bin:$PATH"`. The `PATH`
/// of the calls and the mail command, and the one the app looks
/// `notify-send` up on (D6). `path` is the inherited `PATH`, read by the
/// caller.
pub fn jobs_path(home: &Path, path: Option<&OsStr>) -> OsString {
    let mut p = OsString::from(home.join(".local/bin").as_os_str());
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

/// `ai-scheduled: <path>: <error>` on `err`, where bash prints the failing
/// tool's message and carries on (errexit off).
pub(super) fn report(err: &mut dyn Write, path: &Path, e: &io::Error) {
    let _ = writeln!(err, "ai-scheduled: {}: {}", path.display(), io_text(e));
}

/// `<dir>/<name>`, concatenated as bash does (a name may hold `/`, and an
/// absolute one does not replace `dir`).
pub(crate) fn concat(dir: &Path, name: impl AsRef<OsStr>) -> PathBuf {
    let mut p = OsString::from(dir.as_os_str());
    p.push("/");
    p.push(name);
    PathBuf::from(p)
}

/// `$(cat file)`: trailing newlines removed; a failed read prints a line
/// and reads as empty.
pub(super) fn cat(path: &Path, err: &mut dyn Write) -> String {
    match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b)
            .trim_end_matches('\n')
            .to_owned(),
        Err(e) => {
            report(err, path, &e);
            String::new()
        }
    }
}

/// `show_prompt` (l.488).
pub(super) fn show_prompt(out: &mut dyn Write, slug: &str, prompt: &str) {
    let _ = write!(
        out,
        "----- PROMPT (job {slug}) -----\n{prompt}\n----- END PROMPT (job {slug}) -----\n"
    );
}

/// `cooldown_active <runner>` (l.188): the marker is a regular file
/// modified less than `auth_cooldown_min` minutes before `now` (a marker
/// dated in the future is active). `now` is the injected clock
/// (`deps.now`): bash's `find -mmin -N` reads the wall clock, which is what
/// `deps.now` is in production. A window that is not a plain number makes
/// `find` fail, so nothing is active; this is why
/// `picker::runner_available`, which falls back to 30, is not reused.
pub fn cooldown_active(ctx: &Ctx, runner: &str, now: SystemTime) -> bool {
    let Some(marker) = ctx.tree.cooldown_path(runner) else {
        return false;
    };
    let Ok(md) = std::fs::metadata(&marker) else {
        return false;
    };
    if !md.is_file() {
        return false;
    }
    let raw = ctx
        .cfg
        .get("auth_cooldown_min")
        .filter(|v| !v.is_empty())
        .unwrap_or("30");
    if !raw.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Ok(min) = raw.parse::<u64>() else {
        return false;
    };
    let Ok(mtime) = md.modified() else {
        return false;
    };
    match now.duration_since(mtime) {
        Ok(age) => age < Duration::from_secs(min.saturating_mul(60)),
        Err(_) => true,
    }
}

/// What an agentic kind's subshell exits with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchStatus {
    Ok,
    /// A non-zero status: the loop logs `<kind> dispatch failed (exit N)
    /// — no state write`.
    Failed(i32),
}

/// The outcome of [`agent_call`].
pub(super) enum Answer {
    /// Nothing more to do: the provider did not load, or an auth failure
    /// was handled (marker, log line, notification).
    Done(DispatchStatus),
    /// The exit status and the answer (`$(ai_json_text …)`: trailing
    /// newlines stripped, empty when there is none).
    Text { rc: i32, text: String },
}

/// The agent call shared by the monitor and the planner (l.641–668,
/// l.869–889): `load_provider` (a failure is `return 1`), the job's model
/// through `ai_model_alias`, no working directory, `scheduled_timeout_min`,
/// stdout and stderr to two separate files, never merged; then the auth
/// check on both captures. An auth failure pauses only this runner, and a
/// good call never clears its marker. `label` names the kind in the
/// notification (`Monitor`, `Planner`).
#[allow(clippy::too_many_arguments)]
pub(super) fn agent_call(
    ctx: &Ctx,
    settings: &Settings,
    job: &ResolvedJob,
    prompt: String,
    deps: &JobsDeps,
    label: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Answer {
    let (slug, runner) = (job.slug.as_str(), job.runner.as_str());
    let provider = match load_provider(
        runner,
        Some(&providers_dir(ctx)),
        &ctx.cfg,
        ctx.cli_path.as_deref(),
    ) {
        Ok(p) => p,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            return Answer::Done(DispatchStatus::Failed(1));
        }
    };
    let model = provider.model_alias(&job.model_raw);
    let (json, errf) = match (
        tempfile::NamedTempFile::new(),
        tempfile::NamedTempFile::new(),
    ) {
        (Ok(j), Ok(e)) => (j, e),
        (Err(e), _) | (_, Err(e)) => {
            // bash goes on with an empty path, and the call answers nothing.
            let _ = writeln!(err, "ai-scheduled: mktemp: {}", io_text(&e));
            return Answer::Text {
                rc: 1,
                text: String::new(),
            };
        }
    };
    let req = RunRequest {
        prompt,
        model,
        workdir: None,
        timeout: Duration::from_secs(settings.timeout_min.saturating_mul(60)),
        json_out: json.path().to_path_buf(),
        err_out: errf.path().to_path_buf(),
        env: vec![(
            "PATH".to_owned(),
            call_path(ctx, deps.path).to_string_lossy().into_owned(),
        )],
    };
    let rc = match provider.run(&req) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(err, "ai-scheduled: {}: {}", provider.name(), io_text(&e));
            127
        }
    };

    let now = SystemTime::from((deps.now)());
    let cooldown = Duration::from_secs(ctx.cfg.auth_cooldown_min().saturating_mul(60));
    if provider.is_auth_failure(json.path()) || provider.is_auth_failure(errf.path()) {
        if let Some(marker) = ctx.tree.cooldown_path(runner)
            && let Err(e) = pause_runner(&marker, None, now, cooldown)
        {
            report(err, &marker, &e);
        }
        drop((json, errf));
        log(
            out,
            &format!(
                "job '{slug}': auth failure on runner '{runner}' — deferred, no state write, that runner paused"
            ),
        );
        deps.notifier.critical(
            &format!("ai-scheduled [{runner}]: Auth Failure"),
            &format!("{label} '{slug}' deferred: re-authenticate this runner."),
        );
        return Answer::Done(DispatchStatus::Ok);
    }
    if let Some(limit) = call_limit(
        provider.as_ref(),
        rc,
        json.path(),
        errf.path(),
        now,
        deps.local_time,
    ) {
        if let Some(marker) = ctx.tree.cooldown_path(runner)
            && let Err(e) = pause_runner(&marker, Some(&limit), now, cooldown)
        {
            report(err, &marker, &e);
        }
        drop((json, errf));
        let until = effective_reset(limit.reset, now).map_or_else(
            || "the cooldown ends".to_owned(),
            |r| local_minute(r, deps.local_time),
        );
        log(
            out,
            &format!(
                "job '{slug}': usage limit on runner '{runner}' — deferred, no state write, that runner paused until {until}"
            ),
        );
        deps.notifier.critical(
            &format!("ai-scheduled [{runner}]: Usage Limit"),
            &format!("{label} '{slug}' deferred: {runner} is paused until {until}."),
        );
        return Answer::Done(DispatchStatus::Ok);
    }
    let text = provider.json_text(json.path());
    Answer::Text { rc, text }
}

/// The run's last command, `stamp_job_run`: `mkdir -p .state` then the
/// `.run` file. A failure prints a line; its status is the subshell's.
pub(super) fn stamp(ctx: &Ctx, slug: &str, deps: &JobsDeps, err: &mut dyn Write) -> DispatchStatus {
    let state = ctx.tree.sched_state();
    if let Err(e) = std::fs::create_dir_all(&state) {
        report(err, &state, &e);
        return DispatchStatus::Failed(1);
    }
    if let Err(e) = stamp_job_run(&ctx.tree, slug, (deps.now)()) {
        report(err, &concat(&state, format!("{slug}.run")), &e);
        return DispatchStatus::Failed(1);
    }
    DispatchStatus::Ok
}

/// awk `$1` of a one-line value.
pub(crate) fn first_token(v: &str) -> &str {
    v.split([' ', '\t']).find(|s| !s.is_empty()).unwrap_or("")
}

/// bash `[[:space:]]` in the C locale.
pub(crate) fn is_space(b: u8) -> bool {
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
pub(super) fn glob(dir: &Path) -> Vec<OsString> {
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
        if load_provider(&runner, Some(&providers), &ctx.cfg, ctx.cli_path.as_deref()).is_err() {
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
            Kind::Monitor | Kind::Planner => {
                let (name, status) = if k == Kind::Monitor {
                    (
                        "monitor",
                        monitor::dispatch(ctx, &settings, &job, args, deps, out, err),
                    )
                } else {
                    (
                        "planner",
                        planner::dispatch(ctx, &settings, &job, args, deps, out, err),
                    )
                };
                if let DispatchStatus::Failed(n) = status {
                    log(
                        out,
                        &format!(
                            "job '{}': {name} dispatch failed (exit {n}) — no state write",
                            job.slug
                        ),
                    );
                }
            }
        }
    }
    JobsOutcome::Swept
}
