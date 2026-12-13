//! `ai-eval`: grade a finished task against its `## Test Command` and
//! `## Acceptance Criteria`.
//!
//! Flag parsing belongs to the command-line shim; [`evaluate`] takes the
//! parsed arguments, and the environment inputs bash reads (`AI_RUNNER`, the
//! worktree triple) as arguments. The report is returned, not written: the
//! caller puts it where bash's `emit` would (OUTPUT_FILE, else stdout).

mod prompt;
mod tests_cmd;

use crate::ctx::Ctx;
use crate::project::project_instructions;
use crate::providers::limit::{UsageLimit, call_limit};
use crate::providers::{RunRequest, load_provider};
use crate::taskfile::{model_from_task_file, project_from_task_file};
use crate::worktree::rewrite_workdir_paths;
use chrono::{DateTime, FixedOffset};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tests_cmd::Tests;

/// `ai-eval`'s usage text, as bash prints it.
pub const USAGE: &str = "\
Usage: ai-eval [--runner NAME] [--model ID] TASK_FILE RESULT_FILE [OUTPUT_FILE]

  --runner NAME  Runner that grades this task. Then $AI_RUNNER (set by
                 ai-task), then eval_runner from config, then default_runner.
                 Selectable independently of the task's own ## Runner so a
                 cheap runner can grade an expensive one, or so a different
                 provider can cross-check the one that did the work.
  --model ID     Model the grader uses. Then eval_model from config, then the
                 task's ## Model, then default_model. Graded independently of
                 the task's model because ## Model is a choice about doing the
                 work, not about judging it.

Exit: 0 pass, 1 fail, 2 nothing to grade, 3 inconclusive (auth/empty verdict),
      4 inconclusive (test command timed out),
      5 unsatisfiable acceptance criteria (no retry; needs a human).
";

/// bash's `AI_WORKTREE` / `AI_MAIN_WORKDIR` / `AI_CONTAINER_PATH`, set when
/// the task ran in its own worktree.
#[derive(Debug, Clone)]
pub struct WorktreeInputs {
    pub worktree: PathBuf,
    pub main_workdir: PathBuf,
    pub container_path: String,
}

/// The parsed `ai-eval` invocation.
#[derive(Clone, Copy)]
pub struct EvalArgs<'a> {
    pub task_file: &'a Path,
    pub result_file: &'a Path,
    /// `--runner`.
    pub runner_flag: Option<&'a str>,
    /// `$AI_RUNNER`.
    pub ai_runner: Option<&'a str>,
    /// `--model`.
    pub model_flag: Option<&'a str>,
    pub worktree: Option<&'a WorktreeInputs>,
    /// Variables the caller exported, which bash's `ai-eval` inherits and
    /// passes on to the test commands and the grader's call (`ai-task`'s
    /// worktree triple). `ai_runner` is added to the grader's on top.
    pub env: &'a [(String, String)],
    /// The wall clock a grader's usage limit is read against, after the
    /// call.
    pub now: &'a dyn Fn() -> SystemTime,
    /// The local time of an epoch: a usage limit's reset time.
    pub local_time: &'a dyn Fn(i64) -> DateTime<FixedOffset>,
    /// Called right after each child the evaluation waits for (every test
    /// command, the grader's call): see [`crate::run::RunDeps::checkpoint`].
    pub checkpoint: &'a dyn Fn(),
}

/// `ai-eval`'s exit status. The numbers are the interface `ai-task` branches
/// on: see [`EvalCode::code`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvalCode {
    Pass,
    Fail,
    /// No criteria and no passing test command, or a bad invocation.
    NothingToGrade,
    /// Grader auth failure or empty verdict.
    Inconclusive,
    /// A `## Test Command` timed out.
    TestTimeout,
    /// The criteria cannot be met as written.
    Unsatisfiable,
}

impl EvalCode {
    /// The bash exit status: 0 pass, 1 fail, 2 nothing to grade,
    /// 3 inconclusive, 4 test timeout, 5 unsatisfiable.
    pub fn code(self) -> u8 {
        match self {
            EvalCode::Pass => 0,
            EvalCode::Fail => 1,
            EvalCode::NothingToGrade => 2,
            EvalCode::Inconclusive => 3,
            EvalCode::TestTimeout => 4,
            EvalCode::Unsatisfiable => 5,
        }
    }

    /// The code of an `ai-eval` exit status, as bash's chain reads it:
    /// 3, 4, 5, 2, 1 and 0 are themselves; anything else falls to the
    /// chain's tail, PASS.
    pub fn from_status(status: i32) -> EvalCode {
        match status {
            1 => EvalCode::Fail,
            2 => EvalCode::NothingToGrade,
            3 => EvalCode::Inconclusive,
            4 => EvalCode::TestTimeout,
            5 => EvalCode::Unsatisfiable,
            _ => EvalCode::Pass,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluation {
    pub code: EvalCode,
    /// Exactly what bash's `emit` writes (`printf '%s\n'`), final newline
    /// included; `None` when bash emits nothing.
    pub report: Option<String>,
    /// The grader's usage limit (code `Inconclusive`, exit 3, as for an
    /// auth failure): the caller pauses the grader with it.
    pub limit: Option<UsageLimit>,
}

impl Evaluation {
    fn silent(code: EvalCode) -> Evaluation {
        Evaluation {
            code,
            report: None,
            limit: None,
        }
    }
}

/// Runs `ai-eval` on `args`. Everything bash prints to stderr goes to `err`.
pub fn evaluate(ctx: &Ctx, args: &EvalArgs, err: &mut dyn Write) -> Evaluation {
    // Every bad invocation is 2, never 1: it must not burn a retry.
    if args.task_file.as_os_str().is_empty() || args.result_file.as_os_str().is_empty() {
        let _ = err.write_all(USAGE.as_bytes());
        return Evaluation::silent(EvalCode::NothingToGrade);
    }
    for (what, path) in [("task", args.task_file), ("result", args.result_file)] {
        if !path.is_file() {
            let _ = writeln!(err, "ai-eval: {what} file not found: {}", path.display());
            return Evaluation::silent(EvalCode::NothingToGrade);
        }
    }

    // `[ -n "$WORKTREE" ]`: an empty path is bash's unset variable.
    let worktree = args.worktree.filter(|w| !w.worktree.as_os_str().is_empty());
    let task = match worktree {
        Some(wt) => {
            // Never the main tree instead: that would grade work the task
            // never did.
            if !wt.worktree.is_dir() || wt.main_workdir.as_os_str().is_empty() {
                let _ = writeln!(
                    err,
                    "ai-eval: AI_WORKTREE={} is not a directory, or AI_MAIN_WORKDIR is unset",
                    wt.worktree.display()
                );
                return Evaluation::silent(EvalCode::NothingToGrade);
            }
            // The copy lives in its own temporary file, dropped on every
            // return below, so no cleanup can ever reach the task file.
            let copy = match rewritten_copy(ctx, args.task_file, wt, err) {
                Ok(c) => c,
                Err(done) => return done,
            };
            let mut text = Vec::new();
            if let Err(e) = copy.as_file().read_to_end(&mut text) {
                let _ = writeln!(err, "ai-eval: {}: {e}", copy.path().display());
                return Evaluation::silent(EvalCode::Fail);
            }
            text
        }
        None => match std::fs::read(args.task_file) {
            Ok(t) => t,
            Err(e) => {
                // bash: both greps fail on an unreadable file, so nothing
                // is graded (exit 2).
                let _ = writeln!(err, "ai-eval: {}: {e}", args.task_file.display());
                return Evaluation::silent(EvalCode::NothingToGrade);
            }
        },
    };

    let cfg = &ctx.cfg;
    let env = tests_cmd::TestEnv {
        timeout_sec: cfg.test_timeout_sec(),
        timeout_min: cfg.test_timeout_min_raw(),
        ai_runner: args.ai_runner,
        env: args.env,
        // `( cd "$WORKTREE" && … )`.
        cwd: worktree.map(|w| w.worktree.as_path()),
        checkpoint: args.checkpoint,
    };
    let tests = match tests_cmd::run_tests(&task, &env, err) {
        Ok(t) => t,
        Err(done) => return done,
    };

    // No acceptance criteria: tests alone can carry a PASS.
    if !tests_cmd::has_line_prefix(&task, b"## Acceptance Criteria") {
        return Evaluation::silent(match tests {
            Tests::Passed => EvalCode::Pass,
            Tests::NoneRan => EvalCode::NothingToGrade,
        });
    }
    grade(ctx, args, worktree, &task, err)
}

/// `EVAL_TASK_TMP`: the task file with every reference to the main working
/// directory (and to `## Container Path`) rewritten to the worktree, in a
/// temporary file, read from the start. The rewrite's own stderr is
/// discarded (`2>/dev/null`). Every failure here stops bash's `set -e`:
/// exit 1, nothing emitted.
fn rewritten_copy(
    ctx: &Ctx,
    task_file: &Path,
    wt: &WorktreeInputs,
    err: &mut dyn Write,
) -> Result<tempfile::NamedTempFile, Evaluation> {
    let fail = || Evaluation::silent(EvalCode::Fail);
    let mut copy = tempfile::NamedTempFile::new().map_err(|e| {
        let _ = writeln!(err, "ai-eval: mktemp: {e}");
        fail()
    })?;
    // `< "$TASK_FILE"`: a failed redirect.
    let original = std::fs::read(task_file).map_err(|e| {
        let _ = writeln!(err, "ai-eval: {}: {e}", task_file.display());
        fail()
    })?;
    let text = rewrite_workdir_paths(
        &original,
        &wt.main_workdir,
        &wt.worktree,
        &wt.container_path,
        &ctx.home,
        &mut std::io::sink(),
    );
    let written = copy
        .write_all(&text)
        .and_then(|()| copy.as_file_mut().seek(SeekFrom::Start(0)));
    if let Err(e) = written {
        let _ = writeln!(err, "ai-eval: {}: {e}", copy.path().display());
        return Err(fail());
    }
    Ok(copy)
}

/// The grader call's environment: `ai-eval`'s own, so the exported
/// variables plus `AI_RUNNER` when the caller set it.
fn grader_env(args: &EvalArgs) -> Vec<(String, String)> {
    let mut env = args.env.to_vec();
    if let Some(r) = args.ai_runner {
        env.push(("AI_RUNNER".to_owned(), r.to_owned()));
    }
    env
}

/// `${v:-}` tests: an empty value is unset.
fn set(v: Option<&str>) -> Option<&str> {
    v.filter(|v| !v.is_empty())
}

const INCONCLUSIVE: &str = "## Evaluation Inconclusive\n\nThe evaluator produced no usable verdict (authentication failure or empty response). No retry burned.";
const INCONCLUSIVE_LIMIT: &str = "## Evaluation Inconclusive\n\nThe evaluator produced no usable verdict (usage limit or empty response). No retry burned.";

/// The grader call and verdict (bash l.296–447).
fn grade(
    ctx: &Ctx,
    args: &EvalArgs,
    worktree: Option<&WorktreeInputs>,
    task: &[u8],
    err: &mut dyn Write,
) -> Evaluation {
    let cfg = &ctx.cfg;
    // --runner → AI_RUNNER → eval_runner → default_runner.
    let runner = set(args.runner_flag)
        .or(set(args.ai_runner))
        .map(str::to_owned)
        .or_else(|| cfg.eval_runner())
        .or_else(|| cfg.default_runner());
    let Some(runner) = runner else {
        let _ = writeln!(
            err,
            "ai-eval: no runner (pass --runner, set AI_RUNNER, or set eval_runner / default_runner in config)"
        );
        return Evaluation::silent(EvalCode::Inconclusive);
    };
    // A runner that cannot be loaded is a configuration fault: 3, never 1.
    // The executor's providers directory (`$HOME` is `Ctx::home`).
    let provider = match load_provider(
        &runner,
        Some(&crate::picker::providers_dir(ctx)),
        cfg,
        ctx.cli_path.as_deref(),
    ) {
        Ok(p) => p,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            return Evaluation::silent(EvalCode::Inconclusive);
        }
    };

    // --model → eval_model → the task's ## Model → default_model, aliased.
    let raw_model = set(args.model_flag)
        .map(str::to_owned)
        .or_else(|| cfg.eval_model())
        .or_else(|| Some(model_from_task_file(args.task_file)).filter(|m| !m.is_empty()))
        .or_else(|| cfg.default_model())
        .unwrap_or_default();
    let model = provider.model_alias(&raw_model);

    let instructions = project_instructions(
        &ctx.tree,
        &project_from_task_file(args.task_file),
        &ctx.home,
        err,
    );
    let result = match std::fs::read(args.result_file) {
        Ok(r) => r,
        Err(e) => {
            // bash: `cat` fails inside the prompt block and `set -e` exits 1.
            let _ = writeln!(err, "cat: {}: {e}", args.result_file.display());
            return Evaluation::silent(EvalCode::Fail);
        }
    };
    let prompt = prompt::build(task, &instructions, worktree, &result);

    let (Ok(json), Ok(errf)) = (
        tempfile::NamedTempFile::new(),
        tempfile::NamedTempFile::new(),
    ) else {
        // bash: `mktemp` fails and `set -e` exits 1.
        let _ = writeln!(err, "ai-eval: mktemp failed");
        return Evaluation::silent(EvalCode::Fail);
    };
    let req = RunRequest {
        prompt,
        model,
        // `"$WORKTREE"`: empty, so none, for a shared task.
        workdir: worktree.map(|w| w.worktree.clone()),
        timeout: Duration::from_secs(cfg.eval_timeout_sec()),
        json_out: json.path().to_path_buf(),
        err_out: errf.path().to_path_buf(),
        env: grader_env(args),
    };
    let ran = provider.run(&req);
    (args.checkpoint)();
    let status = ran.unwrap_or_else(|e| {
        let _ = writeln!(err, "ai-eval: ai_run: {e}");
        127
    });
    let text = provider.json_text(json.path());

    // Inconclusive is checked before anything is emitted, and never leaves a
    // verdict line behind. A usage limit is checked after auth: auth wins.
    let auth = provider.is_auth_failure(json.path()) || provider.is_auth_failure(errf.path());
    let limit = if auth {
        None
    } else {
        call_limit(
            provider.as_ref(),
            status,
            json.path(),
            errf.path(),
            (args.now)(),
            args.local_time,
        )
    };
    if auth || limit.is_some() || text.is_empty() {
        let head = if limit.is_some() {
            INCONCLUSIVE_LIMIT
        } else {
            INCONCLUSIVE
        };
        let mut report = head.to_owned();
        if !text.is_empty() {
            // `printf '%s\n' "$EVAL_TEXT" | grep -v '^VERDICT:'`, inside `$(...)`.
            let kept: String = lines(&text)
                .filter(|l| !l.starts_with("VERDICT:"))
                .map(|l| format!("{l}\n"))
                .collect();
            report.push_str("\n\nPartial evaluator output:\n```\n");
            report.push_str(kept.trim_end_matches('\n'));
            report.push_str("\n```");
        }
        report.push('\n');
        return Evaluation {
            code: EvalCode::Inconclusive,
            report: Some(report),
            limit,
        };
    }

    let code = if status != 0 {
        EvalCode::Fail
    } else if lines(&text).any(|l| l == "VERDICT: PASS") {
        EvalCode::Pass
    } else if lines(&text).any(|l| l == "VERDICT: UNSATISFIABLE")
        && lines(&text).any(|l| l.starts_with("## Unsatisfiable Criteria"))
    {
        // The auditable section is required in code: without it, FAIL.
        EvalCode::Unsatisfiable
    } else {
        EvalCode::Fail
    };
    Evaluation {
        code,
        report: Some(format!("{text}\n")),
        limit: None,
    }
}

/// The lines grep sees in `printf '%s\n' "$text"`: split on `\n` only, so a
/// `\r` stays part of its line (and `VERDICT: PASS\r` is not a match).
fn lines(text: &str) -> std::str::Split<'_, char> {
    text.split('\n')
}
