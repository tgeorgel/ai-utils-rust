//! The planner kind: `dispatch_planner` (ai-scheduled l.732–926).
//!
//! Reads pipeline state (recent done/ results, project files, the live
//! queues, review/) and asks for a small ranked set of suggestion stubs the
//! user is not already tracking; writes up to `plan_ahead_max` of them into
//! `suggestions/` through `write_stub`. A `NONE` line is a successful run.
//! Every read here is read-only and bounded: the queue listing names
//! `inbox/` but never writes there.
//!
//! A run that did not happen (`read` agent, cooldown, auth failure, 124,
//! empty answer, dry run) stamps nothing. bash runs this inside
//! `( dispatch_planner … ) || log`, so errexit is off for the whole body: a
//! failed write prints a line on `err` and the run carries on. Only the
//! subshell's last command decides its status: the final stamp, but not
//! the `NONE` path's, which is followed by `return 0`.
//!
//! The prompt is generated from `ai-scheduled`'s source, not retyped: the
//! double-quoted `prompt` assignment of `dispatch_planner` split at its
//! `$name` expansions (it holds no `\`, backtick or `"`).
//! `tests/scheduled_planner.rs` derives it from the reference again.
//!
//! Departures (recorded): with `nullglob` on, a `done/` with no `*.md`
//! entry (empty, unreadable or absent) turns `ls -t done/*.md` into `ls -t`
//! of the working directory, whose files bash then summarises; Rust never
//! reads the cwd and gives `(none)`. A `.md` directory in `done/` is listed
//! by `ls` as its entries' bare names, each read against the cwd, so bash
//! summarises a cwd file sharing a name with one of them; Rust lists
//! nothing for the directory. A non-numeric `plan_ahead_max` makes bash's `[` print one
//! error line per stub; Rust prints none (and, like bash, caps nothing).
//! On an answer larger than the pipe buffer, bash's `printf | grep -qx`
//! can fail with 141 under pipefail and miss a `NONE` line; Rust always
//! sees it (the Task 3 `has_line` ruling).

use super::agent::{agent_memory_block, append_agent_memory, permission_block};
use super::{
    Answer, DispatchStatus, JobsArgs, JobsDeps, ResolvedJob, Settings, agent_call, cat, concat,
    cooldown_active, glob, log, report, show_prompt, stamp,
};
use crate::ctx::Ctx;
use crate::job::Permission;
use crate::suggest::{cap, split, stub_slug_flat, write_stub};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// `prompt`, around `$perm_block`, `$PLAN_AHEAD_MAX`, `$slug`,
/// `$done_ctx`, `$proj_ctx`, `$queue_ctx`, `$fail_ctx` and `$mem_block`.
pub const PROMPT: [&str; 9] = [
    r#"PLANNER MODE: You are a cross-project planner for an autonomous task pipeline. Synthesise across the pipeline state below and propose a SMALL RANKED set of the highest-value next tasks the user is NOT already tracking."#,
    r#"

Rules:
- Silence is acceptable. The goal is a SMALL set of genuinely high-value work, quality over quantity. Propose AT MOST "#,
    r#" stubs.
- RANK your suggestions by value, most valuable FIRST.
- NEVER re-propose anything already in the queues listed below: those are tracked already.
- Prefer synthesis that a per-task reflex cannot do: connect several recent completed tasks, advance a project's roadmap, unblock or rethink a failed task, or propagate work across projects.
- For a cross-project suggestion, respect the ORIGIN project's ## Relationships verbs only: 'mirror -> X' means a code task in X, 'content -> X' means a writing task in X. NEVER invent a target project that project does not list.
- Each stub must be concrete: a clear title, what to do, and acceptance criteria. Scope each to under ~5 files and split anything larger.

Output ONLY the stubs, each fenced EXACTLY as below, most valuable first, with no preamble and no closing remark. If nothing is worth proposing, output the single line: NONE

===SUGGESTION===
slug: <kebab-case-unique-slug>
project: <target project alias>
kind: <same-project|mirror|content>
---
# <Title>

## Project
<target project alias>

## Origin
Proposed by the '"#,
    r#"' planner on a scheduled run.

<body: what to do, plus acceptance criteria>
===END===

--- RECENT COMPLETED WORK (last ~15 by mtime, filename + ## Summary) ---
"#,
    r#"
--- PROJECT FILES (goals, roadmap, ## Relationships) ---
"#,
    r#"
--- CURRENT QUEUES (already tracked — do NOT re-propose) ---
"#,
    r#"
--- FAILED TASKS awaiting a rethink ---
"#,
    r#""#,
    r#""#,
];

/// The planner prompt (l.817–860) from its interpolated parts, in order.
pub fn planner_prompt(parts: [&str; 8]) -> String {
    let mut out = String::new();
    for (i, piece) in PROMPT.iter().enumerate() {
        out.push_str(piece);
        if let Some(s) = parts.get(i) {
            out.push_str(s);
        }
    }
    out
}

/// `awk '/^## Summary/{f=1;print;next} f&&/^## /{exit} f{print}'` inside
/// `$(…)`: from the first line starting `## Summary` (printed; a later one
/// is printed too and does not end it) to the next other `## ` line.
fn summary(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if bytes.is_empty() {
        return out;
    }
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let mut f = false;
    for line in body.split(|&b| b == b'\n') {
        if line.starts_with(b"## Summary") {
            f = true;
        } else if f && line.starts_with(b"## ") {
            break;
        } else if !f {
            continue;
        }
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    while out.last() == Some(&b'\n') {
        out.pop();
    }
    out
}

/// The `.md` names of a bash glob over `dir` (`nullglob`, no dotfiles,
/// byte order).
fn md_names(dir: &Path) -> Vec<String> {
    glob(dir)
        .into_iter()
        .filter(|n| n.as_bytes().ends_with(b".md"))
        .map(|n| n.to_string_lossy().into_owned())
        .collect()
}

/// `ls -t "$DONE_DIR"/*.md | head -15`, then `[ -f ]`: newest first by
/// mtime (full precision), ties in name order. A directory (or a link to
/// one) is not an entry: ls lists its contents apart, see the module
/// departures. A symlink is sorted by its own mtime, not its target's
/// (measured); a dangling one takes a slot before `[ -f ]` drops it.
fn recent_done(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut entries: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for name in md_names(dir) {
        let path = concat(dir, &name);
        if std::fs::metadata(&path).is_ok_and(|md| md.is_dir()) {
            continue;
        }
        let mtime = match std::fs::symlink_metadata(&path) {
            Ok(md) => md.modified(),
            Err(_) => continue,
        };
        let Ok(mtime) = mtime else { continue };
        entries.push((mtime, name, path));
    }
    entries.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.as_bytes().cmp(b.1.as_bytes()))
    });
    entries
        .into_iter()
        .take(15)
        .filter(|(_, _, p)| p.is_file())
        .map(|(_, n, p)| (n, p))
        .collect()
}

/// `done_ctx` (l.775–781).
fn done_context(ctx: &Ctx, err: &mut dyn Write) -> String {
    let mut out = String::new();
    for (name, path) in recent_done(&ctx.tree.done()) {
        let summ = match std::fs::read(&path) {
            Ok(b) => String::from_utf8_lossy(&summary(&b)).into_owned(),
            Err(e) => {
                report(err, &path, &e);
                String::new()
            }
        };
        let summ = if summ.is_empty() {
            "(no ## Summary section)"
        } else {
            &summ
        };
        out.push_str(&format!("### {name}\n{summ}\n\n"));
    }
    if out.is_empty() {
        out.push_str("(none)");
    }
    out
}

/// `proj_ctx` (l.785–793): the job's own project file when it names one
/// that exists, else every `projects/*.md`.
fn project_context(ctx: &Ctx, project: Option<&str>, err: &mut dyn Write) -> String {
    let dir = ctx.tree.projects();
    let mut out = String::new();
    match project.map(|p| (p, concat(&dir, format!("{p}.md")))) {
        Some((p, file)) if file.is_file() => {
            out.push_str(&format!("### {p}\n{}\n\n", cat(&file, err)));
        }
        _ => {
            for name in md_names(&dir) {
                let file = concat(&dir, &name);
                if !file.is_file() {
                    continue;
                }
                let stem = &name[..name.len() - 3];
                out.push_str(&format!("### {stem}\n{}\n\n", cat(&file, err)));
            }
        }
    }
    if out.is_empty() {
        out.push_str("(no project files)");
    }
    out
}

/// `- <name>` for each `*.md` regular file of each directory in order.
fn listing(dirs: &[PathBuf], empty: &str) -> String {
    let mut out = String::new();
    for dir in dirs.iter().filter(|d| d.is_dir()) {
        for name in md_names(dir) {
            if concat(dir, &name).is_file() {
                out.push_str(&format!("- {name}\n"));
            }
        }
    }
    if out.is_empty() {
        out.push_str(empty);
    }
    out
}

/// `dispatch_planner` (l.738–926).
pub fn dispatch(
    ctx: &Ctx,
    settings: &Settings,
    job: &ResolvedJob,
    args: &JobsArgs,
    deps: &JobsDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> DispatchStatus {
    let slug = job.slug.as_str();
    let runner = job.runner.as_str();
    let agent = job.agent.as_deref();
    // A proposal is a planner's only output: a `read` routine is skipped
    // before the call, with no stamp and no memory line.
    if agent.is_some() && job.perm == Some(Permission::Read) {
        log(
            out,
            &format!(
                "job '{slug}': permission 'read' — a planner cannot propose under this permission, skipping"
            ),
        );
        return DispatchStatus::Ok;
    }
    if cooldown_active(ctx, runner, SystemTime::from((deps.now)())) {
        log(
            out,
            &format!(
                "job '{slug}': skipped, runner '{runner}' is in auth cooldown — retries once it lapses"
            ),
        );
        return DispatchStatus::Ok;
    }

    let tree = &ctx.tree;
    let done_ctx = done_context(ctx, err);
    let proj_ctx = project_context(ctx, job.project.as_deref(), err);
    let queue_ctx = listing(
        &[
            tree.inbox(),
            tree.backlog(),
            tree.backlog_review(),
            tree.suggestions(),
            tree.run(),
        ],
        "(queues empty)",
    );
    let fail_ctx = listing(&[tree.review()], "(no failed tasks)");
    let perm_block = permission_block(agent, job.perm);
    let mem_block = agent_memory_block(tree, slug, agent, settings.memory_lines);
    let max = settings.plan_ahead_max_raw.as_str();
    let prompt = planner_prompt([
        &perm_block,
        max,
        slug,
        &done_ctx,
        &proj_ctx,
        &queue_ctx,
        &fail_ctx,
        &mem_block,
    ]);

    if args.dry_run {
        let model = if job.model_raw.is_empty() {
            "provider default"
        } else {
            &job.model_raw
        };
        log(
            out,
            &format!(
                "job '{slug}': WOULD run a planner call as runner '{runner}' (model '{model}', cap {max} stubs)"
            ),
        );
        if args.show_prompt {
            show_prompt(out, slug, &prompt);
        }
        return DispatchStatus::Ok;
    }

    let (rc, text) = match agent_call(ctx, settings, job, prompt, deps, "Planner", out, err) {
        Answer::Done(status) => return status,
        Answer::Text { rc, text } => (rc, text),
    };
    if rc == 124 || text.is_empty() {
        let why = if rc == 124 {
            format!("planner timed out after {}m", settings.timeout_min_raw)
        } else {
            format!("planner returned nothing (exit {rc})")
        };
        log(
            out,
            &format!("job '{slug}': {why} — deferred (no state write)"),
        );
        return DispatchStatus::Ok;
    }

    let memory = |sig: &str, what: &str, err: &mut dyn Write| {
        if let Some(perm) = job.perm.filter(|_| agent.is_some())
            && let Err(e) = append_agent_memory(
                tree,
                slug,
                perm,
                sig,
                what,
                settings.memory_lines,
                (deps.now)(),
            )
        {
            report(err, &tree.agent_memory_path(slug).unwrap_or_default(), &e);
        }
    };

    // "Nothing worth proposing" is a successful run: stamped. The stamp is
    // followed by `return 0`, so its failure is not the subshell's status.
    if text.split('\n').any(|l| l == "NONE") {
        log(
            out,
            &format!("job '{slug}': planner proposed nothing worth queueing"),
        );
        memory("no", "nothing", err);
        let _ = stamp(ctx, slug, deps, err);
        return DispatchStatus::Ok;
    }

    // The cap counts stubs written, not parsed; a cap `[` cannot read caps
    // nothing.
    let limit = cap(max);
    let (mut written, mut skipped) = (0i64, 0i64);
    let mut names: Vec<String> = Vec::new();
    for stub in split(&text).values() {
        if limit.is_some_and(|c| written >= c) {
            skipped += 1;
            continue;
        }
        if write_stub(
            tree,
            stub.trim_end_matches('\n'),
            slug,
            None,
            "ai-scheduled: ",
            out,
        ) {
            written += 1;
            let s = stub_slug_flat(stub);
            names.push(if s.is_empty() {
                "unnamed".to_owned()
            } else {
                s
            });
        } else {
            skipped += 1;
        }
    }
    log(
        out,
        &format!(
            "job '{slug}': planner wrote {written} suggestion(s), {skipped} skipped (cap {max})"
        ),
    );
    if written > 0 {
        deps.notifier.normal(
            &format!("ai-scheduled [{runner}]: Planner"),
            &format!("{written} ranked follow-up(s) in suggestions/ (from '{slug}')."),
        );
        memory("yes", &format!("stubs={}", names.join(",")), err);
    } else {
        memory("no", "nothing", err);
    }

    stamp(ctx, slug, deps, err)
}
