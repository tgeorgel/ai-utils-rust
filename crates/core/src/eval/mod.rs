//! `ai-eval`: grade a finished task against its `## Test Command` and
//! `## Acceptance Criteria`.
//!
//! Flag parsing belongs to the command-line shim; [`evaluate`] takes the
//! parsed arguments, and the environment inputs bash reads (`AI_RUNNER`, the
//! worktree triple) as arguments. The report is returned, not written: the
//! caller puts it where bash's `emit` would (OUTPUT_FILE, else stdout).

mod tests_cmd;

use crate::ctx::Ctx;
use std::io::Write;
use std::path::{Path, PathBuf};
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
    let timeout_min = cfg
        .get("test_timeout_min")
        .filter(|v| !v.is_empty())
        .unwrap_or("20");
    let env = tests_cmd::TestEnv {
        timeout_sec: cfg.test_timeout_sec(),
        timeout_min,
        ai_runner: args.ai_runner,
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
    grade(ctx, args, err)
}

/// The grader call and verdict (bash l.296 on).
fn grade(_ctx: &Ctx, _args: &EvalArgs, err: &mut dyn Write) -> Evaluation {
    let _ = writeln!(err, "ai-eval: grading is not ported yet");
    Evaluation::silent(EvalCode::Inconclusive)
}
