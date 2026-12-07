//! The monitor kind: `cooldown_active` and `dispatch_monitor`
//! (ai-scheduled l.184–200, 538–729).
//!
//! One headless call performs the watch and answers in fenced blocks: the
//! snapshot is saved for the next run's diff, and on a signal a dated
//! report goes to `<brain_root>/personal/journal/` and a suggestion stub
//! to `suggestions/`. Silent when nothing changed. An agent routine also
//! gets its permission contract, its memory and its operator routes, and
//! appends one memory line per conclusive run.
//!
//! A run that did not happen (cooldown, auth failure, 124, empty answer,
//! failed send, dry run) stamps nothing. bash runs this inside
//! `( dispatch_monitor … ) || log`, so errexit is off for the whole body: a
//! failed write prints a line on `err` and the run carries on. Only the
//! subshell's last command, the stamp, decides its status.
//!
//! The texts are generated from `ai-scheduled`'s source, not retyped: each
//! double-quoted assignment of `dispatch_monitor` (`prev`, `nostub`, the
//! three `stub_spec`, `prompt`, `snap_note`) was split at its `$name`
//! expansions. None holds a `\`, a backtick or a `"`.
//! `tests/scheduled_monitor.rs` derives them from the reference again
//! and compares.

pub use super::DispatchStatus;
use super::agent::{
    agent_memory_block, append_agent_memory, operator_routes_spec, permission_block,
    routes_from_job,
};
use super::routes::deliver_operator_routes;
use super::template::job_body;
use super::{
    Answer, JobsArgs, JobsDeps, ResolvedJob, Settings, agent_call, cat, concat, cooldown_active,
    is_space, log, report, show_prompt, stamp,
};
use crate::ctx::Ctx;
use crate::job::Permission;
use crate::suggest::{stub_slug, write_stub};
use std::io::Write;
use std::time::SystemTime;

/// `prev` before a first run: no snapshot file yet.
pub const NO_PREV: &str = r#"(none — this is the first run of this monitor)"#;
/// `nostub`: the end of the stub item when no stub may be emitted.
pub const NOSTUB: &str = r#"DO NOT output a ===SUGGESTION=== block under any circumstances. Emit only the snapshot, the signal, and (on a signal) the report."#;
/// `stub_spec` for a `read` agent, before `$nostub`.
pub const STUB_READ: &str = r#"This routine runs at permission level 'read', so "#;
/// `stub_spec` for a job with no `## Project`, before `$nostub`.
pub const STUB_NO_PROJECT: &str = r#"This job declares no ## Project, so "#;
/// `stub_spec` for a job with a project, around `$project` (four times)
/// and `$slug`.
pub const STUB_PROJECT: [&str; 6] = [
    r#"If (and only if) signal is yes, ALSO output exactly one suggestion stub, fenced EXACTLY as below, for follow-up work in project '"#,
    r#"'. Choose kind: 'same-project' for further work in '"#,
    r#"', 'mirror' for a code change to propagate elsewhere, or 'content' for writing work.

===SUGGESTION===
slug: <kebab-case-unique-slug>
project: "#,
    r#"
kind: <same-project|mirror|content>
---
# <Title>

## Project
"#,
    r#"

## Origin
Raised by the '"#,
    r#"' monitor on a scheduled run (signal detected).

<body: what to do, plus acceptance criteria>
===END==="#,
];
/// `prompt`, around `$perm_block`, `$stub_spec`, `$routes_spec`, `$body`,
/// `$prev` and `$mem_block`.
pub const PROMPT: [&str; 7] = [
    r#"MONITOR MODE: You are an agentic watcher. Perform the watch described below SYNCHRONOUSLY: use whatever tools you need and BLOCK on their results. This is a single headless run with NO event loop — never park on an asynchronous event, a scheduled wakeup or a notification, because none of them will ever fire and the run will simply be killed. Do all the work in this one pass."#,
    r#"

Compare your findings against the PREVIOUS SNAPSHOT at the end of this prompt. A 'signal' means something changed that is genuinely worth the user's attention, as this watch itself defines a signal. Routine, unchanged or cosmetic differences are NOT a signal: stay silent.

Output ONLY the machine-parseable structure below. No preamble, no closing remark.

1. ALWAYS a snapshot block capturing the CURRENT state, saved verbatim as the snapshot for next time:
===SNAPSHOT===
<current state — concise, factual, comparable across runs>
===END===

2. ALWAYS a signal block — the single word yes or no:
===SIGNAL===
<yes|no>
===END===

3. If signal is yes, a report block (the Markdown body of a dated note):
===REPORT===
# <short title>

<what changed against the previous snapshot, why it matters, and any recommended action>
===END===

4. "#,
    r#"

If signal is no: output the snapshot and signal blocks ONLY. No report, no suggestion."#,
    r#"

--- WATCH INSTRUCTIONS (the job body) ---
"#,
    r#"

--- PREVIOUS SNAPSHOT (what you reported last time) ---
"#,
    r#""#,
    r#""#,
];
/// `snap_note` when a snapshot came back.
pub const SNAP_REFRESHED: &str = r#"snapshot refreshed"#;

/// `printf '%s' "$text" | extract_block <start>` (lib.sh) inside `$(…)`:
/// the lines after the first line equal to `start`, up to the first line
/// starting `===END===` (or the end); a later `start` line inside the block
/// is skipped. Trailing newlines removed.
pub fn extract_block(text: &str, start: &str) -> String {
    let mut out = String::new();
    let mut inblk = false;
    let body = text.strip_suffix('\n').unwrap_or(text);
    if !text.is_empty() {
        for line in body.split('\n') {
            if line == start {
                inblk = true;
                continue;
            }
            if inblk && line.starts_with("===END===") {
                break;
            }
            if inblk {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out.truncate(out.trim_end_matches('\n').len());
    out
}

/// `stub_spec` (l.564–592).
fn stub_spec(job: &ResolvedJob) -> String {
    if job.agent.is_some() && job.perm == Some(Permission::Read) {
        return format!("{STUB_READ}{NOSTUB}");
    }
    match job.project.as_deref() {
        Some(p) => {
            let slots = [p, p, p, p, job.slug.as_str()];
            let mut out = String::new();
            for (i, piece) in STUB_PROJECT.iter().enumerate() {
                out.push_str(piece);
                if let Some(s) = slots.get(i) {
                    out.push_str(s);
                }
            }
            out
        }
        None => format!("{STUB_NO_PROJECT}{NOSTUB}"),
    }
}

/// The monitor prompt (l.600–637) from its interpolated parts, in order:
/// the permission block, the stub spec, the routes spec, the job body, the
/// previous snapshot and the memory block.
pub fn monitor_prompt(parts: [&str; 6]) -> String {
    let mut out = String::new();
    for (i, piece) in PROMPT.iter().enumerate() {
        out.push_str(piece);
        if let Some(s) = parts.get(i) {
            out.push_str(s);
        }
    }
    out
}

/// `dispatch_monitor` (l.541–729).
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
    if cooldown_active(ctx, runner, SystemTime::from((deps.now)())) {
        log(
            out,
            &format!(
                "job '{slug}': skipped, runner '{runner}' is in auth cooldown — retries once it lapses"
            ),
        );
        return DispatchStatus::Ok;
    }

    let state = ctx.tree.sched_state();
    let snapfile = concat(&state, &format!("{slug}.snapshot.md"));
    let prev = if snapfile.is_file() {
        cat(&snapfile, err)
    } else {
        NO_PREV.to_owned()
    };
    // bash reads the job file again here; an unreadable one gives nothing.
    let content = std::fs::read(&job.path).unwrap_or_default();
    let body_bytes = job_body(&content);
    let body = String::from_utf8_lossy(&body_bytes);
    let body = body.trim_end_matches('\n');

    if job.agent.is_some() && job.perm == Some(Permission::Read) {
        log(
            out,
            &format!("job '{slug}': permission 'read' — suggestion stub suppressed"),
        );
    }
    let stub_spec = stub_spec(job);
    let agent = job.agent.as_deref();
    let perm_block = permission_block(agent, job.perm);
    let mem_block = agent_memory_block(&ctx.tree, slug, agent, settings.memory_lines);
    let routes = routes_from_job(&content);
    let routes_spec = operator_routes_spec(agent, job.perm, &routes, settings);
    let prompt = monitor_prompt([
        &perm_block,
        &stub_spec,
        &routes_spec,
        body,
        &prev,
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
                "job '{slug}': WOULD run a monitor call as runner '{runner}' (model '{model}', timeout {}m)",
                settings.timeout_min_raw
            ),
        );
        if args.show_prompt {
            show_prompt(out, slug, &prompt);
        }
        return DispatchStatus::Ok;
    }

    let (rc, text) = match agent_call(ctx, settings, job, prompt, deps, "Monitor", out, err) {
        Answer::Done(status) => return status,
        Answer::Text { rc, text } => (rc, text),
    };

    if rc == 124 || text.is_empty() {
        let why = if rc == 124 {
            format!("monitor timed out after {}m", settings.timeout_min_raw)
        } else {
            format!("monitor returned nothing (exit {rc})")
        };
        log(
            out,
            &format!("job '{slug}': {why} — inconclusive, deferred (no state write)"),
        );
        return DispatchStatus::Ok;
    }

    // Operator routes before the snapshot: a failed send makes the run
    // inconclusive, so nothing below may record it. Agent routines only.
    let mut outcome: Vec<String> = Vec::new();
    if let (Some(agent), Some(perm)) = (agent, job.perm) {
        match deliver_operator_routes(
            ctx,
            settings,
            slug,
            agent,
            perm,
            &routes,
            text.as_bytes(),
            deps,
            out,
            err,
        ) {
            Err(()) => return DispatchStatus::Ok,
            Ok(Some(o)) => outcome.push(o),
            Ok(None) => {}
        }
    }

    // The snapshot is refreshed on every conclusive run, signal or not.
    let snapshot = extract_block(&text, "===SNAPSHOT===");
    let snap_note = if snapshot.is_empty() {
        log(
            out,
            &format!(
                "job '{slug}': no ===SNAPSHOT=== block returned — keeping the previous snapshot"
            ),
        );
        "previous snapshot kept (none returned)"
    } else {
        if let Err(e) = std::fs::create_dir_all(&state) {
            report(err, &state, &e);
        }
        if let Err(e) = std::fs::write(&snapfile, format!("{snapshot}\n")) {
            report(err, &snapfile, &e);
        }
        SNAP_REFRESHED
    };

    let signal: String = extract_block(&text, "===SIGNAL===")
        .bytes()
        .filter(|&b| !is_space(b))
        .map(|b| b.to_ascii_lowercase() as char)
        .collect();
    let yes = signal == "yes";

    if yes {
        let report_text = extract_block(&text, "===REPORT===");
        let mut report_path = None;
        if report_text.is_empty() {
            log(
                out,
                &format!("job '{slug}': SIGNAL but no ===REPORT=== block returned"),
            );
        } else {
            let journal = concat(&settings.brain_root, "personal/journal");
            if let Err(e) = std::fs::create_dir_all(&journal) {
                report(err, &journal, &e);
            }
            let name = format!("monitor-{slug}-{}.md", (deps.now)().format("%Y-%m-%d"));
            let path = concat(&journal, &name);
            if let Err(e) = std::fs::write(&path, format!("{report_text}\n")) {
                report(err, &path, &e);
            }
            log(
                out,
                &format!("job '{slug}': SIGNAL — report → {}", path.display()),
            );
            outcome.push(format!("report={name}"));
            report_path = Some(path);
        }

        let stub = extract_block(&text, "===SUGGESTION===");
        if !stub.is_empty() && write_stub(&ctx.tree, &stub, slug, None, "ai-scheduled: ", out) {
            let s = stub_slug(&stub);
            let s = if s.is_empty() { "unnamed" } else { &s };
            outcome.push(format!("stub={s}"));
        }

        if let Some(p) = report_path {
            deps.notifier.normal(
                &format!("ai-scheduled [{runner}]: Monitor signal"),
                &format!("{slug}: {}", p.display()),
            );
        }
    } else {
        log(
            out,
            &format!("job '{slug}': no signal — {snap_note}, nothing else written"),
        );
    }

    // One memory line per conclusive run, at the point state is stamped.
    if let Some(perm) = job.perm.filter(|_| agent.is_some()) {
        let sigword = if yes { "yes" } else { "no" };
        if let Err(e) = append_agent_memory(
            &ctx.tree,
            slug,
            perm,
            sigword,
            &outcome.join(", "),
            settings.memory_lines,
            (deps.now)(),
        ) {
            let mem = ctx.tree.agent_memory_path(slug).unwrap_or_default();
            report(err, &mem, &e);
        }
    }

    // `stamp_job_run`: its status is the subshell's.
    stamp(ctx, slug, deps, err)
}
