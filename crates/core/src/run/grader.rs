//! Who grades a finished run: [`InProcess`] is `ai-eval` in this process;
//! the `ai` binary can swap in the external `ai-eval` executable.

use crate::ctx::Ctx;
use crate::eval::{EvalArgs, Evaluation, evaluate};
use std::io::Write;

/// Grades a task's result file. Everything bash's `ai-eval` prints to
/// stderr goes to `err`.
pub trait Grader {
    fn grade(&self, ctx: &Ctx, args: &EvalArgs, err: &mut dyn Write) -> Evaluation;
}

/// [`evaluate`], unchanged.
pub struct InProcess;

impl Grader for InProcess {
    fn grade(&self, ctx: &Ctx, args: &EvalArgs, err: &mut dyn Write) -> Evaluation {
        evaluate(ctx, args, err)
    }
}
