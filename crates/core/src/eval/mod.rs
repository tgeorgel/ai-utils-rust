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
use crate::providers::{RunRequest, load_provider};
use crate::taskfile::{model_from_task_file, project_from_task_file};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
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
#[derive(Debug, Clone, Copy)]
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluation {
    pub code: EvalCode,
    /// Exactly what bash's `emit` writes (`printf '%s\n'`), final newline
    /// included; `None` when bash emits nothing.
    pub report: Option<String>,
}

impl Evaluation {
    fn silent(code: EvalCode) -> Evaluation {
        Evaluation { code, report: None }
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
    if let Some(wt) = args.worktree.filter(|w| !w.worktree.as_os_str().is_empty()) {
        if !wt.worktree.is_dir() || wt.main_workdir.as_os_str().is_empty() {
            let _ = writeln!(
                err,
                "ai-eval: AI_WORKTREE={} is not a directory, or AI_MAIN_WORKDIR is unset",
                wt.worktree.display()
            );
        } else {
            // `rewrite_workdir_paths` and the worktree working directory
            // arrive with worktree isolation.
            let _ = writeln!(
                err,
                "ai-eval: worktree grading is not ported yet (phase 1b-3)"
            );
        }
        return Evaluation::silent(EvalCode::NothingToGrade);
    }

    let task = match std::fs::read(args.task_file) {
        Ok(t) => t,
        Err(e) => {
            // bash: both greps fail on an unreadable file, so nothing is
            // graded (exit 2).
            let _ = writeln!(err, "ai-eval: {}: {e}", args.task_file.display());
            return Evaluation::silent(EvalCode::NothingToGrade);
        }
    };

    let cfg = &ctx.cfg;
    let env = tests_cmd::TestEnv {
        timeout_sec: cfg.test_timeout_sec(),
        timeout_min: cfg.test_timeout_min_raw(),
        ai_runner: args.ai_runner,
        env: args.env,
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
    grade(ctx, args, &task, err)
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

/// The grader call and verdict (bash l.296–447).
fn grade(ctx: &Ctx, args: &EvalArgs, task: &[u8], err: &mut dyn Write) -> Evaluation {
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
    let provider = match load_provider(&runner, Some(&crate::picker::providers_dir(ctx)), cfg) {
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
    let prompt = prompt::build(task, &instructions, &result);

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
        workdir: None,
        timeout: Duration::from_secs(cfg.eval_timeout_sec()),
        json_out: json.path().to_path_buf(),
        err_out: errf.path().to_path_buf(),
        env: grader_env(args),
    };
    let status = provider.run(&req).unwrap_or_else(|e| {
        let _ = writeln!(err, "ai-eval: ai_run: {e}");
        127
    });
    let text = provider.json_text(json.path());

    // Inconclusive is checked before anything is emitted, and never leaves a
    // verdict line behind.
    if provider.is_auth_failure(json.path())
        || provider.is_auth_failure(errf.path())
        || text.is_empty()
    {
        let mut report = INCONCLUSIVE.to_owned();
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
    }
}

/// The lines grep sees in `printf '%s\n' "$text"`: split on `\n` only, so a
/// `\r` stays part of its line (and `VERDICT: PASS\r` is not a match).
fn lines(text: &str) -> std::str::Split<'_, char> {
    text.split('\n')
}
