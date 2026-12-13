//! One launcher sweep (`ai-task` launcher mode, l.1274-1691): everything
//! before the agent runs. Preconditions, dry run, the atomic claim under
//! `.locks/inbox.lock`, the run state file, the blocked-chain reports, and
//! the hand-off of the claimed task to an injected [`Spawner`].
//!
//! The inbox lock covers select + move + state file only; it is released
//! before the report, the spawn and the output.

mod report;

pub use report::{ReportMode, report_blocked_chains};

use crate::ctx::Ctx;
use crate::locks::{LockError, lock_exclusive};
use crate::notify::Notifier;
use crate::picker::{
    Invocation, Sessions, providers_dir, resolve_runner, runner_available, select_candidate,
    session_name,
};
use crate::precondition::{precondition_check, refresh_preconditions};
use crate::providers::load_provider;
use crate::queue::{dep_satisfied, inbox_by_age, task_name};
use crate::taskfile::depends_on_from_task;
use crate::tree::Tree;
use chrono::NaiveDateTime;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// One invocation of the launcher.
#[derive(Debug, Clone, Copy, Default)]
pub struct SweepArgs<'a> {
    /// `--runner NAME`; empty means absent.
    pub runner_flag: Option<&'a str>,
    /// A named task file, absolute.
    pub task: Option<&'a Path>,
    /// The task argument as typed, for messages only (`None`: `task`).
    pub task_display: Option<&'a OsStr>,
    pub dry_run: bool,
}

/// A task moved into `run/`, ready to be started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimed {
    /// The task file, in `run/`.
    pub task_file: PathBuf,
    pub runner: String,
    pub session: String,
}

/// Starts the run of a claimed task (production: a detached tmux session).
pub trait Spawner {
    fn spawn(&self, claimed: &Claimed) -> io::Result<()>;

    /// The three lines printed once the run started. Bash's name tmux;
    /// a spawner that starts the run another way says so here.
    fn announce(&self, claimed: &Claimed, done_dir: &Path, out: &mut dyn Write) {
        let name = task_name(&claimed.task_file);
        let s = &claimed.session;
        let _ = writeln!(
            out,
            "Task '{name}' started in tmux session '{s}' (runner: {}).",
            claimed.runner
        );
        let _ = writeln!(out, "Monitor : tmux attach -t {s}");
        let _ = writeln!(out, "Result  : {}/*_{name}.md", done_dir.display());
    }
}

/// What the sweep talks to besides the tree.
pub struct SweepDeps<'a> {
    pub sessions: &'a dyn Sessions,
    pub notifier: &'a dyn Notifier,
    pub spawner: &'a dyn Spawner,
    /// Run after the dry run and before the claim (bash l.1556), with the
    /// sweep's `out` and `err`. Production passes
    /// [`crate::worktree::prune_isolated_worktrees`] itself.
    pub prune: &'a dyn Fn(&Ctx, &mut dyn Write, &mut dyn Write),
    pub now: fn() -> (SystemTime, NaiveDateTime),
    /// Inbox lock wait: 30 s in production.
    pub lock_wait: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SweepOutcome {
    Claimed(Claimed),
    /// Claimed (task in `run/`, state written) but the spawn failed.
    SpawnFailed(Claimed),
    CooldownSkip,
    LockBusy,
    DryRun {
        picked: Option<PathBuf>,
    },
    /// A named task whose dependency is not in `done/`.
    Blocked,
    /// A claimed task whose runner does not resolve.
    NoRunner,
    NothingEligible,
    EmptyInbox,
    /// bash claim statuses 4, 7, 8, 9, 10, and an invalid `--runner`.
    Refused,
    BadArgs,
}

/// The process exit status of a sweep.
pub fn exit_code(o: &SweepOutcome) -> u8 {
    match o {
        SweepOutcome::Claimed(_)
        | SweepOutcome::CooldownSkip
        | SweepOutcome::LockBusy
        | SweepOutcome::DryRun { picked: Some(_) } => 0,
        _ => 1,
    }
}

/// Content of a task file as bash tools see it (lossy, empty if unreadable).
pub(crate) fn read_lossy(path: &Path) -> String {
    fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// `run_state_path`: `run/<task>.state`.
pub fn run_state_path(tree: &Tree, task_name: &str) -> PathBuf {
    let mut p = tree.run().into_os_string();
    p.push(format!("/{task_name}.state"));
    PathBuf::from(p)
}

/// `write_run_state`: `run/<task>.state`, which says which runner owns an
/// in-flight task. Errors are ignored, like bash's `2>/dev/null || true`.
pub fn write_run_state(
    tree: &Tree,
    task_name: &str,
    runner: &str,
    session: &str,
    now: NaiveDateTime,
) {
    let body = format!(
        "task={task_name}\nrunner={runner}\nsession={session}\nstarted={}\n",
        now.format("%Y-%m-%d %H:%M:%S")
    );
    let _ = fs::write(run_state_path(tree, task_name), body);
}

/// The claim's move (`mv "$f" "$dest"`): a rename, so the file keeps its
/// bytes and mtime, or a copy across filesystems, as `mv` does. Fails when
/// `src` has vanished.
pub fn claim_move(src: &Path, dest: &Path) -> io::Result<()> {
    claim_move_via(src, dest, &|s: &Path, d: &Path| fs::rename(s, d))
}

/// [`claim_move`] with the rename injected (a test seam for EXDEV): a
/// rename failing with `CrossesDevices` falls back to [`copy_then_remove`].
pub fn claim_move_via(
    src: &Path,
    dest: &Path,
    rename: &dyn Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    match rename(src, dest) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => copy_then_remove(src, dest),
        r => r,
    }
}

/// `mv` across filesystems: copy (bytes and permissions), set the source's
/// mtime, fsync, then remove the source. Any failure removes the copy and
/// returns the error, leaving the source in place.
pub fn copy_then_remove(src: &Path, dest: &Path) -> io::Result<()> {
    let mtime = fs::metadata(src)?.modified()?;
    let finish = || -> io::Result<()> {
        fs::copy(src, dest)?;
        let f = fs::File::options().write(true).open(dest)?;
        f.set_modified(mtime)?;
        f.sync_all()?;
        fs::remove_file(src)
    };
    finish().inspect_err(|_| {
        let _ = fs::remove_file(dest);
    })
}

/// What happened under the inbox lock.
enum Claim {
    Ok(Claimed),
    Blocked(String),
    NoRunner(String),
    Refused,
    NothingEligible,
}

struct Claimer<'a> {
    ctx: &'a Ctx,
    flag: Option<&'a str>,
    inv: &'a Invocation<'a>,
    deps: &'a SweepDeps<'a>,
    now: (SystemTime, NaiveDateTime),
}

impl Claimer<'_> {
    fn moved(&self, src: &Path, dest: &Path, err: &mut dyn Write) -> bool {
        match claim_move(src, dest) {
            Ok(()) => true,
            Err(e) => {
                let _ = writeln!(
                    err,
                    "mv: cannot move '{}' to '{}': {e}",
                    src.display(),
                    dest.display()
                );
                false
            }
        }
    }

    fn finish(&self, dest: PathBuf, name: &str, runner: String) -> Claim {
        let session = session_name(&runner, name);
        write_run_state(&self.ctx.tree, name, &runner, &session, self.now.1);
        Claim::Ok(Claimed {
            task_file: dest,
            runner,
            session,
        })
    }

    /// `claim` with a task argument: run as asked, whatever the runner filter.
    /// `shown` is the argument as typed, for the messages that echo it.
    fn named(&self, f: &Path, shown: &str, err: &mut dyn Write) -> Claim {
        let ctx = self.ctx;
        if !f.is_file() {
            let _ = writeln!(err, "Task file not found: {shown}");
            return Claim::Refused;
        }
        let content = read_lossy(f);
        if !dep_satisfied(&ctx.tree, &content) {
            let dep = depends_on_from_task(&content).unwrap_or_default();
            let dep = dep.strip_suffix(".md").unwrap_or(&dep).to_owned();
            return Claim::Blocked(dep);
        }
        let name = task_name(f);
        let Some(runner) = resolve_runner(ctx, self.flag, Some(f)) else {
            return Claim::NoRunner(shown.to_owned());
        };
        if let Err(e) = load_provider(
            &runner,
            Some(&providers_dir(ctx)),
            &ctx.cfg,
            ctx.cli_path.as_deref(),
        ) {
            let _ = writeln!(err, "{e}");
            return Claim::Refused;
        }
        let session = session_name(&runner, &name);
        if self.deps.sessions.is_live(&session) {
            let _ = writeln!(
                err,
                "Session '{session}' already running. Attach: tmux attach -t {session}"
            );
            return Claim::Refused;
        }
        let parent = fs::canonicalize(f)
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let in_run = parent.is_some() && parent == fs::canonicalize(ctx.tree.run()).ok();
        let dest = if in_run {
            f.to_path_buf()
        } else {
            let dest = ctx.tree.run().join(f.file_name().unwrap_or_default());
            if !self.moved(f, &dest, err) {
                return Claim::Refused;
            }
            dest
        };
        self.finish(dest, &name, runner)
    }

    /// `claim` without a task argument: the picker's choice.
    fn selected(&self, precond_dir: &Path, err: &mut dyn Write) -> Claim {
        let ctx = self.ctx;
        let sessions = self.deps.sessions;
        let Some(f) = select_candidate(ctx, self.inv, precond_dir, sessions, self.now.0, err)
        else {
            return Claim::NothingEligible;
        };
        let Some(runner) = resolve_runner(ctx, self.flag, Some(&f)) else {
            return Claim::NoRunner(String::new());
        };
        let name = task_name(&f);
        let dest = ctx.tree.run().join(f.file_name().unwrap_or_default());
        if dest.exists() || !self.moved(&f, &dest, err) {
            return Claim::Refused;
        }
        self.finish(dest, &name, runner)
    }
}

/// One launcher invocation, in bash's order.
pub fn sweep(
    ctx: &Ctx,
    args: &SweepArgs,
    deps: &SweepDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> SweepOutcome {
    let tree = &ctx.tree;
    for d in [
        tree.inbox(),
        tree.run(),
        tree.done(),
        tree.review(),
        tree.locks(),
    ] {
        if let Err(e) = fs::create_dir_all(&d) {
            let _ = writeln!(err, "mkdir: cannot create directory '{}': {e}", d.display());
            return SweepOutcome::Refused;
        }
    }

    // The invocation runner, only with --runner. A named task without one
    // never loads default_runner.
    let flag = args.runner_flag.filter(|f| !f.is_empty());
    let inv_runner = match flag {
        None => None,
        Some(f) => {
            let Some(r) = resolve_runner(ctx, Some(f), None) else {
                return SweepOutcome::Refused;
            };
            if let Err(e) = load_provider(
                &r,
                Some(&providers_dir(ctx)),
                &ctx.cfg,
                ctx.cli_path.as_deref(),
            ) {
                let _ = writeln!(err, "{e}");
                return SweepOutcome::Refused;
            }
            Some(r)
        }
    };
    let inv = Invocation {
        runner: inv_runner.as_deref(),
    };
    let now = (deps.now)();

    if args.task.is_none()
        && let Some(r) = inv.runner
        && !runner_available(ctx, r, now.0)
    {
        let marker = tree.cooldown_path(r).unwrap_or_default();
        let _ = writeln!(
            out,
            "Auth cooldown active for runner '{r}' (last failure < {}m ago). Skipping.",
            ctx.cfg.auth_cooldown_min()
        );
        let _ = writeln!(
            out,
            "Re-authenticate, then run a task manually or: rm {}",
            marker.display()
        );
        return SweepOutcome::CooldownSkip;
    }

    // Preconditions, outside every lock. A dry run checks into a throwaway
    // directory: it must write nothing into the tree.
    let mut scratch = None;
    let precond_dir = match args.task {
        None => {
            let filter = |_: &Path, c: &str| dep_satisfied(tree, c) && inv.matches(ctx, c);
            let (dir, notifier) = if args.dry_run {
                let tmp = match tempfile::tempdir() {
                    Ok(t) => t,
                    Err(e) => {
                        let _ = writeln!(err, "mktemp: {e}");
                        return SweepOutcome::Refused;
                    }
                };
                let dir = tmp.path().to_path_buf();
                scratch = Some(tmp);
                (dir, None)
            } else {
                (tree.precondition(), Some(deps.notifier))
            };
            // bash's `set -e` stops here: never pick from a pass that did
            // not check every task.
            if let Err(e) = refresh_preconditions(ctx, &dir, notifier, now.1, &filter, out) {
                let _ = writeln!(
                    err,
                    "ai-task: could not check preconditions in '{}': {e}",
                    dir.display()
                );
                return SweepOutcome::Refused;
            }
            dir
        }
        Some(task) => {
            if !args.dry_run
                && task.is_file()
                && let Err(failure) =
                    precondition_check(tree, task, ctx.cfg.precondition_timeout_sec(), &ctx.home)
            {
                let base = task
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let _ = writeln!(
                    err,
                    "Warning: ## Precondition fails for {base}; running anyway because it was named."
                );
                for line in failure.to_string().trim_end_matches('\n').split('\n') {
                    let _ = writeln!(err, "  {line}");
                }
            }
            tree.precondition()
        }
    };

    if args.dry_run {
        // Preconditions can take seconds: read the clock again for the
        // pick, as bash's later `find -mmin` does.
        let now = (deps.now)();
        if args.task.is_some() {
            let _ = writeln!(err, "--dry-run does not take a task file argument");
            return SweepOutcome::BadArgs;
        }
        let pick = select_candidate(ctx, &inv, &precond_dir, deps.sessions, now.0, err);
        match &pick {
            Some(p) => {
                let r = resolve_runner(ctx, flag, Some(p)).unwrap_or_default();
                let _ = writeln!(out, "runner: {r}");
                let _ = writeln!(out, "would claim: {}", p.display());
            }
            None => {
                let _ = writeln!(out, "runner: {}", inv.runner.unwrap_or("automatic"));
                let _ = writeln!(out, "would claim: (nothing eligible)");
            }
        }
        drop(scratch);
        return SweepOutcome::DryRun { picked: pick };
    }

    // After the dry run on purpose: a dry run removes nothing either.
    (deps.prune)(ctx, out, err);

    let claim = {
        let _guard = match lock_exclusive(&tree.inbox_lock(), deps.lock_wait) {
            Ok(g) => g,
            Err(LockError::Timeout) => {
                let _ = writeln!(
                    out,
                    "Another launcher is holding the inbox lock (waited {}s). Skipping.",
                    deps.lock_wait.as_secs()
                );
                return SweepOutcome::LockBusy;
            }
            Err(LockError::Io(e)) => {
                let _ = writeln!(err, "cannot open {}: {e}", tree.inbox_lock().display());
                return SweepOutcome::Refused;
            }
        };
        // Preconditions, prune and the lock wait can take a while: the
        // pick's cooldowns and `started=` read the clock under the lock, as
        // bash's `find -mmin` and `date` there do.
        let claimer = Claimer {
            ctx,
            flag,
            inv: &inv,
            deps,
            now: (deps.now)(),
        };
        match args.task {
            Some(f) => {
                let shown = match args.task_display {
                    Some(d) => d.to_string_lossy(),
                    None => f.as_os_str().to_string_lossy(),
                };
                claimer.named(f, &shown, err)
            }
            None => claimer.selected(&precond_dir, err),
        }
        // The lock is released here: everything below runs unlocked.
    };

    let claimed = match claim {
        Claim::Ok(c) => c,
        Claim::Blocked(dep) => {
            let _ = writeln!(
                out,
                "Task blocked: depends on '{dep}' which is not yet in done/."
            );
            return SweepOutcome::Blocked;
        }
        Claim::NoRunner(arg) => {
            let _ = writeln!(
                err,
                "No runner for '{arg}': no ## Runner section and no default_runner in config."
            );
            return SweepOutcome::NoRunner;
        }
        Claim::Refused => return SweepOutcome::Refused,
        Claim::NothingEligible => {
            let inbox = tree.inbox();
            let count = inbox_by_age(tree).len();
            if count == 0 {
                let _ = writeln!(out, "Usage: ai-task [--runner NAME] [task.md]");
                let _ = writeln!(out, "No .md task file found in {}", inbox.display());
                return SweepOutcome::EmptyInbox;
            }
            let _ = match inv.runner {
                Some(r) => writeln!(
                    out,
                    "Nothing runnable for runner '{r}' among {count} task(s) in {}.",
                    inbox.display()
                ),
                None => writeln!(
                    out,
                    "Nothing runnable among {count} task(s) in {} (checked each task's runner).",
                    inbox.display()
                ),
            };
            let _ = report_blocked_chains(ctx, &inv, ReportMode::Full, Some(deps.notifier), out);
            return SweepOutcome::NothingEligible;
        }
    };

    // Dead chains on every sweep, so cron.log carries them even while other
    // work runs. Never notifies.
    let _ = report_blocked_chains(ctx, &inv, ReportMode::DeadOnly, None, out);

    if let Err(e) = deps.spawner.spawn(&claimed) {
        let _ = writeln!(
            err,
            "ai-task: could not start session '{}': {e}",
            claimed.session
        );
        return SweepOutcome::SpawnFailed(claimed);
    }
    deps.spawner.announce(&claimed, &tree.done(), out);
    SweepOutcome::Claimed(claimed)
}
