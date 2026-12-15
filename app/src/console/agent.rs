//! `ai-agent`: `legacy:ai-agent`, bash's read-only view behind the shim
//! (bash's argument loop by hand), and the native `agent:list`,
//! `agent:show`, `agent:validate` and `agent:publish-plan` on the
//! `~/.config/ai-utils` layout. All of them call `core::agents`, which
//! writes nothing, anywhere.
//!
//! The native commands refuse a relative `agents_root` before core runs
//! (D7); the legacy one keeps bash's reading, relative to the cwd.

use std::io::{self, Write};
use std::path::Path;

use ai_core::agents::{agents_dir, list, publish_plan, show, validate};
use ai_core::ctx::Ctx;
use laravel::console::command;

use super::shared::{legacy_env, refuse, value};
use crate::env::NativeEnv;
use crate::legacy::io::finish;
use crate::legacy::now;

/// bash `ai-agent`'s `usage`.
pub const AGENT_USAGE: &str = "Usage:
  ai-agent                        List every routine, grouped by agent
  ai-agent --list                 Same
  ai-agent --show SLUG            Charter headers, then that routine verbatim
  ai-agent --validate             Check every charter and routine (exit 1 on error)
  ai-agent --publish-plan [SLUG]  Print the cp command(s) to publish; runs nothing
";

/// What `ai-agent` shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentMode {
    List,
    /// `--show SLUG`; the slug may be empty (`--show=`).
    Show(String),
    Validate,
    /// `--publish-plan [SLUG]`; `None` for every routine.
    PublishPlan(Option<String>),
}

/// One `ai-agent` invocation, as bash's argument loop leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyAgent {
    pub mode: AgentMode,
    /// `-h`/`--help`.
    pub help: bool,
}

/// bash `ai-agent`'s loop (l.48–62). `Err` is a refusal: the exit status
/// and the exact stderr text. Help is returned as soon as it is seen.
///
/// Bash keeps one `ARG_SLUG` for `--show` and `--publish-plan`: the last
/// mode wins, with whatever slug was last set (`--show a --publish-plan`
/// plans `a`).
pub fn parse_legacy_agent(args: &[String]) -> Result<LegacyAgent, (u8, String)> {
    #[derive(Clone, Copy)]
    enum Kind {
        List,
        Show,
        Validate,
        PublishPlan,
    }
    let mut kind = Kind::List;
    let mut slug = String::new();
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        let arg = arg.as_str();
        i += 1;
        match arg {
            "--list" => kind = Kind::List,
            "--show" => {
                kind = Kind::Show;
                slug = value(args, i, "ai-agent", "--show requires a routine slug")?;
                i += 1;
            }
            "--validate" => kind = Kind::Validate,
            "--publish-plan" => {
                kind = Kind::PublishPlan;
                // An optional positional slug, but never a flag.
                if let Some(next) = args.get(i).filter(|a| !a.starts_with('-')) {
                    slug = next.clone();
                    i += 1;
                }
            }
            "-h" | "--help" => {
                return Ok(LegacyAgent {
                    mode: AgentMode::List,
                    help: true,
                });
            }
            a if a.starts_with("--show=") => {
                kind = Kind::Show;
                slug = a["--show=".len()..].to_owned();
            }
            a if a.starts_with("--publish-plan=") => {
                kind = Kind::PublishPlan;
                slug = a["--publish-plan=".len()..].to_owned();
            }
            a => return Err((1, format!("Unknown option: {a}\n{AGENT_USAGE}"))),
        }
    }
    let mode = match kind {
        Kind::List => AgentMode::List,
        Kind::Show => AgentMode::Show(slug),
        Kind::Validate => AgentMode::Validate,
        Kind::PublishPlan => AgentMode::PublishPlan((!slug.is_empty()).then_some(slug)),
    };
    Ok(LegacyAgent { mode, help: false })
}

/// Bash-compatible ai-agent, run through its shim (arguments after `--`).
#[command("legacy:ai-agent")]
async fn legacy_ai_agent(
    /// The arguments of `ai-agent`, verbatim.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
) -> u8 {
    let env = match legacy_env("ai-agent") {
        Ok(env) => env,
        Err(status) => return finish(status),
    };
    let parsed = match parse_legacy_agent(&args) {
        Ok(parsed) => parsed,
        Err(e) => return finish(refuse(e)),
    };
    if parsed.help {
        let _ = io::stdout().lock().write_all(AGENT_USAGE.as_bytes());
        return finish(0);
    }
    finish(view(&env.ctx(), &env.default_agents_root(), &parsed.mode))
}

/// List every routine, grouped by agent, with its kind, schedule,
/// permission and whether it is published.
#[command("agent:list")]
async fn agent_list() -> u8 {
    native(&AgentMode::List)
}

/// Print a routine under its agent's charter headers.
#[command("agent:show")]
async fn agent_show(
    /// The routine's slug (its file name without `.md`).
    slug: String,
) -> u8 {
    native(&AgentMode::Show(slug))
}

/// Check every charter and routine; status 1 on any error.
#[command("agent:validate")]
async fn agent_validate() -> u8 {
    native(&AgentMode::Validate)
}

/// Print the `cp` commands that would publish routines into `scheduled/`.
/// Runs none of them.
#[command("agent:publish-plan")]
async fn agent_publish_plan(
    /// Only this routine.
    slug: Option<String>,
) -> u8 {
    native(&AgentMode::PublishPlan(slug))
}

/// A native view: D7's refusal first, then core on the native layout.
fn native(mode: &AgentMode) -> u8 {
    let env = NativeEnv::from_process();
    if let Some(msg) = env.agents_root_error() {
        let _ = writeln!(io::stderr().lock(), "{msg}");
        return finish(1);
    }
    finish(view(&env.ctx(), &env.default_agents_root(), mode))
}

/// `agents_dir` once (its warning, once), then the mode, on the process
/// streams.
fn view(ctx: &Ctx, default_agents_root: &Path, mode: &AgentMode) -> u8 {
    let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
    let view = agents_dir(&ctx.cfg, default_agents_root, &mut err);
    match mode {
        AgentMode::List => list(ctx, &view, &mut out),
        AgentMode::Show(slug) => show(ctx, &view, slug, &mut out, &mut err),
        AgentMode::Validate => validate(ctx, &view, now(), &mut out),
        AgentMode::PublishPlan(slug) => publish_plan(ctx, &view, slug.as_deref(), &mut out),
    }
}
