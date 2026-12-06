//! The tail of a run: the evaluation and what each verdict does to the task
//! (`ai-task` l.990–1271). An isolated task is graded in its worktree;
//! landing its work comes later.

use super::{Deferral, Review, Run, RunOutcome, Step, abort, abort_io, io_text, temp_file, touch};
use crate::eval::{EvalArgs, EvalCode, WorktreeInputs, evaluate};
use crate::prompt::strategy_prompt;
use crate::providers::RunRequest;
use crate::suggest::generate;
use crate::taskedit::set_awaiting_eval;
use crate::taskfile::{retries_text_from_task, set_retries};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

impl Run<'_> {
    /// Grades the report and files the task. `project` is the task's raw
    /// `## Project`; `model` is the executor's (the strategy pass and the
    /// suggester run there); `agent_status` is the work call's exit status,
    /// 0 on a grade-only resume. The suggester prints to `out`.
    pub(super) fn grade(
        &self,
        project: &str,
        model: &str,
        agent_status: i32,
        grade_only: bool,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Step<RunOutcome> {
        // `${eval_runner:-$RUNNER}`: the grader, which the executor is
        // passed to as `AI_RUNNER`.
        let eval_runner = self
            .ctx
            .cfg
            .eval_runner()
            .unwrap_or_else(|| self.runner.clone());
        // `EVAL_COOLDOWN_FILE=$(cooldown_path …)` fails on a blank name.
        let Some(eval_cooldown) = self.ctx.tree.cooldown_path(&eval_runner) else {
            return Err(abort(
                err,
                format!("cooldown_path: empty runner name '{eval_runner}'"),
            ));
        };
        let graded_by = (eval_runner != self.runner).then_some(eval_runner.as_str());

        // bash's `export` reaches ai-eval, its test commands and its
        // grader call.
        let env = self.env();
        // `AI_WORKTREE` and friends, exported before the grade-only check,
        // so a resumed grading reads the worktree too.
        let worktree = self.iso.as_ref().map(|i| WorktreeInputs {
            worktree: i.worktree.clone(),
            main_workdir: i.main_workdir.clone(),
            container_path: i.container_path.clone(),
        });
        let ev = evaluate(
            self.ctx,
            &EvalArgs {
                task_file: self.task_file,
                result_file: &self.result_file,
                runner_flag: Some(&eval_runner),
                ai_runner: Some(&self.runner),
                model_flag: None,
                worktree: worktree.as_ref(),
                env: &env,
            },
            err,
        );
        // `cat "$EVAL_OUTPUT"`: an output file ai-eval never wrote is empty.
        let report = ev.report.unwrap_or_default();
        let g = Graded {
            graded_by,
            report: &report,
        };

        // bash's order: 3, 4, 5, 2 → 0, 1, then PASS.
        match ev.code {
            EvalCode::Inconclusive => self.grader_auth(&g, &eval_runner, &eval_cooldown, err),
            EvalCode::TestTimeout => self.test_timeout(&g, err),
            EvalCode::Unsatisfiable => self.unsatisfiable(&g, err),
            EvalCode::Fail => self.failed(&g, model, err),
            EvalCode::NothingToGrade | EvalCode::Pass => {
                self.passed(&g, project, model, agent_status, grade_only, out, err)
            }
        }
    }

    /// Exit 3: the grader's marker, and the task stamped so the next claim
    /// grades this report instead of running the task again.
    fn grader_auth(
        &self,
        g: &Graded,
        eval_runner: &str,
        cooldown: &Path,
        err: &mut dyn Write,
    ) -> Step<RunOutcome> {
        self.log_graded(
            &format!("DEFERRED (evaluator auth failure on '{eval_runner}' — not counted as retry)"),
            g.graded_by,
            Some(&self.result_file),
            err,
        )?;
        touch(cooldown).map_err(|e| abort_io(err, cooldown, &e))?;
        let base = self
            .result_file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match set_awaiting_eval(self.task_file, &base) {
            Ok(true) => {}
            Ok(false) => {
                return Err(abort(
                    err,
                    format!("set_awaiting_eval: no report name in '{base}'"),
                ));
            }
            Err(e) => return Err(abort_io(err, self.task_file, &e)),
        }
        self.requeue(err)?;
        self.deps.notifier.critical(
            &format!("ai-task [{eval_runner}]: Evaluator Auth Failure"),
            &format!(
                "{} ran fine but could not be graded (auth on '{eval_runner}'). Work kept; grading deferred.",
                self.task_name
            ),
        );
        Ok(RunOutcome::Deferred(Deferral::GraderAuth))
    }

    /// Exit 4: the report keeps the partial test output; requeued as is.
    fn test_timeout(&self, g: &Graded, err: &mut dyn Write) -> Step<RunOutcome> {
        self.append_report("## Evaluator (inconclusive)", g.report, err)?;
        self.log_graded(
            "DEFERRED (test command timed out — not counted as retry)",
            g.graded_by,
            Some(&self.result_file),
            err,
        )?;
        self.requeue(err)?;
        self.deps.notifier.normal(
            &format!("ai-task [{}]: Eval Timed Out", self.runner),
            &format!(
                "{} verification timed out — requeued, no retry burned.",
                self.task_name
            ),
        );
        Ok(RunOutcome::Deferred(Deferral::TestTimeout))
    }

    /// Exit 5: the task file is wrong; `## Retries` is neither read nor
    /// written.
    fn unsatisfiable(&self, g: &Graded, err: &mut dyn Write) -> Step<RunOutcome> {
        self.append_report(
            "## Evaluator (unsatisfiable acceptance criteria)",
            g.report,
            err,
        )?;
        self.log_graded(
            "NEEDS REVIEW (unsatisfiable acceptance criteria — no retry burned)",
            g.graded_by,
            Some(&self.result_file),
            err,
        )?;
        self.to_review(err)?;
        self.deps.notifier.critical(
            &format!("ai-task [{}]: Unsatisfiable Criteria", self.runner),
            &format!(
                "{} cannot pass as written. The TASK FILE needs fixing, not the code — see ## Unsatisfiable Criteria in the report. Moved to review/, no retry burned.",
                self.task_name
            ),
        );
        self.launch_proposal();
        Ok(RunOutcome::NeedsReview(Review::Unsatisfiable))
    }

    /// Exit 1: a retry burned and the task requeued with the feedback, or
    /// `review/` once the retries are spent.
    fn failed(&self, g: &Graded, model: &str, err: &mut dyn Write) -> Step<RunOutcome> {
        let content = std::fs::read(self.task_file)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .map_err(|e| abort_io(err, self.task_file, &e))?;
        // `RETRIES=${RETRIES:-0}`.
        let retries = retries_text_from_task(&content).unwrap_or("0");
        let max = self.ctx.cfg.max_retries();

        // `[ "$RETRIES" -lt "$MAX_RETRIES" ]` compares in decimal; a count
        // `[` cannot read is an error, which `if` takes as false.
        let below = retries.parse::<i64>().is_ok_and(|r| r < i64::from(max));
        if !below {
            return self.retries_spent(g, max, err);
        }

        // `$((RETRIES + 1))`: a leading zero is octal there.
        let Some(current) = shell_int(retries) else {
            return Err(abort(
                err,
                format!("{retries}: value too great for base (error token is \"{retries}\")"),
            ));
        };
        let new = u32::try_from(current + 1).unwrap_or(u32::MAX);

        let mut feedback = format!("\n## Evaluator Feedback (Attempt {new})\n\n").into_bytes();
        feedback.extend_from_slice(g.report.as_bytes());
        feedback.push(b'\n');
        self.append(self.task_file, &feedback, err)?;
        set_retries(self.task_file, new).map_err(|e| abort_io(err, self.task_file, &e))?;

        // From the second failure: ask the executor for another approach.
        if new >= 2 {
            let text = self.strategy(model, new, err)?;
            if !text.is_empty() {
                self.append(self.task_file, format!("\n{text}\n").as_bytes(), err)?;
            }
        }

        self.log_graded(
            &format!("requeued (retry {new}/{max})"),
            g.graded_by,
            Some(&self.result_file),
            err,
        )?;
        self.requeue(err)?;
        self.deps.notifier.normal(
            &format!("ai-task [{}]: Task Requeued", self.runner),
            &format!(
                "{} failed evaluation (retry {new}/{max}). Requeued.",
                self.task_name
            ),
        );
        Ok(RunOutcome::Requeued { retry: new })
    }

    fn retries_spent(&self, g: &Graded, max: u32, err: &mut dyn Write) -> Step<RunOutcome> {
        self.append_report("## Evaluator Feedback (Final Attempt)", g.report, err)?;
        self.log_graded(
            &format!("NEEDS REVIEW (failed after {max} retries)"),
            g.graded_by,
            Some(&self.result_file),
            err,
        )?;
        self.to_review(err)?;
        self.deps.notifier.critical(
            &format!("ai-task [{}]: Needs Review", self.runner),
            &format!("{} failed evaluation after {max} retries.", self.task_name),
        );
        self.launch_proposal();
        Ok(RunOutcome::NeedsReview(Review::RetriesSpent))
    }

    /// The strategy pass, under `set +e`: on the executor's provider and
    /// model, no working directory, the task timeout. Its response text,
    /// trailing newlines stripped; empty when the call produced none.
    fn strategy(&self, model: &str, attempt: u32, err: &mut dyn Write) -> Step<String> {
        let json = temp_file(err)?;
        let errf = temp_file(err)?;
        let req = RunRequest {
            prompt: strategy_prompt(self.task_file, attempt),
            model: model.to_owned(),
            workdir: None,
            timeout: Duration::from_secs(self.ctx.cfg.task_timeout_min().saturating_mul(60)),
            json_out: json.path().to_path_buf(),
            err_out: errf.path().to_path_buf(),
            env: self.env(),
        };
        if let Err(e) = self.provider.run(&req) {
            let _ = writeln!(err, "ai-task: {}: {}", self.provider.name(), io_text(&e));
        }
        Ok(self.provider.json_text(json.path()))
    }

    /// PASS (and nothing to grade): logged, follow-ups suggested, then
    /// archived next to its report under the report's timestamp.
    #[allow(clippy::too_many_arguments)]
    fn passed(
        &self,
        g: &Graded,
        project: &str,
        model: &str,
        agent_status: i32,
        grade_only: bool,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Step<RunOutcome> {
        let status = if grade_only {
            "completed (graded on a later pass; execution not repeated)".to_owned()
        } else if agent_status == 0 {
            "completed".to_owned()
        } else {
            format!("completed with agent exit {agent_status} (eval PASS)")
        };
        self.log_graded(&status, g.graded_by, Some(&self.result_file), err)?;

        // Before the archive: the suggester reads the task where it is.
        // `generate_suggestions || true`: it cannot change the outcome.
        let suggestions = generate(
            self.ctx,
            self.provider.as_ref(),
            self.task_file,
            &self.result_file,
            project,
            &self.task_name,
            model,
            &self.env(),
            out,
        );

        let dest = self
            .ctx
            .tree
            .done()
            .join(format!("{}_{}.task.md", self.timestamp, self.task_name));
        self.move_task(&dest, err)?;
        let mut msg = format!("{} completed successfully.", self.task_name);
        if suggestions > 0 {
            msg.push_str(&format!(
                " {suggestions} follow-up suggestion(s) in suggestions/."
            ));
        }
        self.deps
            .notifier
            .normal(&format!("ai-task [{}]: Task Done", self.runner), &msg);
        Ok(RunOutcome::Completed {
            grade_only,
            agent_status,
        })
    }

    /// `{ printf "\n---\n\n<heading>\n\n"; cat "$EVAL_OUTPUT"; } >> "$RESULT_FILE"`.
    fn append_report(&self, heading: &str, report: &str, err: &mut dyn Write) -> Step<()> {
        let mut block = format!("\n---\n\n{heading}\n\n").into_bytes();
        block.extend_from_slice(report.as_bytes());
        self.append(&self.result_file, &block, err)
    }

    /// `mv "$TASK_FILE" "$REVIEW_DIR/<task>.md"`.
    fn to_review(&self, err: &mut dyn Write) -> Step<()> {
        let dest = self
            .ctx
            .tree
            .review()
            .join(format!("{}.md", self.task_name));
        self.move_task(&dest, err)
    }

    /// `mv "$TASK_FILE" dest`; a failure stops the run.
    fn move_task(&self, dest: &Path, err: &mut dyn Write) -> Step<()> {
        super::mv(self.task_file, dest).map_err(|e| {
            abort(
                err,
                format!(
                    "mv: cannot move '{}' to '{}': {}",
                    self.task_file.display(),
                    dest.display(),
                    io_text(&e)
                ),
            )
        })
    }

    /// `launch_proposal`: only when `review_proposals` is on.
    fn launch_proposal(&self) {
        if self.ctx.cfg.review_proposals() {
            self.deps.proposals.launch(&self.task_name);
        }
    }
}

/// What every verdict's log entry and report append share.
struct Graded<'a> {
    /// The grader, when it is not the executor.
    graded_by: Option<&'a str>,
    /// The `ai-eval` report, as bash's `cat` prints it.
    report: &'a str,
}

/// A digit string as bash arithmetic reads it: a leading `0` makes it
/// octal. `None` when it is not a valid number there (`08`).
fn shell_int(s: &str) -> Option<i64> {
    match s.strip_prefix('0') {
        Some(rest) if !rest.is_empty() => i64::from_str_radix(rest, 8).ok(),
        _ => s.parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::shell_int;

    #[test]
    fn shell_int_reads_a_leading_zero_as_octal() {
        assert_eq!(shell_int("0"), Some(0));
        assert_eq!(shell_int("7"), Some(7));
        assert_eq!(shell_int("10"), Some(10));
        assert_eq!(shell_int("010"), Some(8));
        assert_eq!(shell_int("007"), Some(7));
        assert_eq!(shell_int("00"), Some(0));
        assert_eq!(shell_int("08"), None);
        assert_eq!(shell_int("019"), None);
    }
}
