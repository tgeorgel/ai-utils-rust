//! `ai-scheduled`: `legacy:ai-scheduled`, bash's sweep behind the shim
//! (bash's argument loop by hand), and the native `jobs:run` on the
//! `~/.config/ai-utils` layout. Both call `core`'s `jobs_run`, which runs its
//! calls on `<home>/.local/bin:<PATH>`; `notify-send` is looked up there
//! too (D6).

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};

use ai_core::ctx::Ctx;
use ai_core::notify::NotifySendOn;
use ai_core::scheduled::{JobsArgs, JobsDeps, exit_code, jobs_run};
use laravel::console::command;

use super::shared::{legacy_env, refuse, value};
use crate::env::NativeEnv;
use crate::legacy::io::finish;
use crate::legacy::{local_time, now};

/// bash `ai-scheduled`'s `usage`.
pub const SCHEDULED_USAGE: &str = "Usage:
  ai-scheduled                  Dispatch every due job in scheduled/
  ai-scheduled --job SLUG       Only that job (still honours due-ness)
  ai-scheduled --force          Ignore due-ness
  ai-scheduled --dry-run        Report only: no writes, no agent call
  ai-scheduled --show-prompt    With --dry-run: print each rendered prompt
  ai-scheduled --runner NAME    Act as this runner for every job
";

/// bash's refusal of `--show-prompt` without `--dry-run`, before the usage.
const SHOW_PROMPT_ALONE: &str = "--show-prompt is only usable together with --dry-run\n";

/// One `ai-scheduled` invocation, as bash's argument loop leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyScheduled {
    /// `RUNNER_FLAG` as last set; `None` when it stayed empty.
    pub runner: Option<String>,
    /// `JOB_FILTER` as last set; `None` when it stayed empty.
    pub job: Option<String>,
    pub force: bool,
    pub dry_run: bool,
    pub show_prompt: bool,
    /// `-h`/`--help`.
    pub help: bool,
}

/// bash `ai-scheduled`'s loop and its `--show-prompt` check (l.88–108).
/// `Err` is a refusal: the exit status and the exact stderr text. Help is
/// returned as soon as it is seen, with nothing else set.
pub fn parse_legacy_scheduled(args: &[String]) -> Result<LegacyScheduled, (u8, String)> {
    let mut runner = String::new();
    let mut job = String::new();
    let (mut force, mut dry_run, mut show_prompt) = (false, false, false);
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        let arg = arg.as_str();
        i += 1;
        match arg {
            "--runner" => {
                runner = value(args, i, "ai-scheduled", "--runner requires a runner name")?;
                i += 1;
            }
            "--job" => {
                job = value(args, i, "ai-scheduled", "--job requires a job slug")?;
                i += 1;
            }
            "--dry-run" => dry_run = true,
            "--show-prompt" => show_prompt = true,
            "--force" => force = true,
            "-h" | "--help" => {
                return Ok(LegacyScheduled {
                    runner: None,
                    job: None,
                    force: false,
                    dry_run: false,
                    show_prompt: false,
                    help: true,
                });
            }
            a if a.starts_with("--runner=") => runner = a["--runner=".len()..].to_owned(),
            a if a.starts_with("--job=") => job = a["--job=".len()..].to_owned(),
            a => return Err((1, format!("Unknown option: {a}\n{SCHEDULED_USAGE}"))),
        }
    }
    if show_prompt && !dry_run {
        return Err((1, format!("{SHOW_PROMPT_ALONE}{SCHEDULED_USAGE}")));
    }
    let set = |s: String| (!s.is_empty()).then_some(s);
    Ok(LegacyScheduled {
        runner: set(runner),
        job: set(job),
        force,
        dry_run,
        show_prompt,
        help: false,
    })
}

/// Bash-compatible ai-scheduled, run through its shim (arguments after `--`).
#[command("legacy:ai-scheduled")]
async fn legacy_ai_scheduled(
    /// The arguments of `ai-scheduled`, verbatim.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
) -> u8 {
    let env = match legacy_env("ai-scheduled") {
        Ok(env) => env,
        Err(status) => return finish(status),
    };
    let parsed = match parse_legacy_scheduled(&args) {
        Ok(parsed) => parsed,
        Err(e) => return finish(refuse(e)),
    };
    if parsed.help {
        let _ = io::stdout().lock().write_all(SCHEDULED_USAGE.as_bytes());
        return finish(0);
    }
    let args = JobsArgs {
        runner_flag: parsed.runner.as_deref(),
        job_filter: parsed.job.as_deref(),
        force: parsed.force,
        dry_run: parsed.dry_run,
        show_prompt: parsed.show_prompt,
    };
    finish(sweep(
        &env.ctx(),
        &args,
        env.path.as_deref(),
        env.jobs_path(),
    ))
}

/// Dispatch the recurring jobs of `scheduled/` that are due (every one
/// with `--force`). Template jobs render into the review queue; monitors
/// and planners make one agent call each.
#[command("jobs:run")]
async fn jobs_run_command(
    /// Act as this runner for every job, whatever the job files say.
    #[arg(long)]
    runner: Option<String>,
    /// Only this job (its schedule still applies).
    #[arg(long, value_name = "SLUG")]
    job: Option<String>,
    /// Ignore the schedules: dispatch every job.
    #[arg(long)]
    force: bool,
    /// Report what would happen: no write, no agent call, no stamp.
    #[arg(long)]
    dry_run: bool,
    /// With --dry-run: also print each rendered prompt.
    #[arg(long)]
    show_prompt: bool,
) -> u8 {
    if show_prompt && !dry_run {
        let _ = io::stderr().lock().write_all(SHOW_PROMPT_ALONE.as_bytes());
        return finish(1);
    }
    let env = NativeEnv::from_process();
    let args = JobsArgs {
        runner_flag: runner.as_deref(),
        job_filter: job.as_deref(),
        force,
        dry_run,
        show_prompt,
    };
    finish(sweep(
        &env.ctx(),
        &args,
        env.path.as_deref(),
        env.jobs_path(),
    ))
}

/// The sweep. `path` is the inherited `PATH`, which core prefixes for the
/// calls and the mail command; `notify-send` is looked up on `jobs_path`,
/// the prefixed one (D6).
fn sweep(ctx: &Ctx, args: &JobsArgs, path: Option<&OsStr>, jobs_path: OsString) -> u8 {
    let notifier = NotifySendOn { path: jobs_path };
    let deps = JobsDeps {
        notifier: &notifier,
        now: &now,
        local_time: &local_time,
        path,
    };
    let outcome = {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        jobs_run(ctx, args, &deps, &mut out, &mut err)
    };
    exit_code(&outcome)
}
