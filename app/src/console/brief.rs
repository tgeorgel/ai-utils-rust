//! `ai-brief` and `ai-briefs`: `legacy:ai-brief` and `legacy:ai-briefs`,
//! bash's launchers behind the shims (bash's argument loops by hand), and
//! the native `brief:decompose` on the `~/.config/ai-utils` layout. Each
//! calls one of `core`'s entry points: the launch, the fan-out or the
//! decomposition run.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::Path;
use std::time::SystemTime;

use ai_core::brief::decompose::{BriefDeps, DecomposeArgs, decompose};
use ai_core::brief::launch::{BriefArg, BriefSpawner, LaunchDeps, launch, launch_all};
use ai_core::ctx::Ctx;
use ai_core::notify::NotifySend;
use ai_core::picker::{Sessions, TmuxSessions};
use chrono::NaiveDateTime;
use laravel::console::command;

use crate::env::NativeEnv;
use crate::legacy::io::finish;
use crate::legacy::{LegacyEnv, absolute, local_time, now};
use crate::run::{NoSessions, SetsidBriefSpawner, TmuxBriefSpawner};

/// bash `ai-brief`'s `usage`.
pub const BRIEF_USAGE: &str = "Usage:
  ai-brief [--runner NAME] [brief.md]  Decompose a brief (oldest in briefs/ if omitted)
  ai-brief --run FILE [--runner NAME]  Internal mode used by tmux; do not call directly

Output goes to backlog-for-review/ for human review. Never to inbox/.
";

/// bash `ai-briefs`'s `-h` text; its first line is the usage line of a
/// refusal.
pub const BRIEFS_USAGE: &str = "Usage: ai-briefs [--runner NAME]

Decomposes every .md brief in $TASKS_DIR/briefs/, one tmux session each.
Output goes to backlog-for-review/ for human review. Never to inbox/.
";

/// One `ai-brief` invocation, as bash's argument loop leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyBrief {
    /// `--run FILE`: the decomposition itself (what tmux runs).
    pub run: bool,
    /// `RUNNER_FLAG` as last set; `Some("")` from `--runner=`.
    pub runner: Option<String>,
    /// `BRIEF_ARG` as typed; `None` when it stayed empty.
    pub brief: Option<String>,
    /// `-h`/`--help`.
    pub help: bool,
}

/// One `ai-briefs` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyBriefs {
    /// `RUNNER_ARGS`' value; `Some("")` from `--runner=`, which every
    /// child refuses (D4).
    pub runner: Option<String>,
    pub help: bool,
}

/// `${2:?msg}`: a missing or empty value stops bash with status 1 (D10).
fn value(args: &[String], i: usize, script: &str, msg: &str) -> Result<String, (u8, String)> {
    match args.get(i) {
        Some(v) if !v.is_empty() => Ok(v.clone()),
        _ => Err((1, format!("{script}: 2: {msg}\n"))),
    }
}

/// bash `ai-brief`'s loop (l.46–80). `Err` is a refusal: the exit status
/// and the exact stderr text. Help is returned as soon as it is seen.
pub fn parse_legacy_brief(args: &[String]) -> Result<LegacyBrief, (u8, String)> {
    let mut run = false;
    let mut runner = None;
    let mut brief = String::new();
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        let arg = arg.as_str();
        i += 1;
        match arg {
            "--run" => {
                run = true;
                brief = value(args, i, "ai-brief", "--run requires a brief file")?;
                i += 1;
            }
            "--runner" => {
                runner = Some(value(
                    args,
                    i,
                    "ai-brief",
                    "--runner requires a runner name",
                )?);
                i += 1;
            }
            "-h" | "--help" => {
                return Ok(LegacyBrief {
                    run: false,
                    runner: None,
                    brief: None,
                    help: true,
                });
            }
            a if a.starts_with("--runner=") => runner = Some(a["--runner=".len()..].to_owned()),
            a if a.starts_with("--") => {
                return Err((1, format!("Unknown option: {a}\n{BRIEF_USAGE}")));
            }
            a => {
                if !brief.is_empty() {
                    return Err((1, format!("Unexpected extra argument: {a}\n")));
                }
                brief = a.to_owned();
            }
        }
    }
    Ok(LegacyBrief {
        run,
        runner,
        brief: (!brief.is_empty()).then_some(brief),
        help: false,
    })
}

/// bash `ai-briefs`'s loop (l.25–48).
pub fn parse_legacy_briefs(args: &[String]) -> Result<LegacyBriefs, (u8, String)> {
    let mut runner = None;
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        let arg = arg.as_str();
        i += 1;
        match arg {
            "--runner" => {
                runner = Some(value(
                    args,
                    i,
                    "ai-briefs",
                    "--runner requires a runner name",
                )?);
                i += 1;
            }
            "-h" | "--help" => {
                return Ok(LegacyBriefs {
                    runner: None,
                    help: true,
                });
            }
            a if a.starts_with("--runner=") => runner = Some(a["--runner=".len()..].to_owned()),
            a => {
                let usage = BRIEFS_USAGE.lines().next().unwrap_or_default();
                return Err((1, format!("Unknown argument: {a}\n{usage}\n")));
            }
        }
    }
    Ok(LegacyBriefs {
        runner,
        help: false,
    })
}

/// The shim's environment, or its refusal printed.
fn legacy_env(script: &str) -> Result<LegacyEnv, u8> {
    LegacyEnv::from_process(script).map_err(|msg| {
        let _ = writeln!(io::stderr().lock(), "{msg}");
        1
    })
}

fn refuse((status, msg): (u8, String)) -> u8 {
    let _ = io::stderr().lock().write_all(msg.as_bytes());
    status
}

/// Bash-compatible ai-brief, run through its shim (arguments after `--`).
#[command("legacy:ai-brief")]
async fn legacy_ai_brief(
    /// The arguments of `ai-brief`, verbatim.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
) -> u8 {
    let env = match legacy_env("ai-brief") {
        Ok(env) => env,
        Err(status) => return finish(status),
    };
    let parsed = match parse_legacy_brief(&args) {
        Ok(parsed) => parsed,
        Err(e) => return finish(refuse(e)),
    };
    if parsed.help {
        let _ = io::stdout().lock().write_all(BRIEF_USAGE.as_bytes());
        return finish(0);
    }
    let ctx = env.ctx();
    let runner = parsed.runner.as_deref();
    if parsed.run {
        // The parser never leaves `--run` without its file.
        let file = parsed.brief.as_deref().unwrap_or_default();
        return finish(run_brief(&ctx, file, runner));
    }
    let spawner = TmuxBriefSpawner {
        self_bin: env.self_bin("ai-brief"),
        tasks_dir: env.tasks_dir_as_typed(),
    };
    finish(launch_one(
        &ctx,
        &spawner,
        &TmuxSessions,
        runner,
        parsed.brief.as_deref(),
    ))
}

/// Bash-compatible ai-briefs, run through its shim (arguments after `--`).
#[command("legacy:ai-briefs")]
async fn legacy_ai_briefs(
    /// The arguments of `ai-briefs`, verbatim.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
) -> u8 {
    let env = match legacy_env("ai-briefs") {
        Ok(env) => env,
        Err(status) => return finish(status),
    };
    let parsed = match parse_legacy_briefs(&args) {
        Ok(parsed) => parsed,
        Err(e) => return finish(refuse(e)),
    };
    if parsed.help {
        let _ = io::stdout().lock().write_all(BRIEFS_USAGE.as_bytes());
        return finish(0);
    }
    // In-process fan-out (D5); the tmux line still names `ai-brief`.
    let spawner = TmuxBriefSpawner {
        self_bin: env.self_bin("ai-brief"),
        tasks_dir: env.tasks_dir_as_typed(),
    };
    finish(launch_every(
        &env.ctx(),
        &spawner,
        &TmuxSessions,
        parsed.runner.as_deref(),
    ))
}

/// Decompose a brief into tasks for review: the named brief, else the
/// oldest in `briefs/`, or every brief with `--all`. Each runs detached;
/// its tasks land in `backlog-for-review/`, never in `inbox/`.
#[command("brief:decompose")]
async fn brief_decompose(
    /// A brief file to decompose instead of the oldest in `briefs/`.
    #[arg(conflicts_with_all = ["all", "run"])]
    brief: Option<String>,
    /// Decompose every brief in `briefs/`, each in its own run.
    #[arg(long, conflicts_with = "run")]
    all: bool,
    /// The runner that decomposes (default: `default_runner`).
    #[arg(long)]
    runner: Option<String>,
    /// Internal: decompose FILE in this process (what a launch starts).
    #[arg(long, hide = true, value_name = "FILE")]
    run: Option<String>,
) -> u8 {
    let env = NativeEnv::from_process();
    let ctx = env.ctx();
    // An empty `--runner` is no runner: the default applies.
    let runner = runner.as_deref().filter(|r| !r.is_empty());
    if let Some(file) = run {
        return finish(run_brief(&ctx, &file, runner));
    }
    let exe = match env.exe() {
        Ok(exe) => exe,
        Err(e) => {
            let _ = writeln!(
                io::stderr().lock(),
                "ai: brief:decompose: the ai binary: {e}"
            );
            return finish(1);
        }
    };
    let spawner = SetsidBriefSpawner::new(exe, ctx.tree.root.clone());
    // Without tmux no session can be live: bash's runs are not looked for.
    let sessions: &dyn Sessions = if env.on_path("tmux") {
        &TmuxSessions
    } else {
        &NoSessions
    };
    let status = if all {
        launch_every(&ctx, &spawner, sessions, runner)
    } else {
        launch_one(&ctx, &spawner, sessions, runner, brief.as_deref())
    };
    finish(status)
}

/// One launch; `brief` is the argument as typed.
fn launch_one(
    ctx: &Ctx,
    spawner: &dyn BriefSpawner,
    sessions: &dyn Sessions,
    runner: Option<&str>,
    brief: Option<&str>,
) -> u8 {
    // bash tests the argument from its cwd; core wants it absolute. The
    // argument as typed is kept for the message.
    let path = brief.map(|b| absolute(Path::new(b)));
    let arg = brief.zip(path.as_deref()).map(|(b, p)| BriefArg {
        path: p,
        as_typed: OsStr::new(b),
    });
    let deps = LaunchDeps {
        sessions,
        spawner,
        now: wall_clock,
    };
    let outcome = {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        launch(ctx, runner, arg, &deps, &mut out, &mut err)
    };
    ai_core::brief::launch::exit_code(&outcome)
}

/// The fan-out over `briefs/*.md`.
fn launch_every(
    ctx: &Ctx,
    spawner: &dyn BriefSpawner,
    sessions: &dyn Sessions,
    runner: Option<&str>,
) -> u8 {
    let deps = LaunchDeps {
        sessions,
        spawner,
        now: wall_clock,
    };
    let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
    launch_all(ctx, runner, &deps, &mut out, &mut err)
}

/// `--run FILE`: the decomposition, `file` as typed.
fn run_brief(ctx: &Ctx, file: &str, runner: Option<&str>) -> u8 {
    let brief_file = absolute(Path::new(file));
    let deps = BriefDeps {
        notifier: &NotifySend,
        now: &wall_clock,
        local_time: &local_time,
    };
    let args = DecomposeArgs {
        brief_file: &brief_file,
        brief_display: Some(OsStr::new(file)),
        runner_flag: runner,
    };
    let outcome = {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        decompose(ctx, &args, &deps, &mut out, &mut err)
    };
    ai_core::brief::decompose::exit_code(&outcome)
}

/// The wall clock, and the local time it reads as.
fn wall_clock() -> (SystemTime, NaiveDateTime) {
    (SystemTime::now(), now().naive_local())
}
