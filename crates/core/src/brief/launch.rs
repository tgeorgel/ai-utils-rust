//! The launcher (`ai-brief` with no `--run`, l.881–967) and the fan-out
//! (`ai-briefs`).
//!
//! The launcher checks the decomposing runner, picks the brief (the named
//! one, else the oldest in `briefs/`), claims it by moving it into `run/`
//! and hands it to an injected [`BriefSpawner`] (production, in 1c: a
//! detached tmux session running `ai-brief --run`). The fan-out launches
//! every `briefs/*.md` in turn; one failed launch does not stop the others.

use super::stamp::{resolve_invocation_runner, resolve_stamp_runner};
use crate::ctx::Ctx;
use crate::picker::{Sessions, providers_dir, runner_available};
use crate::providers::load_provider;
use crate::queue::{md_by_age, task_stem};
use crate::run::{io_text, mv};
use crate::tree::Tree;
use chrono::NaiveDateTime;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What the spawner starts: `ai-brief --run <brief_file> --runner <runner>`
/// in session `session`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefLaunch {
    /// The brief, in `run/` (or where it already was in `run/`).
    pub brief_file: PathBuf,
    /// The decomposing (invocation) runner.
    pub runner: String,
    pub session: String,
}

/// Starts the decomposition of a claimed brief (production: 1c).
pub trait BriefSpawner {
    fn spawn(&self, l: &BriefLaunch) -> io::Result<()>;

    /// Checked by the fan-out after the empty-glob return and before the
    /// loop (bash's `BRIEF_BIN` check). On `Err(status)` the spawner has
    /// printed its own message and the fan-out stops with that status.
    fn ready(&self, _err: &mut dyn Write) -> Result<(), u8> {
        Ok(())
    }

    /// The lines printed once a launch started. `name` is the brief's stem
    /// as raw bytes. The default is bash's four lines.
    fn announce(
        &self,
        l: &BriefLaunch,
        name: &OsStr,
        stamp: &str,
        tree: &Tree,
        out: &mut dyn Write,
    ) {
        let s = &l.session;
        let mut head = b"Decomposing '".to_vec();
        head.extend_from_slice(name.as_bytes());
        head.extend_from_slice(
            format!("' in tmux session '{s}' (runner: {}).\n", l.runner).as_bytes(),
        );
        let _ = out.write_all(&head);
        let _ = writeln!(out, "Tasks will be stamped: ## Runner {stamp}");
        let _ = writeln!(out, "Monitor : tmux attach -t {s}");
        let _ = writeln!(
            out,
            "Result  : {review}/ (review it, then move what you want into {gate}/)",
            gate = tree.inbox().display(),
            review = tree.backlog_review().display(),
        );
    }

    /// The fan-out summary's session hint.
    fn list_hint(&self, out: &mut dyn Write) {
        let _ = writeln!(out, "List sessions : tmux ls");
    }
}

/// A named brief: the absolute path the launcher works on, and the text
/// the user typed (echoed in `Brief file not found`).
#[derive(Debug, Clone, Copy)]
pub struct BriefArg<'a> {
    pub path: &'a Path,
    pub as_typed: &'a OsStr,
}

/// What the launcher talks to besides the tree.
pub struct LaunchDeps<'a> {
    /// Asked with `=<session>`: tmux's exact-match form.
    pub sessions: &'a dyn Sessions,
    pub spawner: &'a dyn BriefSpawner,
    /// The cooldown check's clock (`find -mmin`).
    pub now: fn() -> (SystemTime, NaiveDateTime),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    Started(BriefLaunch),
    /// The runner is in auth cooldown and no brief was named.
    CooldownSkip,
    NoRunner,
    /// `load_provider`'s message.
    ProviderLoad(String),
    /// The named brief is not a regular file.
    NotFound,
    /// No brief named and none in `briefs/`.
    NoBrief,
    SessionLive,
    /// A `set -e` stop (the move into `run/`, the spawn, a `mkdir`).
    Aborted {
        message: String,
        status: u8,
    },
}

/// The process exit status of a launch.
pub fn exit_code(o: &LaunchOutcome) -> u8 {
    match o {
        LaunchOutcome::Started(_) | LaunchOutcome::CooldownSkip => 0,
        LaunchOutcome::Aborted { status, .. } => *status,
        _ => 1,
    }
}

/// `ai-brief-<runner>-<name>`, every byte outside `[A-Za-z0-9_-]` turned
/// into `-` (`tr -c`, so a multi-byte character gives several), then cut to
/// 50 bytes (`cut -c1-50`).
pub fn session_name(runner: &str, brief_name: &str) -> String {
    session_name_bytes(runner, brief_name.as_bytes())
}

fn session_name_bytes(runner: &str, name: &[u8]) -> String {
    format!("ai-brief-{runner}-")
        .as_bytes()
        .iter()
        .chain(name)
        .map(|&b| {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                b as char
            } else {
                '-'
            }
        })
        .take(50)
        .collect()
}

/// `ai-brief: <message>` on `err`: bash's `set -e` stops here (bash prints
/// the failing tool's own message: a recorded departure).
fn abort(err: &mut dyn Write, message: String) -> LaunchOutcome {
    let _ = writeln!(err, "ai-brief: {message}");
    LaunchOutcome::Aborted { message, status: 1 }
}

/// `echo "<head><path><tail>"`, the path written as raw bytes.
fn line(w: &mut dyn Write, head: &str, path: &Path, tail: &str) {
    let mut b = head.as_bytes().to_vec();
    b.extend_from_slice(path.as_os_str().as_bytes());
    b.extend_from_slice(tail.as_bytes());
    b.push(b'\n');
    let _ = w.write_all(&b);
}

fn usage(out: &mut dyn Write) {
    let _ = writeln!(out, "Usage:");
    let _ = writeln!(
        out,
        "  ai-brief [--runner NAME] [brief.md]  Decompose a brief (oldest in briefs/ if omitted)"
    );
    let _ = writeln!(
        out,
        "  ai-brief --run FILE [--runner NAME]  Internal mode used by tmux; do not call directly"
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Output goes to backlog-for-review/ for human review. Never to inbox/."
    );
}

/// `dirname "$(realpath f)" == realpath run/`. Unresolvable paths compare
/// as bash's empty strings do.
fn already_in_run(f: &Path, run: &Path) -> bool {
    let parent = fs::canonicalize(f)
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    parent == fs::canonicalize(run).ok()
}

/// `mkdir -p DIR`: on failure, GNU `mkdir`'s line on `err`, and that line.
fn mkdir_p(d: &Path, err: &mut dyn Write) -> Result<(), String> {
    fs::create_dir_all(d).map_err(|e| {
        let message = format!(
            "mkdir: cannot create directory '{}': {}",
            d.display(),
            io_text(&e)
        );
        let _ = writeln!(err, "{message}");
        message
    })
}

/// The brief's own directory entry is `run/<name>`: its parent directory
/// (symlinks resolved, the entry itself not) is `run/`.
fn same_entry(f: &Path, run: &Path) -> bool {
    f.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .and_then(|p| fs::canonicalize(p).ok())
        .is_some_and(|p| fs::canonicalize(run).is_ok_and(|r| p == r))
}

/// One `ai-brief [--runner NAME] [brief.md]`. `brief`: the named brief
/// (an empty path means absent): `path` is absolute, core resolves no cwd,
/// and `as_typed` is echoed in `Brief file not found`, as bash does.
pub fn launch(
    ctx: &Ctx,
    runner_flag: Option<&str>,
    brief: Option<BriefArg<'_>>,
    deps: &LaunchDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> LaunchOutcome {
    let tree = &ctx.tree;
    let Some(runner) = resolve_invocation_runner(ctx, runner_flag) else {
        // bash names `$SCRIPT_DIR/config`: the providers directory's parent.
        let dir = providers_dir(ctx);
        let base = dir.parent().unwrap_or(Path::new(""));
        line(
            err,
            "No runner: pass --runner NAME or set default_runner in ",
            base,
            "/config",
        );
        return LaunchOutcome::NoRunner;
    };
    // Before the brief moves: a typo'd runner must not strand it in run/.
    if let Err(e) = load_provider(
        &runner,
        Some(&providers_dir(ctx)),
        &ctx.cfg,
        ctx.cli_path.as_deref(),
    ) {
        let _ = writeln!(err, "{e}");
        return LaunchOutcome::ProviderLoad(e.to_string());
    }

    // A named brief bypasses the cooldown: a manual run right after
    // re-authenticating.
    let brief = brief.filter(|b| !b.path.as_os_str().is_empty());
    if brief.is_none() && !runner_available(ctx, &runner, (deps.now)().0) {
        let _ = writeln!(
            out,
            "Auth cooldown active for runner '{runner}' (last failure < {}m ago). Skipping.",
            ctx.cfg.auth_cooldown_min()
        );
        line(
            out,
            "Re-authenticate, then run a brief manually or: rm ",
            &tree.cooldown_path(&runner).unwrap_or_default(),
            "",
        );
        return LaunchOutcome::CooldownSkip;
    }

    // `mkdir -p` tries every directory, then fails.
    let mut failed = None;
    for d in [
        tree.briefs(),
        tree.briefs_done(),
        tree.run(),
        tree.backlog_review(),
    ] {
        if let Err(message) = mkdir_p(&d, err) {
            failed.get_or_insert(message);
        }
    }
    if let Some(message) = failed {
        return LaunchOutcome::Aborted { message, status: 1 };
    }

    let brief_file = match brief {
        Some(b) => {
            if !b.path.is_file() {
                line(err, "Brief file not found: ", Path::new(b.as_typed), "");
                return LaunchOutcome::NotFound;
            }
            b.path.to_path_buf()
        }
        None => match md_by_age(&tree.briefs()).into_iter().next() {
            Some(p) => p,
            None => {
                usage(out);
                let _ = writeln!(out);
                line(out, "No .md brief file found in ", &tree.briefs(), "");
                return LaunchOutcome::NoBrief;
            }
        },
    };
    let name = task_stem(&brief_file);
    // Named in the output only: the routing is visible before the run ends.
    let stamp = resolve_stamp_runner(ctx, &brief_file, runner_flag).unwrap_or(runner.clone());
    let session = session_name_bytes(&runner, name.as_bytes());

    if deps.sessions.is_live(&format!("={session}")) {
        let _ = writeln!(
            out,
            "Session '{session}' already running. Attach: tmux attach -t {session}"
        );
        return LaunchOutcome::SessionLive;
    }

    // The claim: out of briefs/, so no second launcher takes it.
    let run = tree.run();
    let brief_file = if already_in_run(&brief_file, &run) {
        brief_file
    } else {
        // A symlink in run/ that points elsewhere: `mv` refuses to move an
        // entry onto itself.
        let dest = run.join(brief_file.file_name().unwrap_or_default());
        if same_entry(&brief_file, &run) {
            return abort(
                err,
                format!(
                    "'{}' and '{}' are the same file",
                    brief_file.display(),
                    dest.display()
                ),
            );
        }
        if let Err(e) = mv(&brief_file, &run) {
            return abort(err, format!("{}: {}", brief_file.display(), io_text(&e)));
        }
        run.join(brief_file.file_name().unwrap_or_default())
    };

    let l = BriefLaunch {
        brief_file,
        runner,
        session,
    };
    if let Err(e) = deps.spawner.spawn(&l) {
        return abort(
            err,
            format!("could not start session '{}': {}", l.session, io_text(&e)),
        );
    }
    deps.spawner.announce(&l, &name, &stamp, tree, out);
    LaunchOutcome::Started(l)
}

/// The glob `briefs/*.md` (nullglob): every entry kind, no leading dot,
/// byte order (the C locale's collation).
fn glob_md(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<_> = rd
        .filter_map(Result::ok)
        .map(|e| e.file_name())
        .filter(|n| {
            let b = n.as_bytes();
            b.ends_with(b".md") && !b.starts_with(b".")
        })
        .collect();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    names.into_iter().map(|n| dir.join(n)).collect()
}

/// `ai-briefs [--runner NAME]`: one launch per `briefs/*.md`, then a
/// summary. Silent with status 0 on an empty queue; 0 whenever the loop
/// runs, whatever failed.
pub fn launch_all(
    ctx: &Ctx,
    runner_flag: Option<&str>,
    deps: &LaunchDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let tree = &ctx.tree;
    let briefs = tree.briefs();
    if mkdir_p(&briefs, err).is_err() {
        return 1;
    }
    let list = glob_md(&briefs);
    if list.is_empty() {
        return 0;
    }
    if let Err(status) = deps.spawner.ready(err) {
        return status;
    }
    let (mut count, mut failed) = (0u32, 0u32);
    for f in &list {
        // `--runner=` (empty): bash's child dies on `${2:?}` before any
        // check of its own; the fan-out does no runner check either.
        let ok = if runner_flag == Some("") {
            let _ = writeln!(err, "ai-brief: 2: --runner requires a runner name");
            false
        } else {
            let arg = BriefArg {
                path: f,
                as_typed: f.as_os_str(),
            };
            exit_code(&launch(ctx, runner_flag, Some(arg), deps, out, err)) == 0
        };
        if ok {
            count += 1;
        } else {
            failed += 1;
            line(err, "Failed to launch: ", f, "");
        }
    }
    let _ = writeln!(out);
    if failed > 0 {
        let _ = writeln!(
            out,
            "{count} brief(s) launched in parallel, {failed} failed to launch."
        );
    } else {
        let _ = writeln!(out, "{count} brief(s) launched in parallel.");
    }
    deps.spawner.list_hint(out);
    line(out, "Review queue  : ", &tree.backlog_review(), "/");
    let _ = writeln!(
        out,
        "Review gate   : nothing runs until you move a task into {}/",
        tree.inbox().display()
    );
    0
}
