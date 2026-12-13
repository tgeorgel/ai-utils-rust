//! The tail of a run: the evaluation and what each verdict does to the task
//! (`ai-task` l.990–1271). An isolated task is graded in its worktree, and
//! a PASS lands its work on its branch (l.1197–1250).

use super::{
    Deferral, Isolated, Review, Run, RunOutcome, Step, abort, abort_io, abort_status, io_text,
    temp_file,
};
use crate::eval::{EvalArgs, EvalCode, WorktreeInputs};
use crate::prompt::strategy_prompt;
use crate::providers::RunRequest;
use crate::providers::limit::{UsageLimit, effective_reset};
use crate::suggest::generate;
use crate::taskedit::set_awaiting_eval;
use crate::taskfile::{retries_text_from_task, section_file, set_retries};
use crate::worktree::{
    active_task_keys, commit_message_from_report, prefix_lines, worktree_commit, worktree_remove,
};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime};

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
        let ev = self.deps.grader.grade(
            self.ctx,
            &EvalArgs {
                task_file: self.task_file,
                result_file: &self.result_file,
                runner_flag: Some(&eval_runner),
                ai_runner: Some(&self.runner),
                model_flag: None,
                worktree: worktree.as_ref(),
                env: &env,
                now: &SystemTime::now,
                local_time: self.deps.local_time,
                checkpoint: self.deps.checkpoint,
            },
            err,
        );
        (self.deps.checkpoint)();
        // `cat "$EVAL_OUTPUT"`: an output file ai-eval never wrote is empty.
        let report = ev.report.unwrap_or_default();
        // After the grader's call: the clock its limit pauses from.
        let now = SystemTime::now();
        let g = Graded {
            graded_by,
            report: &report,
        };

        // bash's order: 3, 4, 5, 2 → 0, 1, then PASS.
        match ev.code {
            EvalCode::Inconclusive => match ev.limit {
                Some(l) => self.grader_limit(&g, &eval_runner, &eval_cooldown, (&l, now), err),
                None => self.grader_auth(&g, &eval_runner, &eval_cooldown, err),
            },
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
        self.pause(cooldown, None, err)?;
        self.await_grading(err)?;
        self.deps.notifier.critical(
            &format!("ai-task [{eval_runner}]: Evaluator Auth Failure"),
            &format!(
                "{} ran fine but could not be graded (auth on '{eval_runner}'). Work kept; grading deferred.",
                self.task_name
            ),
        );
        Ok(RunOutcome::Deferred(Deferral::GraderAuth))
    }

    /// Exit 3 on a usage limit: `grader_auth`, the grader paused until its
    /// reset instead of for the cooldown.
    fn grader_limit(
        &self,
        g: &Graded,
        eval_runner: &str,
        cooldown: &Path,
        limit: (&UsageLimit, SystemTime),
        err: &mut dyn Write,
    ) -> Step<RunOutcome> {
        let reset = effective_reset(limit.0.reset, limit.1);
        let until = self.paused_until(reset);
        self.log_graded(
            &format!("DEFERRED (evaluator usage limit on '{eval_runner}' — not counted as retry)"),
            g.graded_by,
            Some(&self.result_file),
            err,
        )?;
        self.pause(cooldown, Some(limit), err)?;
        self.await_grading(err)?;
        self.deps.notifier.critical(
            &format!("ai-task [{eval_runner}]: Evaluator Usage Limit"),
            &format!(
                "{} ran fine but could not be graded (usage limit on '{eval_runner}', paused until {until}). Work kept; grading deferred.",
                self.task_name
            ),
        );
        Ok(RunOutcome::Deferred(Deferral::GraderUsageLimit { reset }))
    }

    /// The task stamped so the next claim grades this report instead of
    /// running the task again, then requeued.
    fn await_grading(&self, err: &mut dyn Write) -> Step<()> {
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
        self.requeue(err)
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
        let ran = self.provider.run(&req);
        (self.deps.checkpoint)();
        if let Err(e) = ran {
            let _ = writeln!(err, "ai-task: {}: {}", self.provider.name(), io_text(&e));
        }
        let text = self.provider.json_text(json.path());
        (self.deps.checkpoint)();
        Ok(text)
    }

    /// PASS (and nothing to grade): an isolated task's work landed, then
    /// logged, follow-ups suggested, and archived next to its report under
    /// the report's timestamp.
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
        let note = match &self.iso {
            Some(iso) => Some(self.land(iso, err)?),
            None => None,
        };
        let status = if grade_only {
            "completed (graded on a later pass; execution not repeated)".to_owned()
        } else if agent_status == 0 {
            "completed".to_owned()
        } else {
            format!("completed with agent exit {agent_status} (eval PASS)")
        };
        let e = super::log::entry(
            (self.deps.now)(),
            &self.task_name,
            &self.runner,
            g.graded_by,
            note.as_deref(),
            &status,
            Some(&self.result_file),
        );
        self.append(&self.ctx.tree.done_log(), e.as_bytes(), err)?;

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
            self.deps.checkpoint,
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

    /// Lands a passed isolated task (l.1197–1250): its work committed on
    /// its branch, hooks not bypassed, then its worktree removed unless
    /// another task of the brief is still in flight. Returns bash's
    /// `WORKTREE_NOTE`, already appended to the result file as
    /// `\n**Branch:** <note>\n`. A commit a hook refuses keeps the PASS:
    /// the worktree is left as it is and a critical notification says
    /// where. The teardown's and git's complaints go to `err`, each line
    /// prefixed `ai-task: `.
    fn land(&self, iso: &Isolated, err: &mut dyn Write) -> Step<String> {
        let env = iso.env();
        // `commit_message_from_report "$RESULT_FILE" > "$COMMIT_MSG"`: gawk
        // skips a directory with a warning, and cannot open anything else
        // it cannot read, which stops bash there.
        let msg_file = temp_file(err)?;
        let report = if self.result_file.is_dir() {
            let _ = writeln!(
                err,
                "awk: warning: command line argument `{}' is a directory: skipped",
                self.result_file.display()
            );
            Vec::new()
        } else {
            std::fs::read(&self.result_file).map_err(|e| {
                abort_status(
                    err,
                    format!(
                        "awk: fatal: cannot open file `{}' for reading: {}",
                        self.result_file.display(),
                        io_text(&e)
                    ),
                    2,
                )
            })?
        };
        let mut msg = commit_message_from_report(&report);
        if msg.is_empty() {
            msg = format!("ai-task: {}\n", self.task_name).into_bytes();
        }
        msg.extend_from_slice(format!("\nAI-Task: {}\n", self.task_name).as_bytes());
        std::fs::write(msg_file.path(), &msg).map_err(|e| abort_io(err, msg_file.path(), &e))?;

        let committed = worktree_commit(&iso.worktree, msg_file.path(), &env);
        (self.deps.checkpoint)();
        let note = if committed {
            // `WT_HEAD=$(git -C "$WORKTREE" rev-parse --short HEAD)`: a
            // plain assignment, so its failure stops bash; git's stderr
            // reaches the run's.
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&iso.worktree)
                .args(["rev-parse", "--short", "HEAD"])
                .envs(env.iter().map(|(k, v)| (k, v)))
                .stdin(std::process::Stdio::null())
                .output();
            (self.deps.checkpoint)();
            let out = out.map_err(|e| abort(err, format!("git: {}", io_text(&e))))?;
            let _ = err.write_all(&out.stderr);
            if !out.status.success() {
                // bash exits with git's status; a signal reads as 128 + n.
                let code = out.status.code().unwrap_or_else(|| {
                    use std::os::unix::process::ExitStatusExt;
                    128 + out.status.signal().unwrap_or(0)
                });
                return Err(abort_status(
                    err,
                    format!(
                        "git rev-parse --short HEAD failed in {} (exit {code})",
                        iso.worktree.display()
                    ),
                    u8::try_from(code).unwrap_or(1),
                ));
            }
            let head = String::from_utf8_lossy(&out.stdout);
            let head = head.trim_end_matches('\n');

            // A brief's worktree stays while another of its tasks is in
            // flight: the next one continues the same branch.
            let siblings = active_task_keys(&self.ctx.tree, Some(self.task_file))
                .iter()
                .filter(|k| **k == iso.key)
                .count();
            let mut rm_err = Vec::new();
            let note = if siblings > 0 {
                format!(
                    "{} at {head} (worktree kept for {siblings} more task(s) of the brief)",
                    iso.branch
                )
            } else {
                let project_file = self.ctx.tree.projects().join(format!("{}.md", iso.project));
                let teardown = section_file(&project_file, "Worktree Teardown");
                let removed = worktree_remove(
                    &iso.main_workdir,
                    &iso.key,
                    &teardown,
                    &iso.container_path,
                    &iso.project,
                    &env,
                    &mut rm_err,
                );
                (self.deps.checkpoint)();
                if removed {
                    format!("{} at {head} (worktree removed)", iso.branch)
                } else {
                    format!(
                        "{} at {head} (worktree kept: {})",
                        iso.branch,
                        iso.worktree.display()
                    )
                }
            };
            // `sed 's/^/ai-task: /' "$WT_RM_ERR" >&2`.
            let _ = err.write_all(&prefix_lines(&rm_err, b"ai-task: "));
            note
        } else {
            self.deps.notifier.critical(
                &format!("ai-task [{}]: Commit Refused", self.runner),
                &format!(
                    "{} passed, but its commit on {} was refused. The work is in {}.",
                    self.task_name,
                    iso.branch,
                    iso.worktree.display()
                ),
            );
            format!(
                "{} NOT COMMITTED (commit refused); the work is uncommitted in {}",
                iso.branch,
                iso.worktree.display()
            )
        };
        self.append(
            &self.result_file,
            format!("\n**Branch:** {note}\n").as_bytes(),
            err,
        )?;
        Ok(note)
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
            self.deps.proposals.launch(&self.task_name, &self.env());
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
