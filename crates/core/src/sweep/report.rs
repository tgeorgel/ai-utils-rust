//! `report_blocked_chains` (`ai-task` l.1449-1516): why inbox tasks cannot
//! run. The classification is `queue::blocked_inbox_tasks`, the one
//! classifier the dashboard also reads; this adds the runner partition.

use super::{read_lossy, task_name};
use crate::ctx::Ctx;
use crate::notify::Notifier;
use crate::picker::Invocation;
use crate::queue::{DepLocation, blocked_inbox_tasks, inbox_by_age};
use crate::taskfile::runner_from_task;
use std::fmt::Write as _;
use std::io::{self, Write};

/// Which categories to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportMode {
    /// Every category, with critical notifications. The idle branch.
    Full,
    /// Dead and missing chains only, never a notification. After a claim.
    DeadOnly,
}

const TITLE_SUFFIX: &str = "Tasks Permanently Blocked";

/// Prints the blocked chains of the inbox. `DeadOnly` never notifies, even
/// when handed a notifier: a dead chain is still dead on the next sweep, and
/// an alert repeated every cron interval gets muted.
pub fn report_blocked_chains(
    ctx: &Ctx,
    inv: &Invocation,
    mode: ReportMode,
    notifier: Option<&dyn Notifier>,
    out: &mut dyn Write,
) -> io::Result<()> {
    let (mut dead, mut missing, mut waiting) = (String::new(), String::new(), String::new());
    for b in blocked_inbox_tasks(&ctx.tree) {
        let f = ctx.tree.inbox().join(format!("{}.md", b.task));
        if !f.is_file() || !inv.matches(ctx, &read_lossy(&f)) {
            continue;
        }
        let (task, dep) = (&b.task, &b.dep);
        let _ = match b.loc {
            DepLocation::Review => {
                write!(dead, "\n  - {task} → dep '{dep}' is in review/ (failed)")
            }
            DepLocation::Missing => write!(
                missing,
                "\n  - {task} → dep '{dep}' is not in inbox/, run/, done/, or review/"
            ),
            loc => write!(waiting, "\n  - {task} → dep '{dep}' ({})", loc.as_str()),
        };
    }

    let dead_block = |out: &mut dyn Write| -> io::Result<()> {
        writeln!(
            out,
            "Dead dependency chains (dependency failed to review/):{dead}"
        )?;
        writeln!(
            out,
            "Clear one with: ai-task --unblock <parent-slug> (after fixing the parent)."
        )
    };

    if mode == ReportMode::DeadOnly {
        if !dead.is_empty() {
            dead_block(out)?;
        }
        if !missing.is_empty() {
            writeln!(
                out,
                "Missing dependencies (slug was never created):{missing}"
            )?;
        }
        return Ok(());
    }

    let mut other = String::new();
    if inv.runner.is_some() {
        let default = ctx.cfg.default_runner();
        for f in inbox_by_age(&ctx.tree) {
            if !f.is_file() {
                continue;
            }
            let c = read_lossy(&f);
            if inv.matches(ctx, &c) {
                continue;
            }
            let r = runner_from_task(&c, default.as_deref());
            let _ = write!(
                other,
                "\n  - {} → runner '{}'",
                task_name(&f),
                r.as_deref().unwrap_or("unresolved")
            );
        }
    }

    let title = format!(
        "ai-task [{}]: {TITLE_SUFFIX}",
        inv.runner.unwrap_or("automatic")
    );
    let notify = |body: &str| {
        if let Some(n) = notifier {
            n.critical(&title, body);
        }
    };
    if !other.is_empty() {
        writeln!(out, "Belongs to another runner (left untouched):{other}")?;
    }
    if !dead.is_empty() {
        dead_block(out)?;
        notify("One or more inbox tasks depend on a task that failed to review/.");
    }
    if !missing.is_empty() {
        writeln!(
            out,
            "Missing dependencies (slug was never created):{missing}"
        )?;
        notify("One or more inbox tasks depend on a task that does not exist.");
    }
    if !waiting.is_empty() {
        writeln!(out, "Waiting on other queued tasks:{waiting}")?;
    }
    if dead.is_empty() && missing.is_empty() && !waiting.is_empty() {
        writeln!(
            out,
            "No runnable root: every task waits on another still-queued task (possible cycle)."
        )?;
        notify("Inbox has no runnable root (possible dependency cycle).");
    }
    Ok(())
}
