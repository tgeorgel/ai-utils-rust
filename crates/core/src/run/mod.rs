//! One task run (`ai-task --run FILE`, l.518 onwards).

pub mod grader;
pub mod log;
mod outcome;

use crate::ctx::Ctx;
use crate::locks::{LockError, lock_exclusive};
use crate::notify::Notifier;
use crate::picker::{providers_dir, resolve_runner, session_name};
use crate::project::{
    Isolation, canonical_project, project_isolation, project_working_dir_with_home,
};
use crate::prompt::{report_body, report_footer, report_header, work_prompt};
use crate::providers::limit::{
    UsageLimit, call_limit, effective_reset, local_minute, pause_runner,
};
use crate::providers::{Provider, RunRequest, load_provider};
use crate::queue::{self, task_name};
use crate::sweep::{claim_move, write_run_state};
use crate::taskedit::{append, strip_awaiting_eval_section};
use crate::taskfile::{
    awaiting_eval_from_task, depends_on_from_task, field_file, model_from_task, project_from_task,
    section_file,
};
use crate::tree::Tree;
use crate::worktree::{
    ClaimError, branch_base_record, task_base_branch, worktree_base_ref, worktree_claim,
    worktree_ensure, worktree_key, worktree_setup, worktree_slug,
};
use chrono::{DateTime, FixedOffset, NaiveDateTime};
use log::entry;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Starts `ai-propose` for a task grading just sent to `review/`.
pub trait ProposalLauncher {
    /// `env` is what the run has exported by then (an isolated run's
    /// `AI_WORKTREE`, `AI_MAIN_WORKDIR`, `AI_CONTAINER_PATH`), which the
    /// proposal inherits in bash.
    fn launch(&self, task_name: &str, env: &[(String, String)]);
}

/// One `ai-task --run FILE [--runner NAME]`.
#[derive(Debug, Clone, Copy)]
pub struct RunArgs<'a> {
    /// The task file, absolute.
    pub task_file: &'a Path,
    /// `--runner NAME`; empty means absent.
    pub runner_flag: Option<&'a str>,
}

/// What the run talks to besides the tree.
pub struct RunDeps<'a> {
    pub notifier: &'a dyn Notifier,
    pub proposals: &'a dyn ProposalLauncher,
    /// Grades the result: [`grader::InProcess`] in production.
    pub grader: &'a dyn grader::Grader,
    /// Local time; read at every bash `date` call.
    pub now: &'a dyn Fn() -> NaiveDateTime,
    /// The local time of an epoch: a usage limit's reset time.
    pub local_time: &'a dyn Fn(i64) -> DateTime<FixedOffset>,
    /// The project lock wait; `None` is `project_lock_wait_min` minutes.
    pub project_lock_wait: Option<Duration>,
    /// Called right after every child the run waits for (the work call, a
    /// worktree step, the grader and its test commands, the strategy pass,
    /// the suggester), before the run acts on its exit. A signal handler
    /// that is about to end the process parks the run here, so a child
    /// killed by that signal never reads as the child's own exit. Tests
    /// pass a no-op.
    pub checkpoint: &'a dyn Fn(),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Completed {
        grade_only: bool,
        agent_status: i32,
    },
    Requeued {
        retry: u32,
    },
    Deferred(Deferral),
    NeedsReview(Review),
    NotFound,
    NoRunner,
    ProviderLoad(String),
    /// A `set -e` stop; `status` is the failing command's exit status,
    /// which bash exits with.
    Aborted {
        message: String,
        status: u8,
    },
}

/// A requeue that burns no retry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deferral {
    ProjectBusy,
    AuthFailure,
    /// The work call's runner hit its usage limit; it is paused until
    /// `reset` (the effective one), or for the cooldown.
    UsageLimit {
        reset: Option<SystemTime>,
    },
    /// The agent call ended non-zero with no response text (124: timeout).
    Interrupted {
        status: i32,
    },
    GraderAuth,
    /// The grader hit its usage limit (the work is kept, grading deferred);
    /// it is paused until `reset`, as [`Deferral::UsageLimit`].
    GraderUsageLimit {
        reset: Option<SystemTime>,
    },
    TestTimeout,
    /// The brief's shared worktree holds another task's uncommitted work;
    /// `owner` is that task's slug, empty when unknown.
    WorktreeHeld {
        owner: String,
    },
    /// The project's `## Worktree Setup` failed.
    WorktreeSetupFailed,
}

/// The worktree an isolated run works in (bash's `WORKTREE`,
/// `WORKTREE_BRANCH`, `WT_KEY`, `MAIN_WORKDIR`, `CONTAINER_PATH`, and
/// `ISO_PROJECT`), held from the isolation gate to the end of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Isolated {
    /// The directory the task works in: the worktree, or the same
    /// subdirectory of it as the project's working directory.
    pub worktree: PathBuf,
    /// `ai/<key>`.
    pub branch: String,
    pub key: String,
    /// The project's working directory, one trailing `/` dropped.
    pub main_workdir: PathBuf,
    /// The project's `## Container Path`, backticks removed; may be empty.
    pub container_path: String,
    /// The canonical project, whose file configured the isolation.
    pub project: String,
}

impl Isolated {
    /// What bash exports once the worktree is ready (l.731), in its order:
    /// `AI_WORKTREE`, `AI_MAIN_WORKDIR`, `AI_CONTAINER_PATH` (set, even
    /// empty). Every child process the run starts from then on gets them.
    pub fn env(&self) -> Vec<(String, String)> {
        vec![
            (
                "AI_WORKTREE".to_owned(),
                self.worktree.to_string_lossy().into_owned(),
            ),
            (
                "AI_MAIN_WORKDIR".to_owned(),
                self.main_workdir.to_string_lossy().into_owned(),
            ),
            ("AI_CONTAINER_PATH".to_owned(), self.container_path.clone()),
        ]
    }
}

/// Why a task went to `review/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Review {
    /// The isolation gate refused it; the reason as logged.
    IsolationRefused(String),
    Unsatisfiable,
    RetriesSpent,
}

/// The process exit status of a run.
pub fn exit_code(o: &RunOutcome) -> u8 {
    match o {
        RunOutcome::Completed { .. } | RunOutcome::Requeued { .. } | RunOutcome::Deferred(_) => 0,
        RunOutcome::Aborted { status, .. } => *status,
        _ => 1,
    }
}

/// Removes `run/<task>.state` when dropped: bash's `trap 'rm -f
/// "$STATE_FILE"' EXIT`.
#[derive(Debug)]
pub struct StateGuard {
    path: PathBuf,
}

impl StateGuard {
    pub fn new(tree: &Tree, task_name: &str) -> StateGuard {
        StateGuard {
            path: crate::sweep::run_state_path(tree, task_name),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StateGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// `ai-task: <message>` on `err`, and the outcome: bash's `set -e` stops
/// here, with the failing tool's own message, exit status 1.
fn abort(err: &mut dyn Write, message: String) -> RunOutcome {
    abort_status(err, message, 1)
}

/// [`abort`] where the failing command exits `status` (git's 128, awk's 2).
fn abort_status(err: &mut dyn Write, message: String, status: u8) -> RunOutcome {
    let _ = writeln!(err, "ai-task: {message}");
    RunOutcome::Aborted { message, status }
}

/// An io error without Rust's ` (os error N)` suffix, like a tool prints it.
pub(crate) fn io_text(e: &io::Error) -> String {
    let s = e.to_string();
    match s.rfind(" (os error ") {
        Some(i) => s[..i].to_owned(),
        None => s,
    }
}

/// `abort` for a failed operation on `path`.
fn abort_io(err: &mut dyn Write, path: &Path, e: &io::Error) -> RunOutcome {
    abort(err, format!("{}: {}", path.display(), io_text(e)))
}

/// `realpath -m`: the path resolved as far as it exists.
pub(crate) fn realpath_m(p: &Path) -> PathBuf {
    if let Ok(r) = std::fs::canonicalize(p) {
        return r;
    }
    match (p.parent(), p.file_name()) {
        (Some(dir), Some(name)) => realpath_m(dir).join(name),
        _ => p.to_path_buf(),
    }
}

/// `mv src dest`: into `dest` when it is a directory.
pub(crate) fn mv(src: &Path, dest: &Path) -> io::Result<()> {
    match (dest.is_dir(), src.file_name()) {
        (true, Some(name)) => claim_move(src, &dest.join(name)),
        _ => claim_move(src, dest),
    }
}

/// Runs one task.
pub fn run(
    ctx: &Ctx,
    args: &RunArgs,
    deps: &RunDeps,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> RunOutcome {
    let task_file = args.task_file;
    if !task_file.is_file() {
        let _ = writeln!(err, "Task file not found: {}", task_file.display());
        return RunOutcome::NotFound;
    }
    let task_name = task_name(task_file);
    let timestamp = (deps.now)().format("%Y-%m-%d_%H-%M").to_string();

    let Some(runner) = resolve_runner(ctx, args.runner_flag, Some(task_file)) else {
        let _ = writeln!(
            err,
            "No runner: task has no ## Runner section and config sets no default_runner."
        );
        return RunOutcome::NoRunner;
    };
    // A shell provider is checked in a bash child of its own.
    let loaded = load_provider(
        &runner,
        Some(&providers_dir(ctx)),
        &ctx.cfg,
        ctx.cli_path.as_deref(),
    );
    (deps.checkpoint)();
    let provider = match loaded {
        Ok(p) => p,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            return RunOutcome::ProviderLoad(e.to_string());
        }
    };

    let tree = &ctx.tree;
    // `mkdir -p` creates every argument it can, then fails on the first
    // that it could not; bash stops before its EXIT trap exists.
    let mut failed = None;
    for dir in [
        tree.done(),
        tree.review(),
        tree.inbox(),
        tree.run(),
        tree.locks(),
    ] {
        if let Err(e) = std::fs::create_dir_all(&dir) {
            failed.get_or_insert((dir, e));
        }
    }
    if let Some((dir, e)) = failed {
        return abort_io(err, &dir, &e);
    }

    // Whatever happens below, the in-flight marker does not outlive the run;
    // `go` drops it before the project lock, as bash's EXIT trap removes it
    // while fd 9 is still open.
    let state = StateGuard::new(tree, &task_name);
    write_run_state(
        tree,
        &task_name,
        &runner,
        &session_name(&runner, &task_name),
        (deps.now)(),
    );

    let result_file = tree.done().join(format!("{timestamp}_{task_name}.md"));
    let mut r = Run {
        ctx,
        deps,
        task_file,
        task_name,
        runner,
        timestamp,
        result_file,
        provider,
        iso: None,
    };
    match r.go(state, out, err) {
        Ok(o) | Err(o) => o,
    }
}

/// The run once its runner is known.
struct Run<'a> {
    ctx: &'a Ctx,
    deps: &'a RunDeps<'a>,
    task_file: &'a Path,
    task_name: String,
    runner: String,
    /// `TIMESTAMP`: the result file's and the archived pair's prefix. A
    /// grade-only resume takes its report's.
    timestamp: String,
    /// `RESULT_FILE`: `done/<timestamp>_<task>.md`, or the report a
    /// grade-only resume grades.
    result_file: PathBuf,
    provider: Box<dyn Provider>,
    /// Set by the isolation gate for a `worktree` project.
    iso: Option<Isolated>,
}

/// A step's result: `Err` ends the run with that outcome.
type Step<T> = Result<T, RunOutcome>;

impl Run<'_> {
    fn now(&self) -> String {
        (self.deps.now)().format("%Y-%m-%d %H:%M").to_string()
    }

    /// The variables bash has exported by now: an isolated run's three,
    /// else none.
    fn env(&self) -> Vec<(String, String)> {
        self.iso.as_ref().map(Isolated::env).unwrap_or_default()
    }

    /// A critical notification; `notify-send` is a child the run waits for,
    /// so the checkpoint follows.
    fn critical(&self, title: &str, body: &str) {
        self.deps.notifier.critical(title, body);
        (self.deps.checkpoint)();
    }

    /// A normal notification, then the checkpoint (see [`Run::critical`]).
    fn normal(&self, title: &str, body: &str) {
        self.deps.notifier.normal(title, body);
        (self.deps.checkpoint)();
    }

    /// `>> "$file"`.
    fn append(&self, path: &Path, bytes: &[u8], err: &mut dyn Write) -> Step<()> {
        append(path, bytes).map_err(|e| abort_io(err, path, &e))
    }

    /// A `DONE.md` block.
    fn log(&self, status: &str, result: Option<&Path>, err: &mut dyn Write) -> Step<()> {
        self.log_graded(status, None, result, err)
    }

    /// A `DONE.md` block with its `**Graded by:**` line when given.
    fn log_graded(
        &self,
        status: &str,
        graded_by: Option<&str>,
        result: Option<&Path>,
        err: &mut dyn Write,
    ) -> Step<()> {
        let e = entry(
            (self.deps.now)(),
            &self.task_name,
            &self.runner,
            graded_by,
            None,
            status,
            result,
        );
        self.append(&self.ctx.tree.done_log(), e.as_bytes(), err)
    }

    /// `requeue_task`: back to `inbox/`. A task already gone, or already
    /// there (a direct `--run` on an inbox file), is left alone.
    fn requeue(&self, err: &mut dyn Write) -> Step<()> {
        let inbox = self.ctx.tree.inbox();
        if let Err(e) = std::fs::create_dir_all(&inbox) {
            return Err(abort_io(err, &inbox, &e));
        }
        if !self.task_file.exists() {
            return Ok(());
        }
        let dest = inbox.join(format!("{}.md", self.task_name));
        if std::fs::canonicalize(self.task_file).ok() == Some(realpath_m(&dest)) {
            return Ok(());
        }
        mv(self.task_file, &dest).map_err(|e| abort_io(err, self.task_file, &e))
    }

    fn go(
        &mut self,
        state: StateGuard,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Step<RunOutcome> {
        let tree = &self.ctx.tree;
        // bash reads the task file afresh at each step, with awk; an
        // unreadable file stops it.
        let task_file = self.task_file;
        let read = |err: &mut dyn Write| {
            std::fs::read(task_file)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .map_err(|e| abort_io(err, task_file, &e))
        };
        let project = project_from_task(&read(err)?);

        // The project lock: one per repository, shared across runners, held
        // until the run returns.
        let mut lock_name = String::new();
        let _lock = if project.is_empty() {
            None
        } else {
            lock_name = canonical_project(tree, &project).unwrap_or_default();
            if lock_name != project {
                let _ = writeln!(
                    out,
                    "ai-task: project '{project}' locks as '{lock_name}' (declared alias of the same repository)"
                );
            }
            let wait = self.deps.project_lock_wait.unwrap_or_else(|| {
                Duration::from_secs(self.ctx.cfg.project_lock_wait_min().saturating_mul(60))
            });
            let path = tree.project_lock(&lock_name);
            match lock_exclusive(&path, wait) {
                Ok(g) => Some(g),
                Err(LockError::Timeout) => {
                    self.log(
                        &format!(
                            "DEFERRED (project '{project}' busy — lock wait timed out, not counted as retry)"
                        ),
                        None,
                        err,
                    )?;
                    self.requeue(err)?;
                    return Ok(RunOutcome::Deferred(Deferral::ProjectBusy));
                }
                Err(LockError::Io(e)) => return Err(abort_io(err, &path, &e)),
            }
        };
        // Declared after the lock, so dropped before it on every return.
        let _state = state;

        // The isolation gate, on the canonical project, before the
        // grade-only check: a resumed grading must grade the worktree too.
        if !project.is_empty() {
            match project_isolation(tree, &lock_name) {
                Ok(Isolation::Shared) => {}
                Ok(Isolation::Worktree) => {
                    if let Some(o) = self.isolate(&lock_name, out, err)? {
                        return Ok(o);
                    }
                }
                Err(_) => {
                    let reason = format!("unrecognised ## Isolation in project '{lock_name}'");
                    return self.isolation_refuse(&reason, &lock_name, err);
                }
            }
        }

        // Read again after the lock wait, as bash's `model_from_task` and
        // `awaiting_eval_from_task` do: the file may have changed meanwhile.
        let content = read(err)?;
        let mut model_raw = model_from_task(&content);
        if model_raw.is_empty() {
            model_raw = self.ctx.cfg.default_model().unwrap_or_default();
        }
        let model = self.provider.model_alias(&model_raw);
        (self.deps.checkpoint)();

        // Grade-only resume: a report waiting for its verdict is graded, not
        // run again. A pointer to a missing report is dropped.
        let awaiting = awaiting_eval_from_task(&content);
        if !awaiting.is_empty() {
            let base = Path::new(&awaiting).file_name().unwrap_or_default();
            let path = tree.done().join(base);
            let grade_only = path.is_file();
            if grade_only {
                // The original report's timestamp, so the archived pair
                // keeps matching names (`${AWAITING_BASE%_$TASK_NAME}`).
                let stem = queue::task_name(&path);
                if let Some(ts) = stem.strip_suffix(&format!("_{}", self.task_name)) {
                    self.timestamp = ts.to_owned();
                }
                self.result_file = path.clone();
                let _ = writeln!(
                    out,
                    "Grade-only resume: report already exists, skipping execution ({})",
                    path.display()
                );
                let note = format!(
                    "\n---\n\n**Re-graded:** {} — execution was not repeated (grading had been deferred).\n",
                    self.now()
                );
                self.append(&path, note.as_bytes(), err)?;
            } else {
                let _ = writeln!(
                    err,
                    "## Awaiting-Eval named '{awaiting}' but {} is gone — running the task normally.",
                    path.display()
                );
            }
            strip_awaiting_eval_section(self.task_file)
                .map_err(|e| abort_io(err, self.task_file, &e))?;
            if grade_only {
                // `STATUS=0`: set before the skipped work phase.
                return self.grade(&project, &model, 0, true, out, err);
            }
        }

        let agent_status = self.work(&project, &model, err)?;
        self.grade(&project, &model, agent_status, false, out, err)
    }

    /// The worktree arm of the isolation gate (l.640–733) for canonical
    /// project `proj`: refuses a misconfiguration to `review/`, defers a
    /// worktree held by a sibling or a failed setup, else sets `self.iso`
    /// and prints the worktree line. `Some` ends the run.
    fn isolate(
        &mut self,
        proj: &str,
        out: &mut dyn Write,
        err: &mut dyn Write,
    ) -> Step<Option<RunOutcome>> {
        let ctx = self.ctx;
        let tree = &ctx.tree;
        let refuse = |r: &Self, reason: &str, err: &mut dyn Write| {
            r.isolation_refuse(reason, proj, err).map(Some)
        };
        let Some(main) = project_working_dir_with_home(tree, proj, &ctx.home) else {
            return refuse(
                self,
                &format!("project '{proj}' has no ## Working Directory"),
                err,
            );
        };
        // `${MAIN_WORKDIR%/}`.
        let main = {
            let s = main.to_string_lossy();
            PathBuf::from(s.strip_suffix('/').unwrap_or(&s))
        };
        if !main.is_dir() {
            let reason = format!("working directory {} does not exist", main.display());
            return refuse(self, &reason, err);
        }

        let content = std::fs::read(self.task_file)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .map_err(|e| abort_io(err, self.task_file, &e))?;
        // Each slug is checked by `git check-ref-format`.
        let key = worktree_key(self.task_file, &content);
        (self.deps.checkpoint)();
        let Some(key) = key else {
            let reason = format!("no usable worktree name for '{}'", self.task_name);
            return refuse(self, &reason, err);
        };

        // The parent's branch: `ai/<its brief key>` first, then
        // `ai/<its slug>`, else the base.
        let dep = depends_on_from_task(&content).unwrap_or_default();
        let base_branch = task_base_branch(self.task_file, &content, tree, proj, &ctx.home);
        let mut base = String::new();
        if !dep.is_empty() {
            let stem = dep.strip_suffix(".md").unwrap_or(&dep);
            let pkey = last_done_task(&tree.done(), &format!("_{stem}.task.md")).and_then(|f| {
                let c = std::fs::read(&f)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default();
                worktree_key(&f, &c)
            });
            if let Some(pkey) = pkey {
                let found = worktree_base_ref(&main, &pkey, &base_branch);
                (self.deps.checkpoint)();
                match found {
                    Ok(b) if b == format!("ai/{pkey}") => base = b,
                    Ok(_) => {}
                    Err(reason) => return refuse(self, &reason, err),
                }
            }
        }
        if base.is_empty() {
            let found = worktree_base_ref(&main, &dep, &base_branch);
            (self.deps.checkpoint)();
            match found {
                Ok(b) => base = b,
                Err(reason) => return refuse(self, &reason, err),
            }
        }

        // Its stderr goes to a temporary file bash deletes; only the last
        // line survives, as the reason.
        let ensured = worktree_ensure(&main, &key, &base, &mut io::sink());
        (self.deps.checkpoint)();
        let worktree = match ensured {
            Ok(w) => w,
            Err(e) => {
                let reason = if e.message.is_empty() {
                    format!("could not create the worktree (exit {})", e.code)
                } else {
                    e.message
                };
                return refuse(self, &reason, err);
            }
        };
        let branch = format!("ai/{key}");
        // Best effort, as bash's `|| true`.
        let _ = branch_base_record(&main, &key, &base_branch);
        (self.deps.checkpoint)();
        let project_file = tree.projects().join(format!("{proj}.md"));
        let container_path = field_file(&project_file, "Container Path").replace('`', "");

        let slug = worktree_slug(&self.task_name).unwrap_or_default();
        let claimed = worktree_claim(&worktree, &slug);
        (self.deps.checkpoint)();
        if let Err(e) = claimed {
            let owner = match e {
                ClaimError::Held(o) => o,
                ClaimError::NoGitDir => String::new(),
            };
            let who = if owner.is_empty() {
                "another task"
            } else {
                &owner
            };
            self.log(
                &format!(
                    "DEFERRED ({} holds uncommitted work of {who}, not counted as retry)",
                    worktree.display()
                ),
                None,
                err,
            )?;
            self.requeue(err)?;
            let _ = writeln!(
                out,
                "ai-task: {} deferred: {branch} holds uncommitted work of {who}",
                self.task_name
            );
            return Ok(Some(RunOutcome::Deferred(Deferral::WorktreeHeld { owner })));
        }

        let script = section_file(&project_file, "Worktree Setup");
        let limit = ctx.cfg.task_timeout_min().saturating_mul(60);
        let set_up = worktree_setup(&worktree, &main, &script, limit, err);
        (self.deps.checkpoint)();
        if !set_up {
            self.log(
                &format!(
                    "DEFERRED (## Worktree Setup failed in {} — not counted as retry)",
                    worktree.display()
                ),
                None,
                err,
            )?;
            self.requeue(err)?;
            self.critical(
                &format!("ai-task [{}]: Worktree Setup Failed", self.runner),
                &format!(
                    "{} deferred: ## Worktree Setup of project '{proj}' failed. Requeued, no retry burned.",
                    self.task_name
                ),
            );
            return Ok(Some(RunOutcome::Deferred(Deferral::WorktreeSetupFailed)));
        }

        let _ = writeln!(
            out,
            "ai-task: worktree {} on branch {branch} (from {base})",
            worktree.display()
        );
        self.iso = Some(Isolated {
            worktree,
            branch,
            key,
            main_workdir: main,
            container_path,
            project: proj.to_owned(),
        });
        Ok(None)
    }

    /// Pauses a runner through its cooldown marker: an auth failure
    /// (`None`), or a usage limit read at `now`.
    pub(super) fn pause(
        &self,
        marker: &Path,
        limit: Option<(&UsageLimit, SystemTime)>,
        err: &mut dyn Write,
    ) -> Step<()> {
        let cooldown = Duration::from_secs(self.ctx.cfg.auth_cooldown_min().saturating_mul(60));
        let (limit, now) = match limit {
            Some((l, now)) => (Some(l), now),
            None => (None, SystemTime::now()),
        };
        pause_runner(marker, limit, now, cooldown).map_err(|e| abort_io(err, marker, &e))
    }

    /// When a paused runner resumes: the reset in local time, or the end of
    /// the cooldown.
    pub(super) fn paused_until(&self, reset: Option<SystemTime>) -> String {
        match reset {
            Some(r) => local_minute(r, self.deps.local_time),
            None => "the cooldown ends".to_owned(),
        }
    }

    /// `isolation_refuse`: logged, moved to `review/`, no retry burned.
    fn isolation_refuse(
        &self,
        reason: &str,
        project: &str,
        err: &mut dyn Write,
    ) -> Step<RunOutcome> {
        self.log(
            &format!("NEEDS REVIEW (worktree isolation: {reason} — no retry burned)"),
            None,
            err,
        )?;
        let dest = self
            .ctx
            .tree
            .review()
            .join(format!("{}.md", self.task_name));
        mv(self.task_file, &dest).map_err(|e| abort_io(err, self.task_file, &e))?;
        self.critical(
            &format!("ai-task [{}]: Worktree Misconfigured", self.runner),
            &format!(
                "{} not run: {reason}. Fix projects/{project}.md, then ai-task --unblock.",
                self.task_name
            ),
        );
        Ok(RunOutcome::NeedsReview(Review::IsolationRefused(
            reason.to_owned(),
        )))
    }

    /// The work phase: the report header, the agent call, the auth breaker,
    /// the interrupted check, then the report body and footer. Returns the
    /// agent's exit status; a deferral ends the run.
    fn work(&self, project: &str, model: &str, err: &mut dyn Write) -> Step<i32> {
        let header = report_header(&self.task_name, &self.runner, &self.now());
        std::fs::write(&self.result_file, header)
            .map_err(|e| abort_io(err, &self.result_file, &e))?;

        // The provider's preamble is a child of a shell provider.
        let prompt = work_prompt(
            self.ctx,
            self.task_file,
            project,
            self.provider.as_ref(),
            self.iso.as_ref(),
            err,
        );
        (self.deps.checkpoint)();
        let (prompt, workdir) = prompt.map_err(|e| {
            abort(
                err,
                format!("cat: {}: {}", self.task_file.display(), io_text(&e)),
            )
        })?;

        let json = temp_file(err)?;
        let errf = temp_file(err)?;
        let req = RunRequest {
            prompt,
            model: model.to_owned(),
            workdir,
            timeout: Duration::from_secs(self.ctx.cfg.task_timeout_min().saturating_mul(60)),
            json_out: json.path().to_path_buf(),
            err_out: errf.path().to_path_buf(),
            env: self.env(),
        };
        let ran = self.provider.run(&req);
        (self.deps.checkpoint)();
        let status = match ran {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(err, "ai-task: {}: {}", self.provider.name(), io_text(&e));
                127
            }
        };
        let (json, errf) = (json.path(), errf.path());
        let p = self.provider.as_ref();

        // A shell provider reads its captures in children of its own: each
        // reading is followed by the checkpoint before the run acts on it.
        let auth = p.is_auth_failure(json) || p.is_auth_failure(errf);
        (self.deps.checkpoint)();
        if auth {
            let mut block =
                b"Deferred: authentication failure (no work performed, retry not counted).\n"
                    .to_vec();
            block.extend(p.json_text_raw(json));
            (self.deps.checkpoint)();
            block.extend(
                format!(
                    "\n---\n\n**Deferred:** {} — requeued to inbox pending re-authentication.\n",
                    self.now()
                )
                .into_bytes(),
            );
            self.append(&self.result_file, &block, err)?;
            self.log(
                "DEFERRED (auth failure — not counted as retry)",
                Some(&self.result_file),
                err,
            )?;
            if let Some(marker) = self.ctx.tree.cooldown_path(&self.runner) {
                self.pause(&marker, None, err)?;
            }
            self.requeue(err)?;
            self.critical(
                &format!("ai-task [{}]: Auth Failure", self.runner),
                &format!(
                    "{} deferred — re-authenticate this runner. Its queue is paused for the cooldown.",
                    self.task_name
                ),
            );
            return Err(RunOutcome::Deferred(Deferral::AuthFailure));
        }

        let now = SystemTime::now();
        let limit = call_limit(p, status, json, errf, now, self.deps.local_time);
        (self.deps.checkpoint)();
        if let Some(limit) = limit {
            let reset = effective_reset(limit.reset, now);
            let until = self.paused_until(reset);
            let mut block =
                b"Deferred: usage limit reached (no work performed, retry not counted).\n".to_vec();
            block.extend(p.json_text_raw(json));
            (self.deps.checkpoint)();
            block.extend(
                format!(
                    "\n---\n\n**Deferred:** {} — requeued to inbox; runner paused until {until}.\n",
                    self.now()
                )
                .into_bytes(),
            );
            self.append(&self.result_file, &block, err)?;
            self.log(
                "DEFERRED (usage limit — not counted as retry)",
                Some(&self.result_file),
                err,
            )?;
            if let Some(marker) = self.ctx.tree.cooldown_path(&self.runner) {
                self.pause(&marker, Some((&limit, now)), err)?;
            }
            self.requeue(err)?;
            self.critical(
                &format!("ai-task [{}]: Usage Limit", self.runner),
                &format!(
                    "{} deferred — {} is paused until {until}.",
                    self.task_name, self.runner
                ),
            );
            return Err(RunOutcome::Deferred(Deferral::UsageLimit { reset }));
        }

        if let Some(marker) = self.ctx.tree.cooldown_path(&self.runner) {
            match std::fs::remove_file(&marker) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(abort_io(err, &marker, &e));
                }
                _ => {}
            }
        }

        let silent = status != 0 && p.json_text(json).is_empty();
        (self.deps.checkpoint)();
        if silent {
            let reason = if status == 124 {
                format!("timed out after {}m", self.ctx.cfg.task_timeout_min())
            } else {
                format!("interrupted (exit code {status})")
            };
            let mut block =
                format!("Deferred: run {reason}, no output — retry not counted.\n\n").into_bytes();
            let captured = std::fs::read(errf).unwrap_or_default();
            if !captured.is_empty() {
                block.extend_from_slice(b"_stderr:_\n```\n");
                block.extend(captured);
                block.extend_from_slice(b"```\n\n");
            }
            block.extend(
                format!(
                    "---\n\n**Deferred:** {} — requeued to inbox (killed/interrupted run).\n",
                    self.now()
                )
                .into_bytes(),
            );
            self.append(&self.result_file, &block, err)?;
            self.log(
                &format!("DEFERRED (run {reason} — not counted as retry)"),
                Some(&self.result_file),
                err,
            )?;
            self.requeue(err)?;
            self.critical(
                &format!("ai-task [{}]: Task Interrupted", self.runner),
                &format!("{} {reason} — requeued, no retry burned.", self.task_name),
            );
            return Err(RunOutcome::Deferred(Deferral::Interrupted { status }));
        }

        let body = report_body(p, json, errf);
        (self.deps.checkpoint)();
        self.append(&self.result_file, &body, err)?;
        let footer = report_footer(&self.now());
        self.append(&self.result_file, footer.as_bytes(), err)?;
        Ok(status)
    }
}

/// `mktemp`.
fn temp_file(err: &mut dyn Write) -> Step<tempfile::NamedTempFile> {
    tempfile::NamedTempFile::new().map_err(|e| abort(err, format!("mktemp: {}", io_text(&e))))
}

/// `find <done> -maxdepth 1 -type f -name "*<tail>" | sort | tail -n 1`: the
/// last, in byte order, of the regular files (symlinks not followed) whose
/// name ends in `tail`.
fn last_done_task(done: &Path, tail: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    std::fs::read_dir(done)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().as_bytes().ends_with(tail.as_bytes()))
        .map(|e| e.path())
        .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
        .max_by(|a, b| a.as_os_str().as_bytes().cmp(b.as_os_str().as_bytes()))
}
