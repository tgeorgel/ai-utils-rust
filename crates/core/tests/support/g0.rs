//! The G0 harness (spec §7): unattended sweeps over one tree, each claim
//! run in-process by `run::run`, the `script.sh` stub as every runner.
//! Shared by `g0_shared`, `g0_worktree`, `g0_brief` and (as a tree that bash
//! also runs on) `interop_brief`.
//!
//! The test `Spawner` queues what the sweep claimed; the run starts once
//! `sweep` has returned, so the inbox lock is never held during a run (as
//! with the detached tmux session in production). The sweep and the run
//! read one fake clock: the wall clock plus an offset that moves one minute
//! per sweep (result files are named to the minute), and by
//! `auth_cooldown_min` when a test waits out a cooldown. It starts at the
//! wall clock because `run` stamps cooldown markers with the real time.
//!
//! Jobs (`g0_scheduled`, `interop_scheduled`): `jobs_once` is one
//! unattended `ai-scheduled` sweep on the same fake clock (as a fixed
//! offset of the local zone) and the same stub response queue, its mail
//! command the recording mailer of `support::sched`; `promote_from` is the
//! human's move out of `backlog-for-review/` or `suggestions/`.
//!
//! Proposals (`g0_propose`): with `drafts` on, the run's `ProposalLauncher`
//! drafts in-process straight away (`propose::draft`, production: a
//! detached `ai-propose`), on the same fake clock and the same stub response
//! queue; off (the default), it only records the task name.
//!
//! Briefs (`g0_brief`): `decompose_once` is the unattended `ai-brief`
//! launch, its spawner decomposing in-process straight away (production:
//! a detached tmux session), on the same fake clock and the same stub
//! response queue; `promote` is the human's move into `inbox/`.
use super::launcher::Fixture;
use super::run::{LogNotifier, Proposals};
use ai_core::brief::decompose::{BriefDeps, DecomposeArgs, DecomposeOutcome, decompose};
use ai_core::brief::launch::{BriefLaunch, BriefSpawner, LaunchDeps, LaunchOutcome, launch};
use ai_core::ctx::Ctx;
use ai_core::notify::Notifier;
use ai_core::picker::Sessions;
use ai_core::propose::{Mode, ProposeDeps};
use ai_core::run::{ProposalLauncher, RunArgs, RunDeps, RunOutcome, run};
use ai_core::scheduled::{JobsArgs, JobsDeps, JobsOutcome, jobs_run};
use ai_core::sweep::{Claimed, Spawner, SweepArgs, SweepDeps, SweepOutcome, sweep};
use ai_core::unblock::{UnblockOutcome, unblock};
use ai_core::worktree::prune_isolated_worktrees;
use chrono::{DateTime, FixedOffset, Local, NaiveDateTime};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// Upper bound on sweeps per `drive`, so a bug cannot loop forever.
pub const MAX_SWEEPS: usize = 20;
pub const COOLDOWN_MIN: u64 = 5;

pub const WORK: (i32, Option<&str>, &str) = (0, None, "## Summary\ndone\n");
pub const PASS: (i32, Option<&str>, &str) = (0, None, "- [PASS] it works: yes\n\nVERDICT: PASS\n");
pub const FAIL: (i32, Option<&str>, &str) = (
    0,
    None,
    "- [FAIL] it works: no\n## Issues\n- x\nVERDICT: FAIL\n",
);
/// What `ai-eval` writes for `FAIL`, and the feedback appended to the task.
pub const FAIL_REPORT: &str = "- [FAIL] it works: no\n## Issues\n- x\nVERDICT: FAIL\n";
pub const AUTH_FAIL: (i32, Option<&str>, &str) = (0, None, "STUB-AUTH-FAIL");

/// Appended to the stub providers of `G0::isolated`: a work call (its
/// prompt lacks the grader's `VERDICT: PASS` line) made in a linked
/// worktree (`.git` is a file there) writes `work-<call>.txt` into it, so
/// each attempt leaves its own uncommitted file.
pub const WORK_HOOK: &str = r#"
stub_hook() {
    case "$1" in *"VERDICT: PASS"*) return 0 ;; esac
    [ -f "$3/.git" ] || return 0
    local n
    n=$(ls "$stub_dir/calls" | grep -c '\.prompt$')
    echo "$n" > "$3/work-$n.txt"
}
"#;

thread_local! {
    /// The fake clock's lead over the wall clock. Per test thread: tests run
    /// in parallel, and `SweepDeps::now` is a plain `fn`.
    static OFFSET: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

pub fn fake_now() -> (SystemTime, NaiveDateTime) {
    let t = SystemTime::now() + OFFSET.get();
    (t, DateTime::<Local>::from(t).naive_local())
}

/// `fake_now` as the jobs read it: the local zone's offset at that instant.
pub fn fake_now_fixed() -> DateTime<FixedOffset> {
    DateTime::<Local>::from(fake_now().0).fixed_offset()
}

/// `date -d @<epoch>`: the local zone's time of an epoch.
pub fn local_time(epoch: i64) -> DateTime<FixedOffset> {
    DateTime::from_timestamp(epoch, 0)
        .unwrap()
        .with_timezone(&Local)
        .fixed_offset()
}

/// The config lines a jobs tree adds: the journal under the fixture root,
/// the recording mailer, an `@example.test` operator.
pub const JOBS_CONFIG: &str =
    "brain_root=$HOME/brain\nagent_mail_cmd=$HOME/fakemail\nagent_mail_to=op@example.test\n";

pub fn advance(minutes: u64) {
    OFFSET.set(OFFSET.get() + Duration::from_secs(minutes * 60));
}

/// Moves the fake clock to `minutes` after the test's start (never back).
pub fn advance_to(minutes: u64) {
    let to = Duration::from_secs(minutes * 60);
    assert!(to >= OFFSET.get(), "the fake clock never goes back");
    OFFSET.set(to);
}

struct NoSessions;
impl Sessions for NoSessions {
    fn is_live(&self, _: &str) -> bool {
        false
    }
}

struct Silent;
impl Notifier for Silent {
    fn critical(&self, _: &str, _: &str) {}
    fn normal(&self, _: &str, _: &str) {}
}

/// Queues each claim; the test runs it after the sweep returns.
#[derive(Default)]
struct Queue(RefCell<Vec<Claimed>>);
impl Spawner for Queue {
    fn spawn(&self, c: &Claimed) -> io::Result<()> {
        self.0.borrow_mut().push(c.clone());
        Ok(())
    }
}

/// One claimed task, run to the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The sweep that claimed it, counted from 0 for the whole test.
    pub sweep: usize,
    pub task: String,
    pub runner: String,
    pub outcome: RunOutcome,
}

pub struct G0 {
    pub fx: Fixture,
    pub ctx: Ctx,
    pub sweeps: Cell<usize>,
    pub events: RefCell<Vec<Event>>,
    /// Each sweep's stdout and stderr, in order.
    pub outputs: RefCell<Vec<(String, String)>>,
    pub proposals: Proposals,
    /// The launcher drafts in-process (`g0_propose`); off by default.
    pub drafts: Cell<bool>,
    /// Each in-process draft's status, stdout and stderr, in order.
    pub draft_outputs: RefCell<Vec<(u8, String, String)>>,
    pub notifications: LogNotifier,
    /// Every decomposition `decompose_once` started, in order.
    pub decompositions: RefCell<Vec<DecomposeOutcome>>,
    /// Each decomposition's stdout and stderr, in order.
    pub brief_outputs: RefCell<Vec<(String, String)>>,
    /// Each job sweep's stdout and stderr, in order.
    pub job_outputs: RefCell<Vec<(String, String)>>,
}

/// `ai-brief --run <brief> --runner <runner>`, run as soon as the launcher
/// spawns it.
struct Decomposer<'a>(&'a G0);
impl BriefSpawner for Decomposer<'_> {
    fn spawn(&self, l: &BriefLaunch) -> io::Result<()> {
        let g = self.0;
        let now = fake_now;
        let deps = BriefDeps {
            notifier: &g.notifications,
            now: &now,
            local_time: &local_time,
        };
        let args = DecomposeArgs {
            brief_file: &l.brief_file,
            brief_display: None,
            runner_flag: Some(&l.runner),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let o = decompose(&g.ctx, &args, &deps, &mut out, &mut err);
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
        g.brief_outputs.borrow_mut().push((text(out), text(err)));
        g.decompositions.borrow_mut().push(o);
        Ok(())
    }
}

/// `ai-task`'s `launch_proposal`: records the task, then (with `drafts`
/// on) runs `ai-propose <task>` in-process.
struct Drafter<'a>(&'a G0);
impl ProposalLauncher for Drafter<'_> {
    fn launch(&self, task_name: &str, env: &[(String, String)]) {
        let g = self.0;
        g.proposals.launch(task_name, env);
        if g.drafts.get() {
            let o = g.propose(Mode::Draft, task_name);
            g.draft_outputs.borrow_mut().push(o);
        }
    }
}

impl G0 {
    /// `ai-propose [--apply|--context] <slug>` on the fake clock: status,
    /// stdout, stderr.
    pub fn propose(&self, mode: Mode, slug: &str) -> (u8, String, String) {
        let deps = ProposeDeps {
            notifier: &self.notifications,
            now: &fake_now_fixed,
            local_time: &local_time,
            lock_wait: Duration::from_secs(5),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let rc = ai_core::propose::run(&self.ctx, mode, slug, &deps, &mut out, &mut err);
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
        (rc, text(out), text(err))
    }

    /// `ai-task --unblock <slug>`: outcome and stdout.
    pub fn unblock(&self, slug: &str) -> (UnblockOutcome, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let o = unblock(
            &self.ctx.tree,
            slug,
            Duration::from_secs(5),
            &mut out,
            &mut err,
        );
        assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
        (o, String::from_utf8_lossy(&out).into_owned())
    }

    /// A tree with `alpha` and `beta` as `script.sh` providers, the
    /// project `demo` (shared), and `config` after the common keys.
    pub fn new(config: &str, responses: &[(i32, Option<&str>, &str)]) -> G0 {
        OFFSET.set(Duration::ZERO);
        let fx = Fixture::new();
        let cfg = fx.config(&format!(
            "default_runner=alpha\nsuggest_enabled=0\nauth_cooldown_min={COOLDOWN_MIN}\n{config}"
        ));
        fx.script_provider("alpha");
        fx.script_provider("beta");
        for (n, (rc, err, text)) in responses.iter().enumerate() {
            fx.respond(n + 1, *rc, *err, text);
        }
        let projects = fx.tasks().join("projects");
        fs::create_dir_all(&projects).unwrap();
        fs::write(projects.join("demo.md"), "# demo\n").unwrap();
        let ctx = super::eval::ctx(&fx, &cfg);
        G0 {
            fx,
            ctx,
            sweeps: Cell::new(0),
            events: RefCell::new(Vec::new()),
            outputs: RefCell::new(Vec::new()),
            proposals: Proposals::default(),
            drafts: Cell::new(false),
            draft_outputs: RefCell::new(Vec::new()),
            notifications: LogNotifier::default(),
            decompositions: RefCell::new(Vec::new()),
            brief_outputs: RefCell::new(Vec::new()),
            job_outputs: RefCell::new(Vec::new()),
        }
    }

    /// `new`, with `JOBS_CONFIG` before `config`, the recording mailer at
    /// `~/fakemail` (it logs into `~/mail/`), and bash's `ai-scheduled`
    /// beside `ai-task` for the interop tests.
    pub fn scheduled(config: &str, responses: &[(i32, Option<&str>, &str)]) -> G0 {
        let g = G0::new(&format!("{JOBS_CONFIG}{config}"), responses);
        let root = g.fx.root();
        let mailer =
            super::sched::MAILER.replace("$MAIL_LOG", &root.join("mail").to_string_lossy());
        let path = root.join("fakemail");
        fs::write(&path, mailer).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils");
        fs::copy(
            reference.join("ai-scheduled"),
            root.join("app/ai-scheduled"),
        )
        .unwrap();
        g
    }

    /// `scheduled/<slug>.md` holding `text`.
    pub fn job(&self, slug: &str, text: &str) {
        let p = self.path(&format!("scheduled/{slug}.md"));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// One unattended `ai-scheduled` sweep on the fake clock.
    pub fn jobs_once(&self) -> JobsOutcome {
        self.jobs_at(&fake_now_fixed)
    }

    /// One unattended `ai-scheduled` sweep reading `now`: the stub
    /// responses, the recording mailer, `LogNotifier`, and the `PATH` bash
    /// inherits (`Fixture::command`). Its output goes to `job_outputs`.
    pub fn jobs_at(&self, now: &dyn Fn() -> DateTime<FixedOffset>) -> JobsOutcome {
        let path = super::sched::inherited_path(&self.fx);
        let deps = JobsDeps {
            notifier: &self.notifications,
            now,
            local_time: &local_time,
            path: Some(path.as_os_str()),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let o = jobs_run(&self.ctx, &JobsArgs::default(), &deps, &mut out, &mut err);
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
        self.job_outputs.borrow_mut().push((text(out), text(err)));
        o
    }

    /// `inbox/<name>.md` in project `demo`: `extra` sections, then the
    /// work line and one acceptance criterion (so the grader is called).
    pub fn task(&self, name: &str, extra: &str, mtime: i64) -> String {
        self.task_in("demo", name, extra, mtime)
    }

    /// `task` in project `project`.
    pub fn task_in(&self, project: &str, name: &str, extra: &str, mtime: i64) -> String {
        let body = format!(
            "# {name}\n\n## Project\n{project}\n{extra}\nDo {name}.\n\n## Acceptance Criteria\n- it works\n"
        );
        self.fx.task(name, &body, mtime);
        body
    }

    /// `briefs/<name>.md` holding `body`, with the given mtime.
    pub fn brief(&self, name: &str, body: &str, mtime: i64) -> PathBuf {
        let p = self.path(&format!("briefs/{name}.md"));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, body).unwrap();
        let t = if mtime >= 0 {
            std::time::UNIX_EPOCH + Duration::from_secs(mtime as u64)
        } else {
            std::time::UNIX_EPOCH - Duration::from_secs(mtime.unsigned_abs())
        };
        fs::File::options()
            .write(true)
            .open(&p)
            .and_then(|f| f.set_modified(t))
            .unwrap();
        p
    }

    /// One unattended `ai-brief` (no brief named, the default runner): the
    /// launch, and the decomposition it started, run straight away (see
    /// `decompositions`).
    pub fn decompose_once(&self) -> LaunchOutcome {
        let spawner = Decomposer(self);
        let deps = LaunchDeps {
            sessions: &NoSessions,
            spawner: &spawner,
            now: fake_now,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        launch(&self.ctx, None, None, &deps, &mut out, &mut err)
    }

    /// The outcomes of every decomposition so far.
    pub fn decompositions(&self) -> Vec<DecomposeOutcome> {
        self.decompositions.borrow().clone()
    }

    /// The human's promotion: `backlog-for-review/<file>` moved into
    /// `inbox/`, its mtime kept.
    pub fn promote(&self, file: &str) {
        self.promote_from("backlog-for-review", file);
    }

    /// The human's promotion of `<dir>/<file>` (`backlog-for-review/` or
    /// `suggestions/`) into `inbox/`, its mtime kept.
    pub fn promote_from(&self, dir: &str, file: &str) {
        let inbox = self.path("inbox");
        fs::create_dir_all(&inbox).unwrap();
        fs::rename(self.path(&format!("{dir}/{file}")), inbox.join(file))
            .unwrap_or_else(|e| panic!("promote {dir}/{file}: {e}"));
    }

    /// `new`, with `demo` isolated: `## Isolation: worktree` on the
    /// repository `~/repo` (base `main`), then `project_extra`. The project
    /// `shared` is not isolated. Every stub provider gets `WORK_HOOK`.
    pub fn isolated(
        config: &str,
        responses: &[(i32, Option<&str>, &str)],
        project_extra: &str,
    ) -> G0 {
        let g = G0::new(config, responses);
        g.fx.git_repo("repo");
        let projects = g.fx.tasks().join("projects");
        fs::write(
            projects.join("demo.md"),
            format!("{}{project_extra}", super::wtrun::PROJECT),
        )
        .unwrap();
        fs::write(projects.join("shared.md"), "# shared\n").unwrap();
        for r in ["alpha", "beta"] {
            let p = g.fx.root().join(format!("app/providers/{r}.sh"));
            let mut text = fs::read_to_string(&p).unwrap();
            text.push_str(WORK_HOOK);
            fs::write(&p, text).unwrap();
        }
        g
    }

    /// `~/repo`, as git names it.
    pub fn repo(&self) -> PathBuf {
        fs::canonicalize(self.fx.root().join("repo")).unwrap()
    }

    /// The worktree of `key`.
    pub fn worktree(&self, key: &str) -> PathBuf {
        self.repo().join(".ai-worktrees").join(key)
    }

    /// `git -C ~/repo <args>`, stdout trimmed.
    pub fn git(&self, args: &[&str]) -> String {
        super::launcher::git_in(&self.repo(), args)
    }

    /// The subjects of the commits `branch` has on top of `main`, oldest
    /// first.
    pub fn commits(&self, branch: &str) -> Vec<String> {
        let range = format!("main..{branch}");
        let log = self.git(&["log", "--reverse", "--format=%s", &range]);
        log.lines().map(str::to_owned).collect()
    }

    /// The files of `branch`'s tip.
    pub fn files(&self, branch: &str) -> Vec<String> {
        let log = self.git(&["ls-tree", "-r", "--name-only", branch]);
        log.lines().map(str::to_owned).collect()
    }

    /// `git status --porcelain` of the worktree of `key`.
    pub fn status(&self, key: &str) -> String {
        super::launcher::git_in(&self.worktree(key), &["status", "--porcelain"])
    }

    /// The stdout and stderr of the last sweep.
    pub fn last_output(&self) -> (String, String) {
        self.outputs.borrow().last().cloned().unwrap_or_default()
    }

    /// One unattended sweep, then the run of what it claimed.
    pub fn sweep_once(&self) -> SweepOutcome {
        let spawner = Queue::default();
        let deps = SweepDeps {
            sessions: &NoSessions,
            notifier: &Silent,
            spawner: &spawner,
            prune: &prune_isolated_worktrees,
            now: fake_now,
            lock_wait: Duration::from_secs(5),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let outcome = sweep(&self.ctx, &SweepArgs::default(), &deps, &mut out, &mut err);
        let n = self.sweeps.get();
        self.sweeps.set(n + 1);
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
        self.outputs.borrow_mut().push((text(out), text(err)));
        // The sweep has returned: the inbox lock is released.
        for c in spawner.0.take() {
            let outcome = self.run(&c);
            self.events.borrow_mut().push(Event {
                sweep: n,
                task: ai_core::queue::task_name(&c.task_file),
                runner: c.runner.clone(),
                outcome,
            });
        }
        outcome
    }

    /// `ai-task --run <file> --runner <runner>`, as the tmux line starts it.
    pub fn run(&self, c: &Claimed) -> RunOutcome {
        let now = || fake_now().1;
        let deps = RunDeps {
            notifier: &self.notifications,
            proposals: &Drafter(self),
            grader: &ai_core::run::grader::InProcess,
            now: &now,
            local_time: &local_time,
            project_lock_wait: Some(Duration::from_secs(5)),
            checkpoint: &|| {},
        };
        let args = RunArgs {
            task_file: &c.task_file,
            runner_flag: Some(&c.runner),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        run(&self.ctx, &args, &deps, &mut out, &mut err)
    }

    /// Sweeps until one claims nothing, one fake minute apart. Returns that
    /// idle outcome.
    pub fn drive(&self) -> SweepOutcome {
        for _ in 0..MAX_SWEEPS {
            let o = self.sweep_once();
            advance(1);
            match o {
                SweepOutcome::Claimed(_) => {}
                SweepOutcome::NothingEligible | SweepOutcome::EmptyInbox => return o,
                other => panic!("unexpected sweep outcome: {other:?}"),
            }
        }
        panic!("no idle sweep after {MAX_SWEEPS} sweeps");
    }

    pub fn events(&self) -> Vec<(String, RunOutcome)> {
        self.events
            .borrow()
            .iter()
            .map(|e| (e.task.clone(), e.outcome.clone()))
            .collect()
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.fx.tasks().join(rel)
    }

    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.path(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    /// File names in `done/`, sorted.
    pub fn done(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.path("done"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    /// `(timestamp, task)` of every archived `<ts>_<task>.task.md`, sorted.
    pub fn archived(&self) -> Vec<(String, String)> {
        self.done()
            .iter()
            .filter_map(|f| f.strip_suffix(".task.md"))
            .map(|s| (s[..16].to_owned(), s[17..].to_owned()))
            .collect()
    }

    /// The prompts of the stub's work calls (the grader's prompt carries
    /// the verdict instructions).
    pub fn work_prompts(&self) -> Vec<String> {
        self.fx
            .calls()
            .iter()
            .map(|c| String::from_utf8_lossy(&c.prompt).into_owned())
            .filter(|p| !p.contains("VERDICT: PASS"))
            .collect()
    }

    pub fn no_state_files(&self) {
        let left: Vec<_> = fs::read_dir(self.path("run"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(left.is_empty(), "run/ not empty: {left:?}");
    }
}

pub fn completed() -> RunOutcome {
    RunOutcome::Completed {
        grade_only: false,
        agent_status: 0,
    }
}
