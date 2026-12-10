//! The launcher sweep: claim, dry run, blocked-chain report (`ai-task`
//! launcher mode, l.1274-1691). In-process, with fake sessions, notifier and
//! spawner.
mod support;

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::locks::lock_exclusive;
use ai_core::notify::Notifier;
use ai_core::picker::{Invocation, Sessions, session_name};
use ai_core::sweep::*;
use ai_core::tree::Tree;
use chrono::{NaiveDate, NaiveDateTime};
use pretty_assertions::assert_eq;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

const NOOPS: &str = "ai_run() { :; }\nai_json_text() { :; }\nai_usage_table() { :; }\nai_is_auth_failure() { :; }\nai_model_alias() { :; }\nai_preamble_extra() { :; }\n";

const STARTED: &str = "2026-12-06 09:41:07";

fn fixed_now() -> (SystemTime, NaiveDateTime) {
    let t = NaiveDate::from_ymd_opt(2026, 12, 6)
        .unwrap()
        .and_hms_opt(9, 41, 7)
        .unwrap();
    (SystemTime::now(), t)
}

#[derive(Default)]
struct FakeSessions(HashSet<String>);
impl Sessions for FakeSessions {
    fn is_live(&self, s: &str) -> bool {
        self.0.contains(s)
    }
}

#[derive(Default)]
struct RecordingNotifier(RefCell<Vec<(String, String)>>);
impl Notifier for RecordingNotifier {
    fn critical(&self, title: &str, body: &str) {
        self.0.borrow_mut().push((title.into(), body.into()));
    }
    fn normal(&self, title: &str, body: &str) {
        self.0.borrow_mut().push((title.into(), body.into()));
    }
}

/// A stdout the spawner can peek at.
#[derive(Clone, Default)]
struct SharedBuf(Rc<RefCell<Vec<u8>>>);
impl Write for SharedBuf {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl SharedBuf {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.borrow()).into_owned()
    }
}

/// Records each claim, the stdout printed before it, and checks the inbox
/// lock is already released when it is called.
struct RecordingSpawner {
    calls: RefCell<Vec<Claimed>>,
    out_at_spawn: RefCell<Vec<String>>,
    out: SharedBuf,
    lock: PathBuf,
}
impl Spawner for RecordingSpawner {
    fn spawn(&self, c: &Claimed) -> io::Result<()> {
        // A short wait, not a single try: a bash forked by another test
        // thread can carry the lock descriptor for an instant before exec.
        assert!(
            lock_exclusive(&self.lock, Duration::from_secs(2)).is_ok(),
            "inbox lock still held while spawning"
        );
        self.calls.borrow_mut().push(c.clone());
        self.out_at_spawn.borrow_mut().push(self.out.text());
        Ok(())
    }
}

struct FailingSpawner;
impl Spawner for FailingSpawner {
    fn spawn(&self, _: &Claimed) -> io::Result<()> {
        Err(io::Error::other("no tmux server"))
    }
}

struct Env {
    d: tempfile::TempDir,
    ctx: Ctx,
    n: u64,
    sessions: FakeSessions,
    notifier: RecordingNotifier,
    spawner: RecordingSpawner,
    out: SharedBuf,
    pruned: Cell<u32>,
    lock_wait: Duration,
}

struct Run {
    outcome: SweepOutcome,
    stdout: String,
    stderr: String,
}

fn env_with(cfg: &str) -> Env {
    let d = tempfile::tempdir().unwrap();
    let tree = Tree::new(d.path().join("tasks"));
    fs::create_dir_all(tree.inbox()).unwrap();
    let prov = d.path().join("providers");
    fs::create_dir_all(&prov).unwrap();
    for r in ["alpha", "beta"] {
        fs::write(prov.join(format!("{r}.sh")), NOOPS).unwrap();
    }
    let home = d.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let out = SharedBuf::default();
    Env {
        spawner: RecordingSpawner {
            calls: RefCell::default(),
            out_at_spawn: RefCell::default(),
            out: out.clone(),
            lock: tree.inbox_lock(),
        },
        ctx: Ctx {
            cfg: Config::parse(cfg, &home),
            tree,
            providers_dir: Some(prov),
            cli_path: None,
            home,
        },
        d,
        n: 0,
        sessions: FakeSessions::default(),
        notifier: RecordingNotifier::default(),
        out,
        pruned: Cell::new(0),
        lock_wait: Duration::from_secs(30),
    }
}

fn env() -> Env {
    env_with("default_runner=alpha\n")
}

impl Env {
    fn tasks(&self) -> &Path {
        &self.ctx.tree.root
    }

    fn task(&mut self, name: &str, runner: Option<&str>, extra: &str) -> PathBuf {
        let mut body = format!("# {name}\n");
        if let Some(r) = runner {
            body.push_str(&format!("\n## Runner\n{r}\n"));
        }
        body.push_str(extra);
        let p = self.ctx.tree.inbox().join(format!("{name}.md"));
        fs::write(&p, body).unwrap();
        self.n += 1;
        let m = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + self.n * 10);
        fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(m)
            .unwrap();
        p
    }

    fn precond(&mut self, name: &str, command: &str) -> PathBuf {
        self.task(
            name,
            Some("beta"),
            &format!("\n## Precondition\n{command}\n\n## Tasks\n1. work\n"),
        )
    }

    fn sweep_with(&self, args: SweepArgs, spawner: &dyn Spawner) -> Run {
        self.sweep_full(args, &self.sessions, spawner)
    }

    fn sweep_full(&self, args: SweepArgs, sessions: &dyn Sessions, spawner: &dyn Spawner) -> Run {
        let mut out = self.out.clone();
        let (outcome, stderr) = self.sweep_to(args, sessions, spawner, &mut out);
        Run {
            outcome,
            stdout: self.out.text(),
            stderr,
        }
    }

    fn sweep_to(
        &self,
        args: SweepArgs,
        sessions: &dyn Sessions,
        spawner: &dyn Spawner,
        out: &mut dyn Write,
    ) -> (SweepOutcome, String) {
        self.out.0.borrow_mut().clear();
        let mut err = Vec::new();
        let prune =
            |_: &Ctx, _: &mut dyn Write, _: &mut dyn Write| self.pruned.set(self.pruned.get() + 1);
        let deps = SweepDeps {
            sessions,
            notifier: &self.notifier,
            spawner,
            prune: &prune,
            now: fixed_now,
            lock_wait: self.lock_wait,
        };
        let outcome = sweep(&self.ctx, &args, &deps, out, &mut err);
        (outcome, String::from_utf8(err).unwrap())
    }

    /// An automatic sweep with its own `prune` hook and clock.
    fn sweep_clocked(
        &self,
        prune: &dyn Fn(&Ctx, &mut dyn Write, &mut dyn Write),
        now: fn() -> (SystemTime, NaiveDateTime),
    ) -> SweepOutcome {
        let deps = SweepDeps {
            sessions: &self.sessions,
            notifier: &self.notifier,
            spawner: &self.spawner,
            prune,
            now,
            lock_wait: self.lock_wait,
        };
        let mut out = self.out.clone();
        sweep(
            &self.ctx,
            &SweepArgs::default(),
            &deps,
            &mut out,
            &mut Vec::new(),
        )
    }

    fn sweep(&self, runner: Option<&str>, task: Option<&Path>, dry_run: bool) -> Run {
        let args = SweepArgs {
            runner_flag: runner,
            task,
            task_display: None,
            dry_run,
        };
        self.sweep_with(args, &self.spawner)
    }

    fn notes(&self) -> Vec<(String, String)> {
        self.notifier.0.borrow().clone()
    }

    fn calls(&self) -> Vec<Claimed> {
        self.spawner.calls.borrow().clone()
    }
}

fn three_lines(tasks: &Path, name: &str, session: &str, runner: &str) -> String {
    format!(
        "Task '{name}' started in tmux session '{session}' (runner: {runner}).\nMonitor : tmux attach -t {session}\nResult  : {}/done/*_{name}.md\n",
        tasks.display()
    )
}

#[test]
fn exit_codes() {
    let c = Claimed {
        task_file: "/t/run/a.md".into(),
        runner: "alpha".into(),
        session: "ai-alpha-a".into(),
    };
    let zero = [
        SweepOutcome::Claimed(c.clone()),
        SweepOutcome::CooldownSkip,
        SweepOutcome::LockBusy,
        SweepOutcome::DryRun {
            picked: Some("/t/inbox/a.md".into()),
        },
    ];
    for o in &zero {
        assert_eq!(exit_code(o), 0, "{o:?}");
    }
    let one = [
        SweepOutcome::SpawnFailed(c),
        SweepOutcome::DryRun { picked: None },
        SweepOutcome::Blocked,
        SweepOutcome::NoRunner,
        SweepOutcome::NothingEligible,
        SweepOutcome::EmptyInbox,
        SweepOutcome::Refused,
        SweepOutcome::BadArgs,
    ];
    for o in &one {
        assert_eq!(exit_code(o), 1, "{o:?}");
    }
}

#[test]
fn automatic_dispatch_records_and_passes_task_runner() {
    let mut e = env();
    let task = e.task("first", Some("beta"), "");
    let dry = e.sweep(None, None, true);
    assert_eq!(
        dry.stdout,
        format!("runner: beta\nwould claim: {}\n", task.display())
    );
    assert_eq!(
        dry.outcome,
        SweepOutcome::DryRun {
            picked: Some(task.clone())
        }
    );
    assert_eq!(exit_code(&dry.outcome), 0);
    assert!(task.exists());
    assert_eq!(e.pruned.get(), 0, "a dry run prunes nothing");
    assert!(e.calls().is_empty());

    let r = e.sweep(None, None, false);
    let claimed = Claimed {
        task_file: e.tasks().join("run/first.md"),
        runner: "beta".into(),
        session: "ai-beta-first".into(),
    };
    assert_eq!(r.outcome, SweepOutcome::Claimed(claimed.clone()));
    assert_eq!(exit_code(&r.outcome), 0);
    assert!(!task.exists());
    assert_eq!(
        fs::read_to_string(e.tasks().join("run/first.state")).unwrap(),
        format!("task=first\nrunner=beta\nsession=ai-beta-first\nstarted={STARTED}\n")
    );
    assert_eq!(e.calls(), vec![claimed]);
    assert_eq!(e.pruned.get(), 1);
    let lines = three_lines(e.tasks(), "first", "ai-beta-first", "beta");
    assert!(r.stdout.ends_with(&lines), "{}", r.stdout);
    assert!(
        !e.spawner.out_at_spawn.borrow()[0].contains("started in tmux"),
        "the started lines print only after the spawn"
    );
    assert_eq!(r.stderr, "");
}

#[test]
fn named_task_does_not_need_valid_default_and_allows_override() {
    let mut e = env_with("default_runner=missing\n");
    let task = e.task("first", Some("beta"), "");
    assert!(e.sweep(None, None, true).stdout.contains("runner: beta"));
    let r = e.sweep(Some("alpha"), Some(&task), false);
    assert_eq!(exit_code(&r.outcome), 0, "{}", r.stderr);
    let state = fs::read_to_string(e.tasks().join("run/first.state")).unwrap();
    assert!(state.contains("runner=alpha"), "{state}");
    assert_eq!(e.calls()[0].session, "ai-alpha-first");
}

#[test]
fn named_task_runs_with_a_warning() {
    let mut e = env();
    let task = e.precond("first", "false");
    let r = e.sweep(None, Some(&task), false);
    assert_eq!(exit_code(&r.outcome), 0, "{}", r.stderr);
    assert_eq!(
        r.stderr,
        "Warning: ## Precondition fails for first.md; running anyway because it was named.\n  command: false\n  exit: 1\n"
    );
    assert!(e.tasks().join("run/first.state").exists());
    assert!(e.notes().is_empty());
}

#[test]
fn failing_precondition_waits_and_next_is_claimed() {
    let mut e = env();
    let flag = e.d.path().join("secret");
    let waiting = e.precond("first", &format!("test -f {}", flag.display()));
    let before = fs::read_to_string(&waiting).unwrap();
    let second = e.task("second", Some("beta"), "");
    let r = e.sweep(None, None, false);
    assert_eq!(exit_code(&r.outcome), 0, "{}", r.stderr);
    assert!(r.stdout.starts_with("Waiting on precondition: first (1)\n"));
    assert!(!second.exists());
    assert_eq!(fs::read_to_string(&waiting).unwrap(), before);
    let state = e.ctx.tree.precondition();
    let marker = fs::read_to_string(state.join("first")).unwrap();
    assert!(marker.contains(&format!("command: test -f {}", flag.display())));
    assert!(marker.contains("exit: 1"));
    let since = marker.lines().next().unwrap().to_owned();
    assert_eq!(e.notes().len(), 1);

    let r = e.sweep(None, None, false);
    assert_eq!(r.outcome, SweepOutcome::NothingEligible);
    let marker = fs::read_to_string(state.join("first")).unwrap();
    assert_eq!(marker.lines().next().unwrap(), since);
    assert_eq!(e.notes().len(), 1);

    fs::write(&flag, "").unwrap();
    let r = e.sweep(None, None, false);
    assert!(
        r.stdout
            .contains("Precondition met, task claimable again: first"),
        "{}",
        r.stdout
    );
    assert!(!state.join("first").exists());
    assert!(!waiting.exists());
}

/// bash runs under `set -e`: a precondition pass that fails partway stops
/// the launcher, it never claims a task that was not checked.
#[test]
fn precondition_pass_error_refuses() {
    let mut e = env();
    let waiting = e.precond("first", "false");
    fs::write(e.ctx.tree.precondition(), "not a directory").unwrap();
    let r = e.sweep(None, None, false);
    assert_eq!(r.outcome, SweepOutcome::Refused, "{}", r.stdout);
    assert_eq!(exit_code(&r.outcome), 1);
    assert!(r.stderr.starts_with("ai-task: "), "{}", r.stderr);
    assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
    assert!(waiting.exists());
    assert!(e.calls().is_empty());
    assert_eq!(e.pruned.get(), 0);
    assert!(!e.ctx.tree.inbox_lock().exists(), "refused before the lock");
}

/// The marker the precondition pass writes is the one the picker reads, for
/// every name: raw bytes, and a file named exactly `.md` keeps its name
/// (`basename .md .md` is `.md`).
#[test]
fn non_utf8_name_with_failing_precondition_waits() {
    use std::os::unix::ffi::OsStrExt;
    let e = env();
    let stem = OsStr::from_bytes(b"caf\xe9");
    let mut file = stem.to_owned();
    file.push(".md");
    let p = e.ctx.tree.inbox().join(&file);
    let body = "# x\n\n## Runner\nbeta\n\n## Precondition\nfalse\n";
    if let Err(err) = fs::write(&p, body) {
        eprintln!("skipped: this filesystem rejects non-UTF-8 file names ({err})");
        return;
    }
    for _ in 0..2 {
        let r = e.sweep(None, None, false);
        assert_eq!(r.outcome, SweepOutcome::NothingEligible, "{}", r.stderr);
        assert!(p.exists());
        assert!(e.ctx.tree.precondition().join(stem).is_file());
    }
    // stdout carries the raw name, like bash's echo.
    let raw = e.out.0.borrow().clone();
    assert!(raw.starts_with(b"Waiting on precondition: caf\xe9 (1)\n"));
    assert!(e.calls().is_empty());
    assert_eq!(e.notes().len(), 1, "the marker survives the cleanup");
}

#[test]
fn file_named_dot_md_with_failing_precondition_waits() {
    let e = env();
    let p = e.ctx.tree.inbox().join(".md");
    fs::write(&p, "# x\n\n## Runner\nbeta\n\n## Precondition\nfalse\n").unwrap();
    for _ in 0..2 {
        let r = e.sweep(None, None, false);
        assert_eq!(r.outcome, SweepOutcome::NothingEligible, "{}", r.stderr);
        assert!(
            r.stdout.starts_with("Waiting on precondition: .md (1)\n"),
            "{}",
            r.stdout
        );
        assert!(p.exists());
        assert!(e.ctx.tree.precondition().join(".md").is_file());
    }
    assert!(e.calls().is_empty());
    assert_eq!(e.notes().len(), 1);
}

/// A stdout that refuses every write.
struct BrokenOut;
impl Write for BrokenOut {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn dry_run_precondition_pass_error_refuses() {
    let mut e = env();
    e.precond("first", "false");
    e.task("second", None, "");
    let args = SweepArgs {
        runner_flag: None,
        task: None,
        task_display: None,
        dry_run: true,
    };
    let (outcome, stderr) = e.sweep_to(args, &e.sessions, &e.spawner, &mut BrokenOut);
    assert_eq!(outcome, SweepOutcome::Refused);
    assert_eq!(exit_code(&outcome), 1);
    assert!(stderr.starts_with("ai-task: "), "{stderr}");
}

#[test]
fn dry_run_writes_no_status_file() {
    let mut e = env();
    e.precond("first", "false");
    let r = e.sweep(None, None, true);
    assert_eq!(
        r.stdout,
        "Waiting on precondition: first (1)\nrunner: automatic\nwould claim: (nothing eligible)\n"
    );
    assert_eq!(r.outcome, SweepOutcome::DryRun { picked: None });
    assert_eq!(exit_code(&r.outcome), 1);
    let state = e.ctx.tree.precondition();
    assert!(!(state.exists() && fs::read_dir(&state).unwrap().next().is_some()));
    assert!(e.notes().is_empty());
    assert!(!e.ctx.tree.inbox_lock().exists(), "a dry run takes no lock");
}

#[test]
fn blocked_dependency_is_not_checked() {
    let mut e = env();
    let probe = e.d.path().join("probe");
    e.task(
        "first",
        Some("beta"),
        &format!(
            "\n## Depends-on\nmissing\n\n## Precondition\ntouch {}\n",
            probe.display()
        ),
    );
    e.sweep(None, None, true);
    assert!(!probe.exists());
}

#[test]
fn explicit_runner_in_cooldown() {
    let mut e = env();
    let task = e.task("first", Some("alpha"), "");
    let marker = e.tasks().join(".auth-cooldown-alpha");
    fs::write(&marker, "").unwrap();
    let r = e.sweep(Some("alpha"), None, false);
    assert_eq!(
        r.stdout,
        format!(
            "Auth cooldown active for runner 'alpha' (last failure < 30m ago). Skipping.\nRe-authenticate, then run a task manually or: rm {}\n",
            marker.display()
        )
    );
    assert_eq!(r.outcome, SweepOutcome::CooldownSkip);
    assert_eq!(exit_code(&r.outcome), 0);
    assert!(task.exists());
}

thread_local! {
    /// How far `moving_now` is ahead of `fixed_now`.
    static AHEAD: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// `fixed_now`, moved forward by `AHEAD`, the system time included.
fn moving_now() -> (SystemTime, NaiveDateTime) {
    let (t, n) = fixed_now();
    let d = AHEAD.get();
    (t + d, n + chrono::Duration::from_std(d).unwrap())
}

/// The clock is read again once the inbox lock is held (the 1b-1
/// hand-off): prune can take a while, and bash's `started=` (`date`) and
/// the picker's cooldown (`find -mmin`) run under the lock. Here prune
/// moves the clock two minutes, which ends beta's cooldown: the task is
/// claimed, and `started=` shows the later time.
#[test]
fn clock_read_again_after_prune_and_lock() {
    let mut e = env();
    AHEAD.set(Duration::ZERO);
    e.task("late", Some("beta"), "");
    let marker = e.tasks().join(".auth-cooldown-beta");
    fs::write(&marker, "").unwrap();
    // 29 of the 30 minutes are over.
    let failed = SystemTime::now() - Duration::from_secs(29 * 60);
    fs::File::options()
        .write(true)
        .open(&marker)
        .unwrap()
        .set_modified(failed)
        .unwrap();
    let prune = |_: &Ctx, _: &mut dyn Write, _: &mut dyn Write| AHEAD.set(Duration::from_secs(120));
    let outcome = e.sweep_clocked(&prune, moving_now);
    assert!(
        matches!(&outcome, SweepOutcome::Claimed(c) if c.runner == "beta"),
        "{outcome:?}"
    );
    assert_eq!(
        fs::read_to_string(e.tasks().join("run/late.state")).unwrap(),
        "task=late\nrunner=beta\nsession=ai-beta-late\nstarted=2026-12-06 09:43:07\n"
    );
}

#[test]
fn lock_busy() {
    let mut e = env();
    e.lock_wait = Duration::from_secs(1);
    let task = e.task("first", None, "");
    let _held = lock_exclusive(&e.ctx.tree.inbox_lock(), Duration::ZERO).unwrap();
    let r = e.sweep(None, None, false);
    assert_eq!(
        r.stdout,
        "Another launcher is holding the inbox lock (waited 1s). Skipping.\n"
    );
    assert_eq!(r.outcome, SweepOutcome::LockBusy);
    assert_eq!(exit_code(&r.outcome), 0);
    assert!(task.exists());
    assert!(e.calls().is_empty());
}

/// dead (parent in review/), queued (same), lost (missing), waiter (on a
/// queued task), other (another runner, under `--runner alpha`).
fn blocked_tree(e: &mut Env) {
    fs::create_dir_all(e.ctx.tree.review()).unwrap();
    fs::write(e.ctx.tree.review().join("parent.md"), "# parent\n").unwrap();
    e.task("dead", None, "\n## Depends-on\nparent\n");
    e.task("lost", None, "\n## Depends-on\nghost.md\n");
    e.task("queued", None, "\n## Depends-on\nparent\n");
    e.task("waiter", None, "\n## Depends-on\nqueued\n");
    e.task("other", Some("beta"), "");
}

const DEAD_BLOCKS: &str = "Dead dependency chains (dependency failed to review/):
  - dead → dep 'parent' is in review/ (failed)
  - queued → dep 'parent' is in review/ (failed)
Clear one with: ai-task --unblock <parent-slug> (after fixing the parent).
Missing dependencies (slug was never created):
  - lost → dep 'ghost' is not in inbox/, run/, done/, or review/
";

#[test]
fn nothing_eligible_full_report() {
    let mut e = env();
    blocked_tree(&mut e);
    let r = e.sweep(Some("alpha"), None, false);
    let inbox = e.ctx.tree.inbox();
    let expected = format!(
        "Nothing runnable for runner 'alpha' among 5 task(s) in {}.
Belongs to another runner (left untouched):
  - other → runner 'beta'
{DEAD_BLOCKS}Waiting on other queued tasks:
  - waiter → dep 'queued' (inbox)
",
        inbox.display()
    );
    assert_eq!(r.stdout, expected);
    assert_eq!(r.outcome, SweepOutcome::NothingEligible);
    assert_eq!(exit_code(&r.outcome), 1);
    let title = "ai-task [alpha]: Tasks Permanently Blocked".to_owned();
    assert_eq!(
        e.notes(),
        vec![
            (
                title.clone(),
                "One or more inbox tasks depend on a task that failed to review/.".into()
            ),
            (
                title,
                "One or more inbox tasks depend on a task that does not exist.".into()
            ),
        ]
    );

    // Dead-only never notifies, even when handed a notifier.
    let n = RecordingNotifier::default();
    let mut out = Vec::new();
    let inv = Invocation {
        runner: Some("alpha"),
    };
    report_blocked_chains(&e.ctx, &inv, ReportMode::DeadOnly, Some(&n), &mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), DEAD_BLOCKS);
    assert!(n.0.borrow().is_empty());

    // After a claim, the sweep reports the dead-only blocks, silently.
    e.task("ready", None, "");
    let r = e.sweep(Some("alpha"), None, false);
    assert_eq!(
        r.stdout,
        format!(
            "{DEAD_BLOCKS}{}",
            three_lines(e.tasks(), "ready", "ai-alpha-ready", "alpha")
        )
    );
    assert_eq!(e.notes().len(), 2);
}

#[test]
fn cycle_hint() {
    let mut e = env();
    e.task("a", None, "\n## Depends-on\nb\n");
    e.task("b", None, "\n## Depends-on\na\n");
    let r = e.sweep(None, None, false);
    assert_eq!(
        r.stdout,
        format!(
            "Nothing runnable among 2 task(s) in {} (checked each task's runner).
Waiting on other queued tasks:
  - a → dep 'b' (inbox)
  - b → dep 'a' (inbox)
No runnable root: every task waits on another still-queued task (possible cycle).
",
            e.ctx.tree.inbox().display()
        )
    );
    assert_eq!(
        e.notes(),
        vec![(
            "ai-task [automatic]: Tasks Permanently Blocked".into(),
            "Inbox has no runnable root (possible dependency cycle).".into()
        )]
    );
}

#[test]
fn odd_file_names() {
    let mut e = env();
    let names = ["a b", "-x", "ç"];
    let mut bodies = Vec::new();
    for n in names {
        let p = e.task(n, None, "body\n");
        bodies.push(fs::read(&p).unwrap());
    }
    for (i, n) in names.iter().enumerate() {
        let r = e.sweep(None, None, false);
        let session = session_name("alpha", n);
        let file = e.tasks().join(format!("run/{n}.md"));
        assert_eq!(
            r.outcome,
            SweepOutcome::Claimed(Claimed {
                task_file: file.clone(),
                runner: "alpha".into(),
                session: session.clone(),
            }),
            "{}",
            r.stderr
        );
        assert_eq!(fs::read(&file).unwrap(), bodies[i]);
        let state = fs::read_to_string(e.tasks().join(format!("run/{n}.state"))).unwrap();
        assert!(state.starts_with(&format!("task={n}\nrunner=alpha\nsession={session}\n")));
    }
    assert_eq!(session_name("alpha", "ç"), "ai-alpha---");
    assert_eq!(e.sweep(None, None, false).outcome, SweepOutcome::EmptyInbox);
}

#[test]
fn task_vanishing_before_move() {
    let e = env();
    let src = e.ctx.tree.inbox().join("gone.md");
    let dest = e.d.path().join("dest.md");
    assert!(claim_move(&src, &dest).is_err());
    assert!(!dest.exists());

    let r = e.sweep(None, Some(&src), false);
    assert_eq!(
        r.stderr,
        format!("Task file not found: {}\n", src.display())
    );
    assert_eq!(r.outcome, SweepOutcome::Refused);
    assert_eq!(exit_code(&r.outcome), 1);
    assert!(!e.tasks().join("run/gone.state").exists());
    assert!(e.calls().is_empty());
}

/// The session check is the picker's last step before it returns the file:
/// a task removed there vanishes between the selection and the move.
struct VanishingSessions(PathBuf);
impl Sessions for VanishingSessions {
    fn is_live(&self, _: &str) -> bool {
        let _ = fs::remove_file(&self.0);
        false
    }
}

#[test]
fn task_vanishing_between_selection_and_move() {
    let mut e = env();
    let src = e.task("gone", None, "");
    let args = SweepArgs {
        runner_flag: None,
        task: None,
        task_display: None,
        dry_run: false,
    };
    let r = e.sweep_full(args, &VanishingSessions(src.clone()), &e.spawner);
    let dest = e.tasks().join("run/gone.md");
    assert_eq!(r.outcome, SweepOutcome::Refused, "{}", r.stderr);
    assert_eq!(exit_code(&r.outcome), 1);
    let prefix = format!(
        "mv: cannot move '{}' to '{}': ",
        src.display(),
        dest.display()
    );
    assert!(r.stderr.starts_with(&prefix), "{}", r.stderr);
    assert_eq!(r.stderr.lines().count(), 1, "{}", r.stderr);
    assert!(!dest.exists());
    assert!(!e.tasks().join("run/gone.state").exists());
    assert!(e.calls().is_empty());
}

#[test]
fn spawn_failure() {
    let mut e = env();
    e.task("first", None, "");
    let args = SweepArgs {
        runner_flag: None,
        task: None,
        task_display: None,
        dry_run: false,
    };
    let r = e.sweep_with(args, &FailingSpawner);
    let file = e.tasks().join("run/first.md");
    assert_eq!(
        r.outcome,
        SweepOutcome::SpawnFailed(Claimed {
            task_file: file.clone(),
            runner: "alpha".into(),
            session: "ai-alpha-first".into(),
        })
    );
    assert_eq!(exit_code(&r.outcome), 1);
    assert!(!r.stdout.contains("started in tmux"), "{}", r.stdout);
    assert!(file.exists());
    assert!(e.tasks().join("run/first.state").exists());
}

#[test]
fn dry_run_with_task_argument() {
    let mut e = env();
    let task = e.task("first", None, "");
    let r = e.sweep(None, Some(&task), true);
    assert_eq!(r.stderr, "--dry-run does not take a task file argument\n");
    assert_eq!(r.outcome, SweepOutcome::BadArgs);
    assert_eq!(exit_code(&r.outcome), 1);
    assert!(task.exists());
}

#[test]
fn empty_inbox() {
    let e = env();
    fs::remove_dir_all(e.tasks()).unwrap();
    let r = e.sweep(None, None, false);
    assert_eq!(
        r.stdout,
        format!(
            "Usage: ai-task [--runner NAME] [task.md]\nNo .md task file found in {}\n",
            e.ctx.tree.inbox().display()
        )
    );
    assert_eq!(r.outcome, SweepOutcome::EmptyInbox);
    assert_eq!(exit_code(&r.outcome), 1);
    for d in ["inbox", "run", "done", "review", ".locks"] {
        assert!(e.tasks().join(d).is_dir(), "{d}");
    }
}

#[test]
fn invalid_runner_flag_is_refused() {
    let mut e = env();
    e.task("first", None, "");
    let r = e.sweep(Some("Bad!"), None, false);
    assert_eq!(
        r.stderr,
        "load_provider: invalid runner name 'bad!' (expected [a-z0-9_-]+)\n"
    );
    assert_eq!(r.outcome, SweepOutcome::Refused);
    // Checked before the dry-run argument rule, like bash.
    let task = e.ctx.tree.inbox().join("first.md");
    let r = e.sweep(Some("Bad!"), Some(&task), true);
    assert_eq!(r.outcome, SweepOutcome::Refused);
    // A flag that normalises to nothing is refused silently.
    let r = e.sweep(Some(" \t"), None, false);
    assert_eq!(
        (r.outcome, r.stdout, r.stderr),
        (SweepOutcome::Refused, String::new(), String::new())
    );
}

#[test]
fn named_task_blocked_no_runner_and_live_session() {
    let mut e = env_with("");
    fs::create_dir_all(e.ctx.tree.run()).unwrap();
    fs::write(e.ctx.tree.run().join("parent.md"), "# parent\n").unwrap();
    let child = e.task("child", Some("alpha"), "\n## Depends-on\nparent.md\n");
    let r = e.sweep(None, Some(&child), false);
    assert_eq!(
        r.stdout,
        "Task blocked: depends on 'parent' which is not yet in done/.\n"
    );
    assert_eq!(r.outcome, SweepOutcome::Blocked);
    assert!(child.exists());

    let bare = e.task("bare", None, "");
    let r = e.sweep(None, Some(&bare), false);
    assert_eq!(
        r.stderr,
        format!(
            "No runner for '{}': no ## Runner section and no default_runner in config.\n",
            bare.display()
        )
    );
    assert_eq!(r.outcome, SweepOutcome::NoRunner);
    assert_eq!(exit_code(&r.outcome), 1);

    let busy = e.task("busy", Some("beta"), "");
    e.sessions.0.insert("ai-beta-busy".into());
    let r = e.sweep(None, Some(&busy), false);
    assert_eq!(
        r.stderr,
        "Session 'ai-beta-busy' already running. Attach: tmux attach -t ai-beta-busy\n"
    );
    assert_eq!(r.outcome, SweepOutcome::Refused);
    assert!(busy.exists());
}

#[test]
fn named_task_already_in_run_is_not_moved() {
    let e = env();
    fs::create_dir_all(e.ctx.tree.run()).unwrap();
    let f = e.ctx.tree.run().join("again.md");
    fs::write(&f, "# again\n").unwrap();
    let r = e.sweep(None, Some(&f), false);
    assert_eq!(
        r.outcome,
        SweepOutcome::Claimed(Claimed {
            task_file: f.clone(),
            runner: "alpha".into(),
            session: "ai-alpha-again".into(),
        })
    );
    assert!(e.tasks().join("run/again.state").exists());
}

#[test]
fn write_run_state_format() {
    let d = tempfile::tempdir().unwrap();
    let tree = Tree::new(d.path());
    fs::create_dir_all(tree.run()).unwrap();
    write_run_state(&tree, "t", "alpha", "ai-alpha-t", fixed_now().1);
    assert_eq!(
        fs::read_to_string(tree.run().join("t.state")).unwrap(),
        format!("task=t\nrunner=alpha\nsession=ai-alpha-t\nstarted={STARTED}\n")
    );
    // A missing run/ is ignored, like bash's `2>/dev/null || true`.
    write_run_state(
        &Tree::new(d.path().join("nope")),
        "t",
        "a",
        "s",
        fixed_now().1,
    );
}

#[test]
fn task_argument_is_printed_as_typed() {
    let mut e = env_with("");
    let gone = e.ctx.tree.inbox().join("gone.md");
    let args = SweepArgs {
        runner_flag: None,
        task: Some(&gone),
        task_display: Some(OsStr::new("tasks/inbox/gone.md")),
        dry_run: false,
    };
    let r = e.sweep_with(args, &e.spawner);
    assert_eq!(r.stderr, "Task file not found: tasks/inbox/gone.md\n");
    assert_eq!(r.outcome, SweepOutcome::Refused);

    let bare = e.task("bare", None, "");
    let args = SweepArgs {
        task: Some(&bare),
        task_display: Some(OsStr::new("./inbox/bare.md")),
        ..SweepArgs::default()
    };
    let r = e.sweep_with(args, &e.spawner);
    assert_eq!(
        r.stderr,
        "No runner for './inbox/bare.md': no ## Runner section and no default_runner in config.\n"
    );
    assert_eq!(r.outcome, SweepOutcome::NoRunner);
}

fn source_file(dir: &Path) -> (PathBuf, SystemTime) {
    let src = dir.join("src.md");
    fs::write(&src, "body\n").unwrap();
    fs::set_permissions(&src, fs::Permissions::from_mode(0o640)).unwrap();
    let m = SystemTime::UNIX_EPOCH + Duration::from_secs(1_234_567);
    fs::File::options()
        .write(true)
        .open(&src)
        .unwrap()
        .set_modified(m)
        .unwrap();
    (src, m)
}

#[test]
fn copy_then_remove_keeps_bytes_mtime_and_mode() {
    let d = tempfile::tempdir().unwrap();
    let (src, m) = source_file(d.path());
    let dest = d.path().join("dest.md");
    copy_then_remove(&src, &dest).unwrap();
    assert!(!src.exists());
    assert_eq!(fs::read_to_string(&dest).unwrap(), "body\n");
    let md = fs::metadata(&dest).unwrap();
    assert_eq!(md.modified().unwrap(), m);
    assert_eq!(md.permissions().mode() & 0o777, 0o640);
}

#[test]
fn copy_then_remove_failures_leave_no_dest() {
    let d = tempfile::tempdir().unwrap();
    let dest = d.path().join("dest.md");
    assert!(copy_then_remove(&d.path().join("missing.md"), &dest).is_err());
    assert!(!dest.exists());

    // The source cannot be removed: the copy is undone, the source kept.
    if rustix::process::geteuid().is_root() {
        return; // root ignores directory permissions
    }
    let ro = d.path().join("ro");
    fs::create_dir(&ro).unwrap();
    let (src, _) = source_file(&ro);
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o555)).unwrap();
    let r = copy_then_remove(&src, &dest);
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(r.is_err());
    assert!(src.exists());
    assert!(!dest.exists());
}

#[test]
fn claim_move_falls_back_across_filesystems() {
    let d = tempfile::tempdir().unwrap();
    let (src, m) = source_file(d.path());
    let dest = d.path().join("dest.md");
    let exdev = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::CrossesDevices));
    claim_move_via(&src, &dest, &exdev).unwrap();
    assert!(!src.exists());
    assert_eq!(fs::metadata(&dest).unwrap().modified().unwrap(), m);

    // Any other rename error is returned as is, nothing copied.
    let (src, _) = source_file(d.path());
    let other = d.path().join("other.md");
    let denied = |_: &Path, _: &Path| Err(io::Error::from(io::ErrorKind::PermissionDenied));
    let e = claim_move_via(&src, &other, &denied).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    assert!(src.exists());
    assert!(!other.exists());
}
