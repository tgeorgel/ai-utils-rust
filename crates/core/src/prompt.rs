//! The run prompts and the result report of `ai-task --run`: the work
//! prompt (l.788–845, with the ISOLATED WORKTREE paragraph of l.815–837),
//! the strategy prompt (l.1127–1140), and the report's header, body and
//! footer (l.786, l.943–990).
//!
//! The texts are copied byte for byte from `ai-task`; `tests/prompt.rs`
//! extracts them from the reference and compares. Prompts are `String`s: task
//! bytes that are not UTF-8 are replaced (a recorded departure). The report
//! body is bytes, because bash copies the raw captures into it.

use crate::ctx::Ctx;
use crate::project::{project_instructions, project_working_dir_with_home};
use crate::providers::Provider;
use crate::run::Isolated;
use crate::worktree::rewrite_workdir_paths;
use std::io::Write;
use std::path::{Path, PathBuf};

/// `PREAMBLE="…"`. It holds no expansion, so the source text is the value.
const PREAMBLE: &str = "AUTONOMOUS MODE: You have no user to interact with. Never ask questions, never present options (A/B/C), never wait for confirmation. Make the most reasonable decision and implement immediately. There is no event loop in this headless run: never wait on a monitored event, a scheduled wakeup, a task notification, or any asynchronous callback — those never fire here and the run will simply be killed. If a step needs test results or command output, run it SYNCHRONOUSLY, block on it, and read its output before continuing; if something genuinely cannot complete in one pass, finish now and record what remains in the ## Summary instead of parking to wait. Document choices in a ## Summary at the end. After the ## Summary, add a ## Suggested Commit Message section with a ready-to-use git commit message (subject + optional body) describing all changes. Do not run git commit yourself unless the task file explicitly requires it. CRITICAL: Never use git checkout, git restore, or git reset to undo a previous attempt's changes. Any untracked files or unstaged modifications in the working tree may be legitimate work from other concurrent tasks — do not delete or revert them. If you need to undo your own changes from a previous attempt, edit only the exact lines you added.

ACCEPTANCE CRITERIA: they define done, but they are not a licence to change anything this task was not asked to change. A criterion can be wrong: its arithmetic can be off, it can assert something about data or files outside this task's scope, or it can contradict another criterion. When a criterion cannot be satisfied by doing the task correctly, do NOT force it. Never delete, overwrite or restructure data, files or schema outside the task's stated scope to make a check pass, and never create a record whose only purpose is to move a count. Do the task correctly, leave the pre-existing state exactly as you found it, and report the conflict in the ## Summary: name the criterion, show the arithmetic or the query that disproves it, say what the correct value is, and state the decision the user has to make. An unsatisfiable criterion is a defect in the task file; reporting it precisely is the right outcome and is far more useful than a check forced green. If a previous attempt already made such an out-of-scope change (look for it in ## Evaluator Feedback), undo that change as part of this attempt and say so.";

/// The `PROJECT CONTEXT` paragraph, around `$PROJECTS_DIR/${PROJECT}.md`.
const PROJECT_CONTEXT: (&str, &str) = (
    "PROJECT CONTEXT: Before doing anything else, read the project file at ",
    " and follow its Working Directory, stack notes, and conventions. Task type (code vs writing) is defined there.",
);

/// The strategy prompt, in three parts around the two `$NEW_RETRIES`.
const STRATEGY: [&str; 3] = [
    "STRATEGY MODE: This task has failed evaluation ",
    " times. Diagnose the recurring failure pattern and suggest a concrete alternative approach for the next attempt.

Rules:
- Read the original task instructions and all ## Evaluator Feedback sections carefully.
- Identify what keeps going wrong: wrong approach, misread requirement, missing step, environment issue?
- Suggest a specific, different strategy. Name files, methods, commands, or patterns to try instead.
- Be concrete and actionable. Under 10 lines. No praise, no preamble, no closing remark.
- If the recurring failure is a criterion that CANNOT be satisfied by doing the task correctly, say exactly that and recommend stopping rather than retrying: name the criterion, give the arithmetic or query that disproves it, and name the decision the user must make. Never propose satisfying a criterion by deleting or restructuring data outside the task's scope, by creating a record whose only purpose is to move a count, or by any workaround that leaves the system worse than the honest shortfall. If an earlier attempt did one of those, the strategy is to undo it.
- Output only raw Markdown starting with exactly: ## Retry Strategy (Attempt ",
    ")

---
",
];

/// The heading the usage table is inserted before (`grep -q "^…"`).
const COMMIT_HEADING: &[u8] = b"## Suggested Commit Message";

/// `$(...)`: trailing newlines removed.
fn strip(s: &str) -> &str {
    s.trim_end_matches('\n')
}

/// `$(cat "$file")`: NUL bytes dropped, trailing newlines removed, decoded
/// lossily.
fn cat_checked(file: &Path) -> std::io::Result<String> {
    let mut bytes = std::fs::read(file)?;
    bytes.retain(|&b| b != 0);
    Ok(strip(&String::from_utf8_lossy(&bytes)).to_owned())
}

/// [`cat_checked`], a file that cannot be read reading as empty.
pub(crate) fn cat(file: &Path) -> String {
    cat_checked(file).unwrap_or_default()
}

/// The ISOLATED WORKTREE paragraph, in parts around `$WORKTREE`,
/// `$WORKTREE_BRANCH`, `$MAIN_WORKDIR` (twice) and `${CONTAINER_NOTE}`.
const ISOLATED: [&str; 6] = [
    "ISOLATED WORKTREE: this task runs in its own git worktree, ",
    ", on branch ",
    ". That directory is your working copy and the only place you change files. Wherever the project file, its instructions or this task name the project working directory ",
    ", in any spelling including one starting with ~/, use ",
    " instead; paths in the task below have already been rewritten that way. Never edit files under ",
    " outside the worktree: other work lives there.",
];

/// What follows `${CONTAINER_NOTE}`.
const ISOLATED_TAIL: &str = " Do not commit, switch branches, create branches or remove the worktree: when the task passes evaluation, the pipeline commits this branch itself, using your ## Suggested Commit Message.";

/// The container note, around `$CONTAINER_PATH` and `$CONTAINER_WT`.
const CONTAINER_NOTE: [&str; 3] = [
    " Inside a container that mounts the repository at ",
    ", the same working copy is ",
    ".",
];

/// `$(rewrite_workdir_paths … 2>/dev/null)` of an isolated run: its
/// stderr line dropped, trailing newlines removed (NULs too, as `$(...)`
/// drops them).
fn rewritten(iso: &Isolated, input: &[u8], home: &Path) -> String {
    let mut out = rewrite_workdir_paths(
        input,
        &iso.main_workdir,
        &iso.worktree,
        &iso.container_path,
        home,
        &mut std::io::sink(),
    );
    out.retain(|&b| b != 0);
    strip(&String::from_utf8_lossy(&out)).to_owned()
}

/// The ISOLATED WORKTREE paragraph of `iso`, with the container note when
/// the container path rewrites to somewhere else.
fn isolated_paragraph(iso: &Isolated, home: &Path) -> String {
    let wt = iso.worktree.to_string_lossy();
    let main = iso.main_workdir.to_string_lossy();
    let mut note = String::new();
    if !iso.container_path.is_empty() {
        let cwt = rewritten(iso, format!("{}\n", iso.container_path).as_bytes(), home);
        if cwt != iso.container_path {
            note = format!(
                "{}{}{}{cwt}{}",
                CONTAINER_NOTE[0], iso.container_path, CONTAINER_NOTE[1], CONTAINER_NOTE[2]
            );
        }
    }
    format!(
        "{}{wt}{}{}{}{main}{}{wt}{}{main}{}{note}{ISOLATED_TAIL}",
        ISOLATED[0], ISOLATED[1], iso.branch, ISOLATED[2], ISOLATED[3], ISOLATED[4], ISOLATED[5]
    )
}

/// The work prompt (bash `PREAMBLE` + blank line + `TASK_TEXT`) and the
/// working directory to run in.
///
/// `project` is the task's raw `## Project` value. When `projects/<project>.md`
/// exists, the PROJECT CONTEXT paragraph is added, and its working directory
/// is used when it is a directory. For an isolated run (`isolated`), the
/// working directory is the worktree, the task text is rewritten to point
/// at it, and the ISOLATED WORKTREE paragraph follows. Project instructions
/// and the provider's extra follow, each after a blank line, when not
/// empty. Warnings from `project_instructions` go to `err`.
///
/// A task file that cannot be read is an error, returned before the project
/// instructions are read: bash's `TASK_TEXT=$(cat …)` stops the run there
/// (`set -e`).
pub fn work_prompt(
    ctx: &Ctx,
    task_file: &Path,
    project: &str,
    provider: &dyn Provider,
    isolated: Option<&Isolated>,
    err: &mut dyn Write,
) -> std::io::Result<(String, Option<PathBuf>)> {
    let mut preamble = PREAMBLE.to_owned();
    let mut workdir = None;
    if !project.is_empty() {
        let file = format!("{}/{project}.md", ctx.tree.projects().to_string_lossy());
        if Path::new(&file).is_file() {
            preamble.push_str("\n\n");
            preamble.push_str(PROJECT_CONTEXT.0);
            preamble.push_str(&file);
            preamble.push_str(PROJECT_CONTEXT.1);
            workdir = project_working_dir_with_home(&ctx.tree, project, &ctx.home)
                .filter(|wd| wd.is_dir());
        }
    }
    let mut task_text = cat_checked(task_file)?;
    if let Some(iso) = isolated {
        workdir = Some(iso.worktree.clone());
        // `< "$TASK_FILE"`: bash read it a moment ago with `cat`.
        task_text = rewritten(iso, &std::fs::read(task_file)?, &ctx.home);
        preamble.push_str("\n\n");
        preamble.push_str(&isolated_paragraph(iso, &ctx.home));
    }
    let instructions = project_instructions(&ctx.tree, project, &ctx.home, err);
    for block in [
        strip(&instructions),
        strip(&provider.preamble_extra(task_file)),
    ] {
        if !block.is_empty() {
            preamble.push_str("\n\n");
            preamble.push_str(block);
        }
    }
    Ok((format!("{preamble}\n\n{task_text}"), workdir))
}

/// The strategy prompt after failed evaluation number `attempt`, with the
/// task file as it now is (its feedback sections included).
pub fn strategy_prompt(task_file: &Path, attempt: u32) -> String {
    format!(
        "{}{attempt}{}{attempt}{}{}",
        STRATEGY[0],
        STRATEGY[1],
        STRATEGY[2],
        cat(task_file)
    )
}

/// The report's opening block, written before the agent call.
pub fn report_header(task_name: &str, runner: &str, started: &str) -> String {
    format!("# {task_name}\n\n**Runner:** {runner}\n**Started:** {started}\n\n---\n\n")
}

/// The report's closing block.
pub fn report_footer(finished: &str) -> String {
    format!("\n---\n\n**Finished:** {finished}\n")
}

/// The report body after a completed agent call, from its two captures.
///
/// - The body is the response text plus a newline. When the text is empty
///   and either capture is not, it is a WARNING block quoting both captures
///   raw instead.
/// - The provider's usage table is inserted, followed by a blank line,
///   before every line starting with `## Suggested Commit Message`, each of
///   its lines newline-ended (awk). With no such line, the body, a blank line and the table follow
///   each other as they are (`cat`).
pub fn report_body(provider: &dyn Provider, json: &Path, err: &Path) -> Vec<u8> {
    let text = provider.json_text(json);
    let text = strip(&text);
    let read = |p: &Path| std::fs::read(p).unwrap_or_default();
    let (out, errs) = (read(json), read(err));
    let mut body = Vec::new();
    if text.is_empty() && (!out.is_empty() || !errs.is_empty()) {
        body.extend_from_slice(b"> [ai-task] WARNING: could not parse the runner's JSON output (no response text).\n> Raw stdout and stderr captures follow.\n\n_stdout:_\n```\n");
        body.extend_from_slice(&out);
        body.extend_from_slice(b"```\n\n_stderr:_\n```\n");
        body.extend_from_slice(&errs);
        body.extend_from_slice(b"```\n");
    } else {
        body.extend_from_slice(text.as_bytes());
        body.push(b'\n');
    }

    let table = provider.usage_table(json).into_bytes();

    let lines = || {
        let trimmed = body.strip_suffix(b"\n").unwrap_or(&body);
        (!body.is_empty())
            .then(|| trimmed.split(|&b| b == b'\n'))
            .into_iter()
            .flatten()
    };
    if !lines().any(|l| l.starts_with(COMMIT_HEADING)) {
        let mut out = body.clone();
        out.push(b'\n');
        out.extend_from_slice(&table);
        return out;
    }
    let table_lines: Vec<&[u8]> = {
        let t = table.strip_suffix(b"\n").unwrap_or(&table);
        if table.is_empty() {
            Vec::new()
        } else {
            t.split(|&b| b == b'\n').collect()
        }
    };
    let mut out = Vec::with_capacity(body.len() + table.len() * 2);
    for line in lines() {
        if line.starts_with(COMMIT_HEADING) {
            for t in &table_lines {
                out.extend_from_slice(t);
                out.push(b'\n');
            }
            out.push(b'\n');
        }
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out
}
