//! Eligibility and selection: the launcher's picker (`ai-task` l.157-180,
//! 1287-1380). Decides which inbox task may be claimed next.

use crate::ctx::Ctx;
use crate::providers::load_provider;
use crate::queue::{dep_satisfied, inbox_by_age};
use crate::taskfile::{awaiting_eval_from_task, runner_from_task};
use crate::worktree::worktree_blocker;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

/// Which tmux sessions are alive.
pub trait Sessions {
    fn is_live(&self, session: &str) -> bool;
}

/// `tmux has-session -t <name>`, bare. tmux prefix-matches the name; that
/// is a known bash bug kept on purpose. False when tmux is missing.
pub struct TmuxSessions;

impl Sessions for TmuxSessions {
    fn is_live(&self, session: &str) -> bool {
        Command::new("tmux")
            .args(["has-session", "-t", session])
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

/// `session_name`: `printf 'ai-<runner>-<task>' | tr -c 'A-Za-z0-9_-' '-' |
/// cut -c1-50`, on bytes (so a multi-byte character yields several dashes).
pub fn session_name(runner: &str, task_name: &str) -> String {
    format!("ai-{runner}-{task_name}")
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                b as char
            } else {
                '-'
            }
        })
        .take(50)
        .collect()
}

fn normalise(r: &str) -> Option<String> {
    let r: String = r
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '\x0b')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    (!r.is_empty()).then_some(r)
}

/// `resolve_runner`: an explicit flag wins, else the readable task's own
/// runner (itself defaulting to `default_runner`), else `default_runner`.
pub fn resolve_runner(ctx: &Ctx, runner_flag: Option<&str>, task: Option<&Path>) -> Option<String> {
    let default = ctx.cfg.default_runner();
    let raw = match (runner_flag.filter(|f| !f.is_empty()), task) {
        (Some(f), _) => f.to_owned(),
        (None, Some(t)) if fs::File::open(t).is_ok() => {
            let c = fs::read(t).map(|b| String::from_utf8_lossy(&b).into_owned());
            c.ok()
                .and_then(|c| runner_from_task(&c, default.as_deref()))
                .unwrap_or_default()
        }
        _ => default.unwrap_or_default(),
    };
    normalise(&raw)
}

/// True unless the runner's cooldown marker is a file younger than
/// `auth_cooldown_min`. A marker dated in the future is active.
fn cooldown_clear(ctx: &Ctx, runner: &str, now: SystemTime) -> Option<bool> {
    let marker = ctx.tree.cooldown_path(runner)?;
    let Ok(md) = fs::metadata(&marker) else {
        return Some(true);
    };
    if !md.is_file() {
        return Some(true);
    }
    let Ok(mtime) = md.modified() else {
        return Some(true);
    };
    let window = Duration::from_secs(ctx.cfg.auth_cooldown_min().saturating_mul(60));
    Some(match now.duration_since(mtime) {
        Ok(age) => age >= window,
        Err(_) => false,
    })
}

/// `runner_available`: no marker (or one older than the cooldown) means yes.
/// An unusable runner name is unavailable.
pub fn runner_available(ctx: &Ctx, runner: &str, now: SystemTime) -> bool {
    cooldown_clear(ctx, runner, now).unwrap_or(false)
}

/// `grader_available`: a task awaiting a verdict is claimable only while its
/// grader (`eval_runner`, else the task's runner) is out of cooldown.
pub fn grader_available(ctx: &Ctx, content: &str, now: SystemTime) -> bool {
    if awaiting_eval_from_task(content).is_empty() {
        return true;
    }
    let default = ctx.cfg.default_runner();
    let Some(r) = runner_from_task(content, default.as_deref()) else {
        return true;
    };
    let g = ctx.cfg.eval_runner().unwrap_or(r);
    cooldown_clear(ctx, &g, now).unwrap_or(true)
}

/// The providers directory: same resolution as `load_provider`, but `$HOME`
/// comes from `Ctx::home`.
pub fn providers_dir(ctx: &Ctx) -> PathBuf {
    ctx.providers_dir.clone().unwrap_or_else(|| {
        match ctx.cfg.get("providers_dir").filter(|v| !v.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => ctx.home.join(".config/ai-utils/providers"),
        }
    })
}

/// The invocation's normalised `--runner` filter.
pub struct Invocation<'a> {
    pub runner: Option<&'a str>,
}

impl Invocation<'_> {
    /// `runner_matches`: no filter matches everything.
    pub fn matches(&self, ctx: &Ctx, content: &str) -> bool {
        let Some(want) = self.runner else {
            return true;
        };
        let default = ctx.cfg.default_runner();
        runner_from_task(content, default.as_deref()).as_deref() == Some(want)
    }
}

/// `select_candidate`: the oldest inbox task that may be claimed now, checked
/// in bash order. `precond_dir` holds one marker per task still waiting on a
/// precondition.
pub fn select_candidate(
    ctx: &Ctx,
    inv: &Invocation,
    precond_dir: &Path,
    sessions: &dyn Sessions,
    now: SystemTime,
    err: &mut dyn Write,
) -> Option<PathBuf> {
    let default = ctx.cfg.default_runner();
    let providers_dir = providers_dir(ctx);
    for f in inbox_by_age(&ctx.tree) {
        if !f.is_file() {
            continue;
        }
        let content = fs::read(&f)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned());
        let c = content.as_deref().unwrap_or("");
        if !dep_satisfied(&ctx.tree, c) {
            continue;
        }
        if inv.runner.is_some() && (content.is_none() || !inv.matches(ctx, c)) {
            continue;
        }
        let Some(r) = content
            .as_deref()
            .and_then(|c| runner_from_task(c, default.as_deref()))
        else {
            let _ = writeln!(
                err,
                "No runner for '{}': set ## Runner or default_runner.",
                f.display()
            );
            continue;
        };
        if let Err(e) = load_provider(&r, Some(&providers_dir), &ctx.cfg) {
            let _ = writeln!(err, "{e}");
            continue;
        }
        if !runner_available(ctx, &r, now) || !grader_available(ctx, c, now) {
            continue;
        }
        let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned());
        let name = stem.unwrap_or_default();
        if precond_dir.join(&name).exists() {
            continue;
        }
        if worktree_blocker(&ctx.tree, &f, &ctx.home).is_some() {
            continue;
        }
        if sessions.is_live(&session_name(&r, &name)) {
            continue;
        }
        return Some(f);
    }
    None
}
