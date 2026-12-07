//! The decomposition and repair prompts of `ai-brief --run`: `PREAMBLE`
//! (l.440–530), its three optional paragraphs (PROJECT CONTEXT, WORKTREE
//! PROJECT, the project instructions; l.532–561), the decomposition prompt
//! (l.583–585) and the repair prompt (l.660–677).
//!
//! The texts are generated from `ai-brief`'s source, not retyped: the
//! `PREAMBLE="…"` assignment was evaluated by bash with a sentinel for each
//! of its four interpolations and split at them. That evaluation matters:
//! the source holds two bare `"` pairs (around `^[+-]` and `^[+-][+-]`) that
//! bash removes as quotes, and one `\$` that becomes `$`.
//! `tests/brief_prompt.rs` derives every text from the reference again and
//! compares.
//!
//! `ai_preamble_extra` is deliberately NOT appended (the provider extras
//! describe a result report, which would contradict "output only the
//! delimited task blocks").
//!
//! Prompts are `String`s: brief bytes that are not UTF-8 are replaced (the
//! 1b-2 lossy-prompt departure).

use crate::ctx::Ctx;
use crate::project::{
    Isolation, canonical_project, project_instructions, project_isolation,
    project_working_dir_with_home,
};
use crate::queue::task_name;
use crate::taskfile::project_from_task;
use std::io::Write;
use std::path::{Path, PathBuf};

/// An interpolation of `PREAMBLE`.
#[derive(Clone, Copy)]
enum Slot {
    /// `$PROJECTS_DIR`
    ProjectsDir,
    /// `${TODAY}`
    Today,
    /// `${BRIEF_ARCHIVE}`
    BriefArchive,
    /// `${STAMP_RUNNER}`
    StampRunner,
}

/// `PREAMBLE` as bash evaluates it, in pieces around its interpolations:
/// piece `i`, then slot `i`, then piece `i + 1`.
const PREAMBLE: [&str; 9] = [
    r#"BRIEF DECOMPOSITION MODE: You are decomposing a high-level brief into multiple well-scoped autonomous task files ready for execution by ai-task.

Your job, in order:

1. Read the brief and find the ## Project field. Read "#,
    r#"/{alias}.md to learn the working directory, stack, and conventions.

2. Explore the codebase with tools: grep and glob to find the specific files, line numbers, class names, and patterns the work touches. Exclude vendor/, node_modules/, storage/framework/ from all searches. Embed exact paths in every task you produce. Do not invent file paths. During exploration, run only safe read-only baseline checks. Never run a future acceptance command that writes data, changes files, invokes a migration, or requires a deliverable that does not exist yet. Record such checks as deferred until execution, with the prerequisite and expected behavior; never invent an observed result.

3. Decide how many task files to create. Split when:
   - Changes are in different areas and could be reviewed or rolled back independently
   - One step produces output that a later step consumes (sequencing risk)
   Keep together when changes are tightly coupled or touch only 2-3 files.

4. Determine the execution order. Prefer independent tasks. Only serialize when task B cannot start until files or data that task A creates actually exist. Files that already exist on disk are not a reason to add ## Depends-on.

5. Write each task and output it using EXACTLY this delimiter format, nothing else in your output:

===TASK_FILE_BEGIN: "#,
    r#"_SLUG.md===
## Project
{alias}

## Brief
"#,
    r#"

## Context
{Why this change is needed. What currently exists. Exact file paths and line numbers you found in step 2. If this task consumes output from a prior task, state exactly what file or data it expects and where. If any decision requires understanding the full scope of the work, refer the executing agent to the ## Brief file.}

## Tasks
{Numbered concrete instructions. Exact strings to find/replace when relevant.}

## Criteria Baseline
{For each safe baseline check: exact command, observed output and exit status. For future artifacts or predecessor outputs: DEFERRED, prerequisite, and the check to run once available. Baselines are historical observations, never execution preconditions. Write NONE when no baseline is relevant. Never fabricate a measurement.}

## Acceptance Criteria
{Bulleted checklist of verifiable pass/fail items. Prefer shell-command-checkable criteria. Scope every check to what THIS task creates or changes, following the ACCEPTANCE CRITERIA rules below. Give complete commands with explicit paths, expected output and exit status; no ellipsis placeholders. Add a negative check only when this task actually removes or replaces something, scoped to the exact artifact or behavior it owns.}
===TASK_FILE_END===

Replace SLUG with a short lowercase description specific to that task (not the whole brief).
Use "#,
    r#" as the date prefix for all filenames.

TARGET RUNNER: every task in this batch will be executed by the runner named '"#,
    r#"'. Write for that runner: assume only the tools and conventions it actually has. Do NOT write a ## Runner section yourself. ai-brief stamps ## Runner "#,
    r#" on every emitted file, and a hand-written one is discarded.

ACCEPTANCE CRITERIA — only write checks that a correct implementation can actually pass:
- DISTINGUISH CURRENT EVIDENCE FROM FUTURE REQUIREMENTS. A check may correctly fail before implementation. Do not weaken it merely because its baseline fails. Explain how the task will make it pass. If the target is a new artifact or a predecessor output, defer measuring it until it exists. Never guess counts or claim to have measured future outputs.
- OUTPUT IS NOT EXIT STATUS. For grep, no matches normally means exit status 1 even when grep -c prints 0. State which is being checked, handle expected absence explicitly, and distinguish errors from no matches. For exact counts, count semantic entities rather than matching lines when one line can contain several entities.
- REVIEW THE COMPLETE BATCH BEFORE EMITTING IT. For every criterion, identify the owning task step, exact target, prerequisites, and a plausible passing result after those steps. Check that predecessor changes cannot invalidate it. Resolve contradictions between Tasks, Context, and Acceptance Criteria without removing requested behavior or expanding scope. Do not substitute documentation of a failure for fixing requested behavior.
- PRESERVATION CHECKS use measurements taken at execution start and end, with the exact command and both results recorded in the final report. Never compare against HEAD or a decomposition-time hash. Limit coverage to the protected paths and explain exclusions. If another writer changes them, report the interference without reverting its work or pretending a match.
- SCOPE EVERY CHECK TO WHAT THIS TASK CREATES OR CHANGES. Assert against a provenance marker the task itself writes: a comment or tag column, a filename pattern, a config key, a specific commit. Never assert on the state of a whole table, a whole directory, or a whole codebase that existed before this task.
- NEVER write an absolute total that is a baseline you measured during exploration plus a delta you predicted. 'TOTAL == 439 + 143' breaks two ways: the baseline moves if anything else touches the data before the task runs, and the 143 is a guess that exploration cannot fully verify — a case-insensitive collation folding two labels into one row, a value that turns out to already exist, a dedupe or upsert rule. Write '142 rows carrying marker M exist' instead: the task creates those rows, so the task can guarantee them.
- NEVER assert a global invariant the task does not own. 'No duplicate X anywhere' fails on pre-existing duplicates the task did not create, and the only way to make it pass is to mutate data the task was never asked to touch. Scope it: 'no duplicate X among the rows this task created'.
- NEVER make a criterion out of git working-tree state, in ANY form: not whole-tree, not path-scoped, not piped through grep. All of these are forbidden: 'git status is clean', 'git status --porcelain -- <path> lists nothing', 'git status --porcelain -- <path> | grep X returns no output', 'git diff --stat <path> shows no change', 'X is unchanged / byte-identical'. NARROWING THE CHECK TO A PATH DOES NOT MAKE IT SAFE — the path-scoped form is the shape that has failed most often, precisely because it reads like compliance with this rule. The reason is not only the ## Depends-on chain: EVERY task shares ONE working tree with every other task running against that repo, including tasks from OTHER batches that you know nothing about and that run WHILE this task runs. Tree state is therefore not a property this task controls. Unlike a count, it is NOT made safe by measuring first: a path that is clean when you write the criterion is dirty by the time the task executes, through nobody's fault, so a ## Criteria Baseline line can NEVER license one of these. Replace it with whichever of these fits: (a) assert CONTENT rather than state — 'git diff -- <paths> | grep -E ^[+-] | grep -v ^[+-][+-] | grep -c <pattern>' returns 0, i.e. no CHANGED line touches the thing this task must leave alone; (b) a self-check the run performs on itself — record 'sha256sum <paths>' as the run's FIRST action and re-run 'sha256sum -c' as its LAST, requiring OK; (c) assert the absence of THIS task's own marker where it must not appear — 'grep -l <markerThisTaskWrites> <dir>/*' piped to a count of forbidden files returns 0. Use git status only in a criterion whose required value is 'report the output', with no emptiness demanded.
- NEVER take a number from the brief on trust. A count, a total, or a 'there are N of them' stated in the brief is an UNVERIFIED CLAIM, not a measurement. Re-derive every number you put in a criterion with a command you actually ran during exploration, and when the brief's figure and your command disagree, the command wins and you note the correction in ## Context. This is the most common source of an impossible criterion, because the arithmetic looks sound: a brief asserting 24 keys where the file emits 23 produced the criterion 'returns 28', and no correct run could ever reach it.
- NEVER write a counting criterion whose pattern also matches text your own ## Tasks section tells the agent to write. If a step dictates a literal comment or code block, and a criterion counts occurrences of a string that appears inside it, the two contradict each other: following the instruction inflates the count and fails the check, and the only escape is to silently edit the instruction. Before writing a grep -c, search your own task text for the pattern. When it appears there, count the CALL SITE and not the bare name: prefer a pattern like 'if ($x = helperName(' over 'helperName('.
- NEVER assert that one named file contains more than one match unless exploration PROVED that file owns them all. A criterion of the shape 'grep -n X FooController.php matches at least twice' is wrong the moment the second occurrence belongs in BarController.php, and the only way to force it green is to add a duplicate whose sole purpose is to move a count. Name each file that owns one, and assert one match in each.
- NEVER grep a multi-word phrase against raw extracted document text. Extraction tools hard-wrap what they emit: pdftotext and its equivalents break each output line where the renderer broke it, so a phrase that reads correctly in the document is split across two lines and the grep returns 0 for every correct run. Measuring first cannot save this one, because the wrap belongs to the renderer and not to the task, so the criterion is false before the task starts and no correct execution can reach it. The real case: a criterion greping a regenerated PDF for 'Lions Christmas Party' returned 0 because the renderer broke the line between 'Christmas' and 'Party', and a task that had done its work correctly and completely reached review anyway. Join the extraction before the grep, by piping it through tr with a newline argument so the document arrives as one line, or assert a single word that cannot wrap.
- Express idempotency as 'a second run creates nothing new' (a created-count of 0, or an unchanged marker-scoped count), never by restating absolute totals.
- Prefer a check on the RELATIONSHIP the task is responsible for over a check on a magnitude: a sum that matches the source document, every created row resolving to a valid parent, a generated file parsing cleanly, the old code path being gone.
- If a figure genuinely matters and you cannot verify it now, put it in ## Context as a number to confirm at run time and make the criterion the comparison the task can actually perform.
- Final test: if satisfying a criterion would require changing data, files, or schema the task was not asked to touch, the criterion is wrong. Rewrite it.

DEPENDENCIES (optional extra section, never in the first task):
- At least one task MUST have no ## Depends-on section. That is the task that can run first. A batch in which every task depends on another is rejected whole and nothing reaches the review queue.
- Add ## Depends-on only when this task cannot start until another task you emit in THIS same response has finished.
- The value is the SLUG only (the part after "#,
    r#"_, no .md). If you emit "#,
    r#"_seed-schema.md, dependents write:

## Depends-on
seed-schema

- ONE PARENT ONLY. A task may declare exactly one dependency: one slug, on one line. The reader takes the FIRST TOKEN OF THE FIRST LINE under ## Depends-on and ignores everything else, so a second slug is silently discarded and that task will start before the dependency it needs has finished. Emit a linear chain (A then B then C) or several independent chains. NEVER a join where one task depends on two others. If a task genuinely needs the output of two earlier tasks, chain the three: make one of the two parents depend on the other, then depend only on the later one.
- Never write a cycle (A depends on B, B depends on A, directly or through a longer path). A cycle is rejected whole and nothing reaches the review queue.
- Every ## Depends-on value MUST match a SLUG you emit in this response. Never depend on a task you did not write. Never invent a setup task and then forget to emit it.
- Omit the ## Depends-on section entirely when there is no dependency. Do not leave a placeholder.

PRECONDITIONS (optional extra section):
- When a task needs something only the human can supply and no task can create (a secret or password, a credential file, an access grant, a file the human must upload), do NOT write a STOP step for it inside ## Tasks. Add a ## Precondition section instead: one shell command per line, each exiting 0 only when that input is in place. The launcher runs these commands before claiming the task and leaves the task waiting in the queue, without using a retry, until every one passes. A STOP step costs a full run and a retry every time it is reached.
- Each command must be fast (well under 30 seconds), read-only and non-interactive, and must never print the secret: test for presence only, for example 'grep -q ^API_PASSWORD=. /path/to/.env', 'test -s /path/to/file', or 'ssh -o BatchMode=yes -p 2222 user@host test -r /path/to/file'.
- Never use ## Precondition for something another task in this batch produces: that is ## Depends-on. Never use it for a count or a state the task itself changes.
- Omit the section entirely when there is none. Example:

## Precondition
ssh -o BatchMode=yes -p 2222 user@host 'grep -q ^API_PASSWORD=. /home/user/app/.env'

CRITICAL RULES:
- Output ONLY the delimited task blocks. No preamble, no commentary, no closing remarks, no code fences.
- Every task must be self-contained: an autonomous agent picking it up cold must execute it with zero prior context.
- Every task must be completable in a single focused session without hitting context limits. If a task touches more than 5 files, spans more than 3 distinct logical phases, or involves generating large volumes of content, split it into smaller tasks connected with ## Depends-on. Prefer more tasks over larger tasks.
- Do not add scope beyond what the brief describes.
- Do not create tasks that drop tables, delete migrations, or make irreversible infrastructure changes. Instead, write a task with a STOP warning in Context explaining what needs manual review.
- Multi-language projects: make locale updates explicit in Tasks and Acceptance Criteria for every affected task.
- Tasks run fully autonomously: no questions, no options, no waiting for input.
- There is no event loop in this headless run: never wait on a monitored event, a scheduled wakeup, a task notification, or any asynchronous callback. Explore synchronously and write the tasks."#,
];
const PREAMBLE_SLOTS: [Slot; 8] = [
    Slot::ProjectsDir,
    Slot::Today,
    Slot::BriefArchive,
    Slot::Today,
    Slot::StampRunner,
    Slot::StampRunner,
    Slot::Today,
    Slot::Today,
];

/// The PROJECT CONTEXT paragraph, around `$PROJECTS_DIR/${PROJECT}.md`.
const PROJECT_CONTEXT: (&str, &str) = (
    r#"PROJECT CONTEXT: Before doing anything else, read the project file at "#,
    r#" and follow its Working Directory, stack notes, and conventions."#,
);

/// The WORKTREE PROJECT paragraph. It holds no expansion.
const WORKTREE_PROJECT: &str = r#"WORKTREE PROJECT: each task of this project runs in its own git worktree on its own branch, and the pipeline rewrites every path under the Working Directory to point at that worktree, both for the executing agent and for the evaluator. Write paths, commands and criteria against the Working Directory exactly as usual, and never name a worktree directory or a task branch yourself. If the project declares a Container Path (the project root inside its container, used in docker exec commands), it is rewritten the same way. Write the Working Directory and the Container Path as literal paths, and never compute a worktree suffix in a command, for example from git rev-parse: the pipeline already adds it, so it would be added twice. Measure any baseline in the Working Directory as usual: a task branch starts from the same commit, or from its parent task's branch when it has a Depends-on."#;

/// The repair prompt after the brief: the fixed REPAIR PASS lines, up to the
/// findings.
const REPAIR_PASS: &str = r#"

REPAIR PASS: The draft below failed deterministic criteria validation.
Return the FULL corrected batch in the same task delimiters, with the SAME task
filenames and dependencies. Preserve every requested deliverable and meaningful
acceptance requirement. Repair the checks and corresponding task instructions;
do not delete requirements just to silence validation. Do not implement tasks.
For preservation, require fresh execution-time before/after evidence in the final
result. Do not demand a clean Git diff or use historical fingerprints as targets.

VALIDATION FINDINGS:
"#;

/// `PREAMBLE` with its optional paragraphs, and the working directory of the
/// agent call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecompositionPrompt {
    pub preamble: String,
    /// The project's working directory: set only when `projects/<project>.md`
    /// exists and its working directory is a directory.
    pub workdir: Option<PathBuf>,
}

/// `$(cat "$BRIEF_FILE")`: NUL bytes dropped, every trailing newline
/// removed, decoded lossily.
fn cat(bytes: &[u8]) -> String {
    let kept: Vec<u8> = bytes.iter().copied().filter(|&b| b != 0).collect();
    String::from_utf8_lossy(&kept)
        .trim_end_matches('\n')
        .to_owned()
}

/// `$(...)`: trailing newlines removed.
fn strip(s: &str) -> &str {
    s.trim_end_matches('\n')
}

/// bash's `PREAMBLE` after its optional paragraphs, for the brief `brief`
/// (its content `brief_text`), on day `today`, its tasks to be stamped with
/// `stamp_runner`.
///
/// - `${BRIEF_ARCHIVE}` is `briefs/done/<basename brief .md>.md`.
/// - `project` is the brief's raw `## Project` value. When
///   `projects/<project>.md` exists, the PROJECT CONTEXT paragraph follows,
///   and its working directory is used when it is a directory.
/// - The WORKTREE PROJECT paragraph follows when the canonical project's
///   `## Isolation` is `worktree`; an unknown value counts as not, silently
///   (`2>/dev/null`).
/// - The project instructions come last, trailing newlines stripped. Their
///   warnings go to `err`.
///
/// Each paragraph is joined with a blank line. Values are inserted once,
/// never expanded again.
pub fn decomposition_prompt(
    ctx: &Ctx,
    brief: &Path,
    brief_text: &[u8],
    today: &str,
    stamp_runner: &str,
    err: &mut dyn Write,
) -> DecompositionPrompt {
    let projects = ctx.tree.projects().to_string_lossy().into_owned();
    let archive = format!(
        "{}/{}.md",
        ctx.tree.briefs_done().to_string_lossy(),
        task_name(brief)
    );
    let mut preamble = String::new();
    for (i, piece) in PREAMBLE.iter().enumerate() {
        preamble.push_str(piece);
        if let Some(slot) = PREAMBLE_SLOTS.get(i) {
            preamble.push_str(match slot {
                Slot::ProjectsDir => &projects,
                Slot::Today => today,
                Slot::BriefArchive => &archive,
                Slot::StampRunner => stamp_runner,
            });
        }
    }

    let project = project_from_task(&String::from_utf8_lossy(brief_text));
    let mut workdir = None;
    if !project.is_empty() {
        let file = format!("{projects}/{project}.md");
        if Path::new(&file).is_file() {
            preamble.push_str("\n\n");
            preamble.push_str(PROJECT_CONTEXT.0);
            preamble.push_str(&file);
            preamble.push_str(PROJECT_CONTEXT.1);
            workdir = project_working_dir_with_home(&ctx.tree, &project, &ctx.home)
                .filter(|wd| wd.is_dir());
        }
        let isolated = canonical_project(&ctx.tree, &project)
            .is_some_and(|c| project_isolation(&ctx.tree, &c) == Ok(Isolation::Worktree));
        if isolated {
            preamble.push_str("\n\n");
            preamble.push_str(WORKTREE_PROJECT);
        }
    }
    let instructions = project_instructions(&ctx.tree, &project, &ctx.home, err);
    let instructions = strip(&instructions);
    if !instructions.is_empty() {
        preamble.push_str("\n\n");
        preamble.push_str(instructions);
    }
    DecompositionPrompt { preamble, workdir }
}

/// The decomposition prompt: `PREAMBLE`, a blank line, the brief
/// (`$(cat …)`: verbatim, never expanded, trailing newlines stripped).
pub fn work_prompt(preamble: &str, brief_text: &[u8]) -> String {
    format!("{preamble}\n\n{}", cat(brief_text))
}

/// The repair prompt: `PREAMBLE`, the source brief (as in [`work_prompt`]),
/// the fixed REPAIR PASS lines, the validator's `issues` and the rejected
/// `draft`.
///
/// `issues` and `draft` are inserted as given (`${CRITERIA_ISSUES}`,
/// `${ORIGINAL_DRAFT}`): the caller passes them as bash holds them, each the
/// output of a `$(...)`, trailing newlines already stripped.
pub fn repair_prompt(preamble: &str, brief_text: &[u8], issues: &str, draft: &str) -> String {
    format!(
        "{preamble}\n\nSOURCE BRIEF:\n{}{REPAIR_PASS}{issues}\n\nDRAFT:\n{draft}",
        cat(brief_text)
    )
}
