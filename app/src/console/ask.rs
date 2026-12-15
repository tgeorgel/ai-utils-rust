//! `ai-ask`: `legacy:ai-ask` (bash's argument loop, by hand, behind the
//! shim) and `agent:ask` (clap, the `~/.config/ai-utils` layout). Both
//! call `core::ask::run`.

use std::io::{self, Write};
use std::path::Path;

use ai_core::ask::{AskArgs, AskDeps, USAGE, run};
use ai_core::ctx::Ctx;
use laravel::console::command;

use super::shared::native_agents_ctx;
use crate::env::NativeEnv;
use crate::legacy::io::{finish, read_stdin, stderr_is_tty, stdin_is_tty};
use crate::legacy::{LegacyEnv, local_time, now};

/// One `ai-ask` invocation, as bash's argument loop leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyAsk {
    /// `AGENT`; `None` when it stayed empty (list the agents).
    pub agent: Option<String>,
    /// `QUESTION`, joined as bash joins it.
    pub question: String,
    /// `--context`.
    pub context_only: bool,
    /// `-h`/`--help` came before any refused option: print the usage.
    pub help: bool,
}

/// bash `ai-ask`'s loop. `Err` is a refusal: the exit status and the
/// exact stderr text.
pub fn parse_legacy_ask(args: &[String]) -> Result<LegacyAsk, (u8, String)> {
    let mut agent = String::new();
    let mut question = String::new();
    let mut context_only = false;
    // `QUESTION="${QUESTION:+$QUESTION }$word"`.
    let join = |question: &mut String, word: &str| {
        if !question.is_empty() {
            question.push(' ');
        }
        question.push_str(word);
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--context" => context_only = true,
            "-h" | "--help" => {
                return Ok(LegacyAsk {
                    agent: None,
                    question: String::new(),
                    context_only: false,
                    help: true,
                });
            }
            "--" => {
                // `$*`: the remaining words, one space between them.
                let tail = rest.by_ref().map(String::as_str).collect::<Vec<_>>();
                join(&mut question, &tail.join(" "));
                break;
            }
            a if a.starts_with('-') => {
                return Err((2, format!("ai-ask: unknown option '{a}'\n{USAGE}")));
            }
            a if agent.is_empty() => agent = a.to_owned(),
            a => join(&mut question, a),
        }
    }
    Ok(LegacyAsk {
        agent: (!agent.is_empty()).then_some(agent),
        question,
        context_only,
        help: false,
    })
}

/// Bash-compatible ai-ask, run through its shim (arguments after `--`).
#[command("legacy:ai-ask")]
async fn legacy_ai_ask(
    /// The arguments of `ai-ask`, verbatim.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
) -> u8 {
    let env = match LegacyEnv::from_process("ai-ask") {
        Ok(env) => env,
        Err(msg) => {
            let _ = writeln!(io::stderr().lock(), "{msg}");
            return finish(1);
        }
    };
    let parsed = match parse_legacy_ask(&args) {
        Ok(parsed) => parsed,
        Err((status, msg)) => {
            let _ = io::stderr().lock().write_all(msg.as_bytes());
            return finish(status);
        }
    };
    if parsed.help {
        let _ = io::stdout().lock().write_all(USAGE.as_bytes());
        return finish(0);
    }
    ask(
        &env.ctx(),
        &env.default_agents_root(),
        parsed.agent.as_deref(),
        &parsed.question,
        parsed.context_only,
    )
}

/// Ask an agent a question about its own work; with no agent, list them.
#[command("agent:ask")]
async fn agent_ask(
    /// The agent to ask; none lists the agents.
    agent: Option<String>,
    /// Print what the agent would be given; no agent call.
    #[arg(long)]
    context: bool,
    /// The question (read from stdin when none is given and stdin is not
    /// a terminal).
    #[arg(trailing_var_arg = true)]
    question: Vec<String>,
) -> u8 {
    let env = NativeEnv::from_process();
    // D7: a relative `agents_root` is refused before core runs.
    let ctx = match native_agents_ctx(&env) {
        Ok(ctx) => ctx,
        Err(status) => return finish(status),
    };
    ask(
        &ctx,
        &env.default_agents_root(),
        agent.as_deref(),
        &question.join(" "),
        context,
    )
}

/// `core::ask::run` on the process streams. Stdin is read only if core
/// asks for it, and never when it is a terminal.
fn ask(
    ctx: &Ctx,
    default_agents_root: &Path,
    agent: Option<&str>,
    question: &str,
    context_only: bool,
) -> u8 {
    let read: &dyn Fn() -> io::Result<Vec<u8>> = &read_stdin;
    let args = AskArgs {
        agent,
        question,
        context_only,
        stdin: (!stdin_is_tty()).then_some(read),
    };
    let deps = AskDeps {
        default_agents_root,
        local_time: &local_time,
        stderr_tty: stderr_is_tty(),
        now: &now,
    };
    let status = {
        let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
        run(ctx, &args, &deps, &mut out, &mut err)
    };
    finish(status)
}
