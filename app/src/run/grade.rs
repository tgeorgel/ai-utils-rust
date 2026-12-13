//! Grading by the `ai-eval` executable, as bash's `ai-task` does (U2).

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use ai_core::ctx::Ctx;
use ai_core::eval::{EvalArgs, EvalCode, Evaluation};
use ai_core::run::grader::Grader;

use crate::legacy::is_executable;

/// bash l.1006–1024: `AI_RUNNER=<ai_runner> <bin> --runner <runner_flag>
/// <task> <result> <output>`, the report read back from `<output>`. The
/// grader inherits this process's stdout and stderr, as bash's does: its
/// stderr reaches the run's, which is where `err` writes in production.
/// A usage limit is not read: through the executable it is a plain exit 3.
/// No `--model` is passed: bash's run never gives `ai-eval` one, and
/// neither does `core`'s (`model_flag` is always `None` there).
pub struct ExecGrader {
    /// [`crate::legacy::LegacyEnv::eval_bin`].
    pub bin: PathBuf,
    /// Where the report's temporary file goes:
    /// [`crate::legacy::LegacyEnv::tmp_dir`].
    pub tmp_dir: PathBuf,
}

impl Grader for ExecGrader {
    fn grade(&self, _ctx: &Ctx, args: &EvalArgs, err: &mut dyn Write) -> Evaluation {
        if !is_executable(&self.bin) {
            // No evaluator installed: nothing to grade, the run stands.
            let mut line = b"_No evaluator available (".to_vec();
            line.extend_from_slice(self.bin.as_os_str().as_bytes());
            line.extend_from_slice(b"); result not graded._\n");
            if let Err(e) = append(args.result_file, &line) {
                let _ = writeln!(err, "ai-task: {}: {e}", args.result_file.display());
            }
            return evaluation(EvalCode::NothingToGrade, None);
        }
        // `EVAL_OUTPUT=$(mktemp)`. Bash's `set -e` would end the run here;
        // a grader cannot, so the grading is deferred instead (exit 3).
        let output = match tempfile::NamedTempFile::new_in(&self.tmp_dir) {
            Ok(f) => f,
            Err(e) => {
                let _ = writeln!(err, "ai-task: mktemp: {e}");
                return evaluation(EvalCode::Inconclusive, None);
            }
        };

        let mut command = Command::new(&self.bin);
        match args.ai_runner {
            Some(r) => command.env("AI_RUNNER", r),
            None => command.env_remove("AI_RUNNER"),
        };
        if let Some(r) = args.runner_flag {
            command.arg("--runner").arg(r);
        }
        command
            .arg(args.task_file)
            .arg(args.result_file)
            .arg(output.path())
            .envs(args.env.iter().map(|(k, v)| (k, v)));
        if let Some(w) = args.worktree {
            command
                .env("AI_WORKTREE", &w.worktree)
                .env("AI_MAIN_WORKDIR", &w.main_workdir)
                .env("AI_CONTAINER_PATH", &w.container_path);
        }

        let ran = command.status();
        (args.checkpoint)();
        let status = match ran {
            // Killed by a signal: bash's `$?` is 128 + n.
            Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
            // bash's own statuses for a command it cannot run.
            Err(e) => {
                let _ = writeln!(err, "ai-task: {}: {e}", self.bin.display());
                if e.kind() == io::ErrorKind::NotFound {
                    127
                } else {
                    126
                }
            }
        };
        // `cat "$EVAL_OUTPUT"`.
        let report = fs::read(output.path())
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned());
        evaluation(EvalCode::from_status(status), report)
    }
}

fn evaluation(code: EvalCode, report: Option<String>) -> Evaluation {
    Evaluation {
        code,
        report,
        limit: None,
    }
}

/// `>> "$file"`.
fn append(path: &Path, bytes: &[u8]) -> io::Result<()> {
    File::options()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(bytes)
}
