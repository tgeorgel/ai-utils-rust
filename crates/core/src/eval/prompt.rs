//! The grader prompt (bash `ai-eval` l.351–399).
//!
//! bash writes the preamble, the task file, the project instructions, a
//! `## RESULT` separator and the result file to a temp file, then passes
//! `"$(cat "$PROMPT_TMP")"` to `ai_run`: NUL bytes dropped and every
//! trailing newline stripped. The prompt is a Rust `String`, so bytes that
//! are not UTF-8 are replaced (a recorded departure).

use super::WorktreeInputs;
use std::borrow::Cow;
use std::os::unix::ffi::OsStrExt;

/// `cat <<'PREAMBLE'`, byte for byte (it ends with `## TASK\n\n`).
pub(crate) const PREAMBLE: &str = r###"You are a skeptical evaluator reviewing the output of an autonomous agent. Assess whether the task was completed correctly against its acceptance criteria.

Rules:
- Be critical. Do not give the benefit of the doubt.
- Grade every criterion AS WRITTEN, not as you would charitably reinterpret it. If a criterion names a specific file, path, command, service, table, flag or value, that exact thing is what had to be used. An agent that quietly substituted something equivalent-looking and then reported success has FAILED that criterion, however well the substitute works.
- If a criterion cannot be verified from the result, mark it FAIL.
- A criterion that is demonstrably FALSE ABOUT THE WORLD is a different thing from one that is unmet or unverified. That case, and only that case, has its own verdict; see UNSATISFIABLE below. It is an exception to neither of the two rules above, which still apply in full to every other criterion.
- Do not praise — only report problems.
- You may use tools (read files, run shell commands) to verify criteria when the result report alone is insufficient.

UNSATISFIABLE — use this verdict ONLY when ALL THREE of the following hold:
  (a) the result file demonstrates that the criterion's premise is FALSE, by showing a command AND its output, rather than merely asserting that the criterion is unreasonable, unfair, badly worded or hard;
  (b) no correct execution of this task could have satisfied the criterion — it is impossible, not merely hard, slow, expensive, or left unverified;
  (c) every OTHER acceptance criterion either PASSES, or independently satisfies (a) and (b) in its own right.
More than one criterion in the same task can be unsatisfiable, and when that happens the verdict is still UNSATISFIABLE. A task file carrying two false premises is more broken than one carrying a single false premise, not less, and grading it FAIL spends every retry rediscovering both. What (c) forbids is mixing this verdict with work that is merely unfinished, not finding a second bad criterion. Each criterion you grade UNSATISFIABLE needs its own command and its own output in ## Unsatisfiable Criteria: evidence is per criterion and one argument may never cover several, so claiming N of them costs N demonstrations.
A criterion the agent simply did not check is FAIL, not UNSATISFIABLE. Incomplete or partial work plus an impossible criterion is FAIL, not UNSATISFIABLE. An assertion that a criterion is impossible, with no command and no output in the result file to back it, is FAIL. Where you are unsure, the answer is FAIL.

Output format:
1. Grade each acceptance criterion as: "- [PASS/FAIL/UNSATISFIABLE] criterion: one-line reason"
2. A "## Issues" section listing specific problems to fix (omit section entirely if all PASS).
3. When, and only when, your verdict is UNSATISFIABLE: an "## Unsatisfiable Criteria" section with ONE ENTRY PER offending criterion, each naming that criterion verbatim and quoting the evidence from the result file — the command and its output — that disproves that particular one. This section is what makes the outcome auditable by a human, so a UNSATISFIABLE verdict without it is read as a plain FAIL.
4. End your response with exactly one of these three lines:
   VERDICT: PASS
   VERDICT: FAIL
   VERDICT: UNSATISFIABLE

---
## TASK

"###;

/// Between the task (plus project instructions) and the result.
const RESULT_SEPARATOR: &[u8] = b"\n---\n## RESULT\n\n";

/// The ISOLATED WORKTREE note's `printf` format, split at its two `%s`.
const NOTE: [&str; 3] = [
    "\nISOLATED WORKTREE: this task ran in its own git worktree, ",
    ", and the work to evaluate is there, uncommitted. Verify every criterion in that directory, never in the main working directory ",
    ", which does not contain this work. Paths in the task above have already been rewritten to point at the worktree.\n",
];

/// The prompt as `ai_run "$(cat "$PROMPT_TMP")"` receives it. `task` is
/// the rewritten copy for an isolated task, which also gets the note
/// (a shared task's prompt is unchanged).
pub(crate) fn build(
    task: &[u8],
    instructions: &str,
    worktree: Option<&WorktreeInputs>,
    result: &[u8],
) -> String {
    let mut bytes = Vec::with_capacity(
        PREAMBLE.len() + task.len() + instructions.len() + RESULT_SEPARATOR.len() + result.len(),
    );
    bytes.extend_from_slice(PREAMBLE.as_bytes());
    bytes.extend_from_slice(task);
    bytes.extend_from_slice(instructions.as_bytes());
    if let Some(wt) = worktree {
        bytes.extend_from_slice(NOTE[0].as_bytes());
        bytes.extend_from_slice(wt.worktree.as_os_str().as_bytes());
        bytes.extend_from_slice(NOTE[1].as_bytes());
        bytes.extend_from_slice(wt.main_workdir.as_os_str().as_bytes());
        bytes.extend_from_slice(NOTE[2].as_bytes());
    }
    bytes.extend_from_slice(RESULT_SEPARATOR);
    bytes.extend_from_slice(result);
    // `$(...)` drops NUL bytes (a NUL could not reach argv anyway).
    bytes.retain(|&b| b != 0);
    let text = match String::from_utf8_lossy(&bytes) {
        Cow::Borrowed(s) => s.to_owned(),
        Cow::Owned(s) => s,
    };
    text.trim_end_matches('\n').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preamble_is_the_reference_heredoc() {
        let script = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../reference/ai-utils/ai-eval"),
        )
        .expect("read reference ai-eval");
        let start =
            script.find("cat <<'PREAMBLE'\n").expect("heredoc start") + "cat <<'PREAMBLE'\n".len();
        let len = script[start..].find("\nPREAMBLE\n").expect("heredoc end") + 1;
        assert_eq!(PREAMBLE, &script[start..start + len]);
    }

    #[test]
    fn note_is_the_reference_printf() {
        let script = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../reference/ai-utils/ai-eval"),
        )
        .expect("read reference ai-eval");
        let start = script
            .find("printf '\\nISOLATED WORKTREE: ")
            .expect("note printf")
            + "printf '".len();
        let len = script[start..].find("' \\\n").expect("format end");
        let format = script[start..start + len].replace("\\n", "\n");
        assert_eq!(NOTE.join("%s"), format);
    }

    #[test]
    fn note_after_instructions_before_result() {
        let wt = WorktreeInputs {
            worktree: "/r/.ai-worktrees/t".into(),
            main_workdir: "/r".into(),
            container_path: String::new(),
        };
        let p = build(b"task\n", "instr\n", Some(&wt), b"result");
        assert!(p.ends_with(
            "task\ninstr\n\nISOLATED WORKTREE: this task ran in its own git worktree, /r/.ai-worktrees/t, and the work to evaluate is there, uncommitted. Verify every criterion in that directory, never in the main working directory /r, which does not contain this work. Paths in the task above have already been rewritten to point at the worktree.\n\n---\n## RESULT\n\nresult"
        ));
    }

    #[test]
    fn trailing_newlines_stripped_nuls_dropped() {
        let p = build(b"task\0\n\n\n", "", None, b"result\n\n");
        assert!(p.starts_with(PREAMBLE));
        assert!(p.ends_with("task\n\n\n\n---\n## RESULT\n\nresult"));
        assert!(!p.contains('\0'));
    }
}
