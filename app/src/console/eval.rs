//! `ai-eval`: `legacy:ai-eval` (bash's argument loop, by hand, behind the
//! shim) and `task:eval` (clap, the `~/.config/ai-utils` layout). Both
//! call `core::eval::evaluate` and put its report where bash's `emit` does:
//! `OUTPUT_FILE`, else stdout.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::SystemTime;

use ai_core::ctx::Ctx;
use ai_core::eval::{EvalArgs, USAGE, WorktreeInputs, evaluate};
use laravel::console::command;

use crate::env::NativeEnv;
use crate::legacy::io::finish;
use crate::legacy::{LegacyEnv, local_time};

/// One `ai-eval` invocation, as bash's argument loop leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyEval {
    /// `RUNNER_FLAG`; `None` when it stayed empty.
    pub runner: Option<String>,
    /// `MODEL_FLAG`; `None` when it stayed empty.
    pub model: Option<String>,
    /// `TASK_FILE` as typed, never empty.
    pub task: String,
    /// `RESULT_FILE` as typed, never empty.
    pub result: String,
    /// `OUTPUT_FILE`; `None` when absent or empty (the report goes to
    /// stdout).
    pub output: Option<String>,
    /// `-h`/`--help` came before any refused option: print the usage, with
    /// nothing else set.
    pub help: bool,
}

/// bash `ai-eval`'s loop and its checks (l.64–125). `Err` is a refusal: the
/// exit status and the exact stderr text. The loop runs to its end before
/// the positionals are counted, so `-h` or an unknown option after a
/// fourth positional still wins.
pub fn parse_legacy_eval(args: &[String]) -> Result<LegacyEval, (u8, String)> {
    let mut runner = String::new();
    let mut model = String::new();
    let mut positional: Vec<&str> = Vec::new();
    // `${2:?msg}`: a missing or empty value stops bash with status 1 (D8).
    let value = |v: Option<&String>, msg: &str| match v {
        Some(v) if !v.is_empty() => Ok(v.clone()),
        _ => Err((1, format!("ai-eval: 2: {msg}\n"))),
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--runner" => runner = value(rest.next(), "--runner requires a runner name")?,
            "--model" => model = value(rest.next(), "--model requires a model id")?,
            "-h" | "--help" => {
                return Ok(LegacyEval {
                    runner: None,
                    model: None,
                    task: String::new(),
                    result: String::new(),
                    output: None,
                    help: true,
                });
            }
            "--" => positional.extend(rest.by_ref().map(String::as_str)),
            a if a.starts_with("--runner=") => runner = a["--runner=".len()..].to_owned(),
            a if a.starts_with("--model=") => model = a["--model=".len()..].to_owned(),
            a if a.starts_with("--") => {
                return Err((2, format!("ai-eval: unknown option: {a}\n{USAGE}")));
            }
            a => positional.push(a),
        }
    }
    if let Some(extra) = positional.get(3) {
        return Err((
            2,
            format!("ai-eval: unexpected extra argument: {extra}\n{USAGE}"),
        ));
    }
    let at = |i: usize| positional.get(i).copied().unwrap_or_default().to_owned();
    let (task, result, output) = (at(0), at(1), at(2));
    // Every bad invocation is 2, never 1: it must not burn a retry.
    if task.is_empty() || result.is_empty() {
        return Err((2, USAGE.to_owned()));
    }
    let set = |s: String| (!s.is_empty()).then_some(s);
    Ok(LegacyEval {
        runner: set(runner),
        model: set(model),
        task,
        result,
        output: set(output),
        help: false,
    })
}

/// Bash-compatible ai-eval, run through its shim (arguments after `--`).
#[command("legacy:ai-eval")]
async fn legacy_ai_eval(
    /// The arguments of `ai-eval`, verbatim.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
) -> u8 {
    let env = match LegacyEnv::from_process("ai-eval") {
        Ok(env) => env,
        Err(msg) => {
            let _ = writeln!(io::stderr().lock(), "{msg}");
            return finish(1);
        }
    };
    let parsed = match parse_legacy_eval(&args) {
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
    let ai_runner = env.ai_runner();
    let worktree = env.worktree_inputs();
    grade(
        &env.ctx(),
        &Grading {
            task: Path::new(&parsed.task),
            result: Path::new(&parsed.result),
            output: parsed.output.as_deref().map(Path::new),
            runner: parsed.runner.as_deref(),
            model: parsed.model.as_deref(),
            ai_runner: ai_runner.as_deref(),
            worktree: worktree.as_ref(),
        },
    )
}

/// Grade a finished task's result against its test command and acceptance
/// criteria. Exit: 0 pass, 1 fail, 2 nothing to grade, 3 inconclusive,
/// 4 test command timed out, 5 unsatisfiable criteria. `AI_RUNNER` and the
/// `AI_WORKTREE` variables are ignored: a worktree task is graded in the
/// main working directory.
#[command("task:eval")]
async fn task_eval(
    /// The task file.
    task: String,
    /// The result (report) file to grade.
    result: String,
    /// Where the verdict report goes; stdout when absent.
    output: Option<String>,
    /// Runner that grades (else `eval_runner`, else `default_runner`).
    #[arg(long)]
    runner: Option<String>,
    /// Model the grader uses (else `eval_model`, the task's, `default_model`).
    #[arg(long)]
    model: Option<String>,
) -> u8 {
    let env = NativeEnv::from_process();
    grade(
        &env.ctx(),
        &Grading {
            task: Path::new(&task),
            result: Path::new(&result),
            output: output.as_deref().filter(|o| !o.is_empty()).map(Path::new),
            runner: runner.as_deref(),
            model: model.as_deref(),
            ai_runner: None,
            worktree: None,
        },
    )
}

/// One grading: the paths as typed, the flags, and what `ai-task` exports.
struct Grading<'a> {
    task: &'a Path,
    result: &'a Path,
    output: Option<&'a Path>,
    runner: Option<&'a str>,
    model: Option<&'a str>,
    ai_runner: Option<&'a str>,
    worktree: Option<&'a WorktreeInputs>,
}

/// `evaluate`, then bash's `emit`: the report to `output`, else stdout,
/// nothing when there is none. The children inherit this process's
/// environment, as bash's do, so no variable is passed on by hand.
fn grade(ctx: &Ctx, g: &Grading) -> u8 {
    let args = EvalArgs {
        task_file: g.task,
        result_file: g.result,
        runner_flag: g.runner,
        ai_runner: g.ai_runner,
        model_flag: g.model,
        worktree: g.worktree,
        env: &[],
        now: &SystemTime::now,
        local_time: &local_time,
        // No run guard here: a signal ends the evaluation as by default.
        checkpoint: &|| {},
    };
    let evaluation = evaluate(ctx, &args, &mut io::stderr().lock());
    if let Some(report) = &evaluation.report {
        match g.output {
            Some(path) => {
                // `printf … > "$OUTPUT_FILE"` failing stops bash's `set -e`.
                if let Err(e) = fs::write(path, report) {
                    let _ = writeln!(io::stderr().lock(), "ai-eval: {}: {e}", path.display());
                    return finish(1);
                }
            }
            None => {
                let _ = io::stdout().lock().write_all(report.as_bytes());
            }
        }
    }
    finish(evaluation.code.code())
}
