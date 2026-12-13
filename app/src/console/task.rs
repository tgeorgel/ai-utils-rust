//! `ai-task`: `legacy:ai-task`, bash's launcher behind the shim (bash's
//! argument loop by hand), and the native `task:sweep`, `task:exec`,
//! `task:unblock` and `task:prune-worktrees` on the `~/.config/ai-utils`
//! layout. Each calls one of `core`'s entry points: the sweep (launch, dry
//! run), a run, the unblock or the worktree prune.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ai_core::ctx::Ctx;
use ai_core::notify::NotifySend;
use ai_core::picker::{Sessions, TmuxSessions};
use ai_core::queue::task_name;
use ai_core::run::grader::{Grader, InProcess};
use ai_core::run::{ProposalLauncher, RunArgs, RunDeps, run};
use ai_core::sweep::{Spawner, SweepArgs, SweepDeps, run_state_path, sweep};
use ai_core::unblock::unblock;
use ai_core::worktree::{prune_command, prune_isolated_worktrees};
use chrono::NaiveDateTime;
use laravel::console::command;

use crate::env::NativeEnv;
use crate::legacy::io::finish;
use crate::legacy::{LegacyEnv, absolute, local_time, now};
use crate::run::{
    ExecGrader, ExecProposalLauncher, NoProposals, NoSessions, SetsidSpawner, TmuxSpawner,
    checkpoint, install_run_guard,
};

/// bash's `usage`: `sed -n '3,19p' ai-task | sed 's/^# \{0,1\}//'`.
pub const TASK_USAGE: &str = "
Usage:
  ai-task [--runner NAME] [task.md]   Launch a task. With no file argument,
                                      picks the oldest inbox task that is
                                      unblocked, using its configured runner.
  ai-task [--runner NAME] --dry-run   Show what the picker would claim and
                                      exit. Claims nothing, launches nothing.
  ai-task --unblock SLUG              Move a task out of review/ back into
                                      inbox/ and reset ## Retries to 0. Run
                                      it AFTER fixing whatever sent it there.
                                      Names the tasks it unblocks.
  ai-task --prune-worktrees           Remove the worktrees of finished tasks
                                      in ## Isolation: worktree projects.
                                      Branches are kept; dirty trees are kept.
  ai-task --run FILE [--runner NAME]  Internal mode used by tmux. Do not call
                                      directly.

";

/// bash's inbox lock wait (`INBOX_LOCK_WAIT_SEC`), for the claim and
/// `--unblock`.
const INBOX_LOCK_WAIT: Duration = Duration::from_secs(30);

/// What `ai-task` does, as bash's `MODE` leaves it (the last mode flag
/// wins).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Claim a task and start it; with `dry_run`, only say which.
    Launch,
    /// `--run FILE`: the run itself (what the tmux session executes).
    Run,
    /// `--unblock SLUG`; the slug as given, maybe empty.
    Unblock(String),
    /// `--prune-worktrees`.
    Prune,
    /// `-h`/`--help`.
    Help,
}

/// One `ai-task` invocation, as bash's argument loop leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyTask {
    pub mode: Mode,
    /// `RUNNER_FLAG`; `None` when it stayed empty.
    pub runner: Option<String>,
    /// `TASK_ARG` as typed (`--run FILE` or the positional task); `None`
    /// when it stayed empty.
    pub task: Option<String>,
    /// `--dry-run`.
    pub dry_run: bool,
}

/// bash `ai-task`'s loop (l.38–95). `Err` is a refusal: the exit status and
/// the exact stderr text. Help is returned as soon as it is seen, with
/// nothing else set, as bash prints the usage and exits there.
pub fn parse_legacy_task(args: &[String]) -> Result<LegacyTask, (u8, String)> {
    let mut mode = Mode::Launch;
    let mut runner = String::new();
    let mut task = String::new();
    let mut dry_run = false;
    // `${2:?msg}`: a missing or empty value stops bash with status 1 (D8).
    // `i` is the value's index, the option's own already passed.
    let value = |i: usize, msg: &str| match args.get(i) {
        Some(v) if !v.is_empty() => Ok(v.clone()),
        _ => Err((1, format!("ai-task: 2: {msg}\n"))),
    };
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        let arg = arg.as_str();
        i += 1;
        match arg {
            "--run" => {
                mode = Mode::Run;
                task = value(i, "--run requires a task file")?;
                i += 1;
            }
            "--runner" => {
                runner = value(i, "--runner requires a runner name")?;
                i += 1;
            }
            "--dry-run" => dry_run = true,
            "--unblock" => {
                mode = Mode::Unblock(value(i, "--unblock requires a task slug")?);
                i += 1;
            }
            "--prune-worktrees" => mode = Mode::Prune,
            "-h" | "--help" => {
                return Ok(LegacyTask {
                    mode: Mode::Help,
                    runner: None,
                    task: None,
                    dry_run: false,
                });
            }
            a if a.starts_with("--runner=") => runner = a["--runner=".len()..].to_owned(),
            a if a.starts_with("--unblock=") => {
                mode = Mode::Unblock(a["--unblock=".len()..].to_owned());
            }
            a if a.starts_with("--") => {
                return Err((1, format!("Unknown option: {a}\n{TASK_USAGE}")));
            }
            a => {
                if !task.is_empty() {
                    return Err((1, format!("Unexpected extra argument: {a}\n")));
                }
                task = a.to_owned();
            }
        }
    }
    let set = |s: String| (!s.is_empty()).then_some(s);
    Ok(LegacyTask {
        mode,
        runner: set(runner),
        task: set(task),
        dry_run,
    })
}

/// Bash-compatible ai-task, run through its shim (arguments after `--`).
#[command("legacy:ai-task")]
async fn legacy_ai_task(
    /// The arguments of `ai-task`, verbatim.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
) -> u8 {
    let env = match LegacyEnv::from_process("ai-task") {
        Ok(env) => env,
        Err(msg) => {
            let _ = writeln!(io::stderr().lock(), "{msg}");
            return finish(1);
        }
    };
    let parsed = match parse_legacy_task(&args) {
        Ok(parsed) => parsed,
        Err((status, msg)) => {
            let _ = io::stderr().lock().write_all(msg.as_bytes());
            return finish(status);
        }
    };
    let status = match &parsed.mode {
        Mode::Help => {
            let _ = io::stdout().lock().write_all(TASK_USAGE.as_bytes());
            0
        }
        Mode::Unblock(slug) => unblock_task(&env.ctx(), slug),
        Mode::Prune => prune(&env.ctx()),
        // The parser never leaves `--run` without its file.
        Mode::Run => run_task(&env, parsed.task.as_deref().unwrap_or_default(), &parsed),
        Mode::Launch => launch(&env, &parsed),
    };
    finish(status)
}

/// Claim the next inbox task (or the named one) and start its run, a
/// detached `task:exec`; with `--dry-run`, only say what would be claimed.
#[command("task:sweep")]
async fn task_sweep(
    /// Only claim a task for this runner, and run it with this runner.
    #[arg(long)]
    runner: Option<String>,
    /// Show what would be claimed; claim nothing, start nothing.
    #[arg(long)]
    dry_run: bool,
    /// A task file to claim instead of the picker's choice.
    task: Option<String>,
) -> u8 {
    let env = NativeEnv::from_process();
    let ctx = env.ctx();
    let exe = match env.exe() {
        Ok(exe) => exe,
        Err(e) => {
            let _ = writeln!(io::stderr().lock(), "ai: task:sweep: the ai binary: {e}");
            return finish(1);
        }
    };
    let spawner = SetsidSpawner::new(exe, ctx.tree.root.clone());
    // Without tmux no session can be live: bash's runs are not looked for.
    let sessions: &dyn Sessions = if env.on_path("tmux") {
        &TmuxSessions
    } else {
        &NoSessions
    };
    finish(sweep_with(
        &ctx,
        &spawner,
        sessions,
        runner.as_deref(),
        task.as_deref(),
        dry_run,
    ))
}

/// Run a claimed task (internal: what `task:sweep` starts), graded in this
/// process.
#[command("task:exec")]
async fn task_exec(
    /// The task file, in `run/`.
    file: String,
    /// The runner that does the work.
    #[arg(long)]
    runner: Option<String>,
) -> u8 {
    let ctx = NativeEnv::from_process().ctx();
    // No proposal until `review:propose` exists (D6).
    finish(guarded_run(
        &ctx,
        &file,
        runner.as_deref(),
        &NoProposals,
        &InProcess,
    ))
}

/// Move a task out of `review/` back into `inbox/`, its `## Retries` reset
/// to 0. Run it after fixing what sent it there.
#[command("task:unblock")]
async fn task_unblock(
    /// The task's slug (its file name, with or without `.md`).
    slug: String,
) -> u8 {
    finish(unblock_task(&NativeEnv::from_process().ctx(), &slug))
}

/// Remove the worktrees of finished tasks in `## Isolation: worktree`
/// projects. Branches are kept; dirty trees are kept.
#[command("task:prune-worktrees")]
async fn task_prune_worktrees() -> u8 {
    finish(prune(&NativeEnv::from_process().ctx()))
}

fn unblock_task(ctx: &Ctx, slug: &str) -> u8 {
    let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
    let o = unblock(&ctx.tree, slug, INBOX_LOCK_WAIT, &mut out, &mut err);
    ai_core::unblock::exit_code(&o)
}

fn prune(ctx: &Ctx) -> u8 {
    let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
    prune_command(ctx, &mut out, &mut err)
}

/// The sweep: claim a task (the named one, else the picker's) and start it
/// in a detached tmux session; with `--dry-run`, only say what it would
/// claim.
fn launch(env: &LegacyEnv, parsed: &LegacyTask) -> u8 {
    let spawner = TmuxSpawner {
        self_bin: env.self_bin("ai-task"),
        tasks_dir: env.tasks_dir_as_typed(),
    };
    sweep_with(
        &env.ctx(),
        &spawner,
        &TmuxSessions,
        parsed.runner.as_deref(),
        parsed.task.as_deref(),
        parsed.dry_run,
    )
}

/// The sweep with its production deps but the spawner and the session
/// check. `task` is the argument as typed.
fn sweep_with(
    ctx: &Ctx,
    spawner: &dyn Spawner,
    sessions: &dyn Sessions,
    runner: Option<&str>,
    task: Option<&str>,
    dry_run: bool,
) -> u8 {
    // bash tests the argument from its cwd; core wants it absolute. The
    // argument as typed is kept for the messages.
    let task_file = task.map(|t| absolute(Path::new(t)));
    let deps = SweepDeps {
        sessions,
        notifier: &NotifySend,
        spawner,
        prune: &prune_isolated_worktrees,
        now: wall_clock,
        lock_wait: INBOX_LOCK_WAIT,
    };
    let args = SweepArgs {
        runner_flag: runner,
        task: task_file.as_deref(),
        task_display: task.map(OsStr::new),
        dry_run,
    };
    let outcome = {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        sweep(ctx, &args, &deps, &mut out, &mut err)
    };
    ai_core::sweep::exit_code(&outcome)
}

/// `--run FILE`: one run, graded by the `ai-eval` executable (U2), its
/// proposal launched by `ai-propose` (D6).
fn run_task(env: &LegacyEnv, task: &str, parsed: &LegacyTask) -> u8 {
    let proposals = ExecProposalLauncher {
        bin: env.propose_bin(),
        tree: PathBuf::from(env.tasks_dir_as_typed()),
    };
    let grader = ExecGrader {
        bin: env.eval_bin(),
        tmp_dir: env.tmp_dir(),
    };
    guarded_run(
        &env.ctx(),
        task,
        parsed.runner.as_deref(),
        &proposals,
        &grader,
    )
}

/// One run of `task` (as typed), under the run guard (D7) from before the
/// run starts until it has returned, so through the proposal's launch too
/// (its `setsid` child is spared).
fn guarded_run(
    ctx: &Ctx,
    task: &str,
    runner: Option<&str>,
    proposals: &dyn ProposalLauncher,
    grader: &dyn Grader,
) -> u8 {
    let task_file = absolute(Path::new(task));
    // bash l.522-524: the path as typed. Core, which only sees the absolute
    // one, would print that.
    if !task_file.is_file() {
        let _ = writeln!(io::stderr().lock(), "Task file not found: {task}");
        return 1;
    }
    let guard = install_run_guard(run_state_path(&ctx.tree, &task_name(&task_file)));
    let local_now = || now().naive_local();
    let deps = RunDeps {
        notifier: &NotifySend,
        proposals,
        grader,
        now: &local_now,
        local_time: &local_time,
        project_lock_wait: None,
        checkpoint: &checkpoint,
    };
    let args = RunArgs {
        task_file: &task_file,
        runner_flag: runner,
    };
    let outcome = {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        run(ctx, &args, &deps, &mut out, &mut err)
    };
    // Whatever way the run ended, a signal delivered meanwhile ends the
    // process here, by the guard, before it is disarmed.
    checkpoint();
    drop(guard);
    ai_core::run::exit_code(&outcome)
}

/// The sweep's clock: the wall clock, and the local time it reads as.
fn wall_clock() -> (SystemTime, NaiveDateTime) {
    (SystemTime::now(), now().naive_local())
}
