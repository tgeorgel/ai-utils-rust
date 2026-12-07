//! The template kind: `job_body`, `render_template_task` and
//! `dispatch_template` (ai-scheduled l.149–182, 494–536).
//!
//! No agent call, so no cooldown gate: the job body, behind a `## Project`
//! and a `## Runner` written by the engine, is rendered into
//! `backlog-for-review/`, or, for a project whose `## Automation` is
//! `auto`, into the queue directly. That is the one place `scheduled/`
//! writes there (Global Constraints, "The review gate"). It runs with bash
//! `set -e` live: a failed mkdir, render or stamp ends the sweep.

use super::{JobsArgs, JobsDeps, ResolvedJob, log};
use crate::ctx::Ctx;
use crate::job::stamp_job_run;
use crate::taskfile::field_file;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// A line of bash `[[:space:]]` (C locale): space, `\t`, `\n`, `\v`, `\f`,
/// `\r`.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// The awk header test:
/// `^##[[:space:]]+(Kind|Schedule|Project|Model|Runner|Agent|Permission|Routes)([:[:space:]]|$)`.
fn is_header(line: &[u8]) -> bool {
    const NAMES: [&[u8]; 8] = [
        b"Kind",
        b"Schedule",
        b"Project",
        b"Model",
        b"Runner",
        b"Agent",
        b"Permission",
        b"Routes",
    ];
    let Some(rest) = line.strip_prefix(b"##") else {
        return false;
    };
    let spaces = rest.iter().take_while(|&&b| is_space(b)).count();
    if spaces == 0 {
        return false;
    }
    let name = &rest[spaces..];
    NAMES.iter().any(|n| {
        name.strip_prefix(*n)
            .is_some_and(|after| after.first().is_none_or(|&b| b == b':' || is_space(b)))
    })
}

/// `job_body`: the job file without its leading run of metadata headers
/// and blank lines. Case-sensitive (unlike `field`), so `## kind:` ends the
/// run. Every line printed ends in `\n`, as awk's `print` does.
pub fn job_body(c: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(c.len() + 1);
    let mut inmeta = true;
    // awk records: a final `\n` ends the last record, it does not start one.
    let body = c.strip_suffix(b"\n").unwrap_or(c);
    for line in body.split(|&b| b == b'\n') {
        if inmeta && (is_header(line) || line.iter().all(|&b| is_space(b))) {
            continue;
        }
        inmeta = false;
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out
}

/// `render_template_task`: `## Project` (when the job names one), then
/// `## Runner`, then the body.
fn render(job: &[u8], project: Option<&str>, runner: &str) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(p) = project {
        out.extend_from_slice(format!("## Project\n{p}\n\n").as_bytes());
    }
    out.extend_from_slice(format!("## Runner\n{runner}\n\n").as_bytes());
    out.extend_from_slice(&job_body(job));
    out
}

/// `<dir>/<name>`, concatenated as bash does (a name may hold `/`).
fn concat(dir: &Path, name: &str) -> PathBuf {
    let mut p = OsString::from(dir.as_os_str());
    p.push("/");
    p.push(name);
    PathBuf::from(p)
}

/// Where the task goes, and the route named in the log line.
fn target(ctx: &Ctx, project: Option<&str>) -> (PathBuf, &'static str) {
    let tree = &ctx.tree;
    if let Some(p) = project {
        let file = concat(&tree.projects(), &format!("{p}.md"));
        if file.is_file() && field_file(&file, "Automation").eq_ignore_ascii_case("auto") {
            return (
                tree.inbox(),
                "inbox (## Automation: auto — review gate bypassed)",
            );
        }
    }
    (
        tree.backlog_review(),
        "backlog-for-review (human review gate)",
    )
}

/// `dispatch_template`. `content` is the job file as read for the sweep.
/// `Err` is a `set -e` stop: the failing path and its error.
pub(super) fn dispatch(
    ctx: &Ctx,
    args: &JobsArgs,
    deps: &JobsDeps,
    job: &ResolvedJob,
    content: &[u8],
    out: &mut dyn Write,
) -> Result<(), (PathBuf, io::Error)> {
    let origin = job
        .agent
        .as_ref()
        .map(|a| format!(" (agent '{a}')"))
        .unwrap_or_default();
    let (dir, route) = target(ctx, job.project.as_deref());
    let now = (deps.now)();
    let today = now.format("%Y-%m-%d");
    let mut file = concat(&dir, &format!("{today}_{}.md", job.slug));
    // An every:<N>h template dispatches more than once a day; a
    // minute-precise name keeps the earlier task.
    if file.exists() {
        let minute = (deps.now)().format("%H-%M");
        file = concat(&dir, &format!("{today}_{}-{minute}.md", job.slug));
    }
    let slug = &job.slug;
    if args.dry_run {
        log(
            out,
            &format!(
                "job '{slug}'{origin}: WOULD render → {route}: {}",
                file.display()
            ),
        );
        return Ok(());
    }
    std::fs::create_dir_all(&dir).map_err(|e| (dir.clone(), e))?;
    std::fs::write(&file, render(content, job.project.as_deref(), &job.runner))
        .map_err(|e| (file.clone(), e))?;
    log(
        out,
        &format!(
            "job '{slug}'{origin}: rendered → {route}: {}",
            file.display()
        ),
    );
    // `stamp_job_run`: its mkdir, then its write, each a `set -e` stop.
    let state = ctx.tree.sched_state();
    std::fs::create_dir_all(&state).map_err(|e| (state.clone(), e))?;
    stamp_job_run(&ctx.tree, slug, (deps.now)())
        .map_err(|e| (concat(&state, &format!("{slug}.run")), e))
}
