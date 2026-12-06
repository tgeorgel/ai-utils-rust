//! G0 shared-project scenarios end to end (spec §7): unattended sweeps over
//! one tree, each claim run in-process by `run::run`, the `script.sh` stub
//! as every runner. Rust only.
//!
//! The test `Spawner` queues what the sweep claimed; the run starts once
//! `sweep` has returned, so the inbox lock is never held during a run (as
//! with the detached tmux session in production). The sweep and the run
//! read one fake clock: the wall clock plus an offset that moves one minute
//! per sweep (result files are named to the minute), and by
//! `auth_cooldown_min` when a test waits out a cooldown. It starts at the
//! wall clock because `run` stamps cooldown markers with the real time.
#[macro_use]
mod support;

use ai_core::ctx::Ctx;
use ai_core::notify::Notifier;
use ai_core::picker::Sessions;
use ai_core::run::{Deferral, Review, RunArgs, RunDeps, RunOutcome, run};
use ai_core::sweep::{Claimed, Spawner, SweepArgs, SweepDeps, SweepOutcome, sweep};
use ai_core::taskfile::retries_from_task;
use chrono::{DateTime, Local, NaiveDateTime};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use support::launcher::Fixture;
use support::run::{LogNotifier, Proposals};

/// Upper bound on sweeps per `drive`, so a bug cannot loop forever.
const MAX_SWEEPS: usize = 20;
const COOLDOWN_MIN: u64 = 5;

const WORK: (i32, Option<&str>, &str) = (0, None, "## Summary\ndone\n");
const PASS: (i32, Option<&str>, &str) = (0, None, "- [PASS] it works: yes\n\nVERDICT: PASS\n");
const FAIL: (i32, Option<&str>, &str) = (
    0,
    None,
    "- [FAIL] it works: no\n## Issues\n- x\nVERDICT: FAIL\n",
);
/// What `ai-eval` writes for `FAIL`, and the feedback appended to the task.
const FAIL_REPORT: &str = "- [FAIL] it works: no\n## Issues\n- x\nVERDICT: FAIL\n";
const AUTH_FAIL: (i32, Option<&str>, &str) = (0, None, "STUB-AUTH-FAIL");

thread_local! {
    /// The fake clock's lead over the wall clock. Per test thread: tests run
    /// in parallel, and `SweepDeps::now` is a plain `fn`.
    static OFFSET: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

fn fake_now() -> (SystemTime, NaiveDateTime) {
    let t = SystemTime::now() + OFFSET.get();
    (t, DateTime::<Local>::from(t).naive_local())
}

fn advance(minutes: u64) {
    OFFSET.set(OFFSET.get() + Duration::from_secs(minutes * 60));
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
struct Event {
    /// The sweep that claimed it, counted from 0 for the whole test.
    sweep: usize,
    task: String,
    runner: String,
    outcome: RunOutcome,
}

struct G0 {
    fx: Fixture,
    ctx: Ctx,
    sweeps: Cell<usize>,
    events: RefCell<Vec<Event>>,
    proposals: Proposals,
    notifications: LogNotifier,
}

impl G0 {
    /// A tree with `alpha` and `beta` as `script.sh` providers, the
    /// project `demo` (shared), and `config` after the common keys.
    fn new(config: &str, responses: &[(i32, Option<&str>, &str)]) -> G0 {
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
        let ctx = support::eval::ctx(&fx, &cfg);
        G0 {
            fx,
            ctx,
            sweeps: Cell::new(0),
            events: RefCell::new(Vec::new()),
            proposals: Proposals::default(),
            notifications: LogNotifier::default(),
        }
    }

    /// `inbox/<name>.md` in project `demo`: `extra` sections, then the
    /// work line and one acceptance criterion (so the grader is called).
    fn task(&self, name: &str, extra: &str, mtime: i64) -> String {
        let body = format!(
            "# {name}\n\n## Project\ndemo\n{extra}\nDo {name}.\n\n## Acceptance Criteria\n- it works\n"
        );
        self.fx.task(name, &body, mtime);
        body
    }

    /// One unattended sweep, then the run of what it claimed.
    fn sweep_once(&self) -> SweepOutcome {
        let spawner = Queue::default();
        let prune = |_: &mut dyn io::Write| {};
        let deps = SweepDeps {
            sessions: &NoSessions,
            notifier: &Silent,
            spawner: &spawner,
            prune: &prune,
            now: fake_now,
            lock_wait: Duration::from_secs(5),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let outcome = sweep(&self.ctx, &SweepArgs::default(), &deps, &mut out, &mut err);
        let n = self.sweeps.get();
        self.sweeps.set(n + 1);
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
    fn run(&self, c: &Claimed) -> RunOutcome {
        let now = || fake_now().1;
        let deps = RunDeps {
            notifier: &self.notifications,
            proposals: &self.proposals,
            now: &now,
            project_lock_wait: Some(Duration::from_secs(5)),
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
    fn drive(&self) -> SweepOutcome {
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

    fn events(&self) -> Vec<(String, RunOutcome)> {
        self.events
            .borrow()
            .iter()
            .map(|e| (e.task.clone(), e.outcome.clone()))
            .collect()
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.fx.tasks().join(rel)
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.path(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    /// File names in `done/`, sorted.
    fn done(&self) -> Vec<String> {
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
    fn archived(&self) -> Vec<(String, String)> {
        self.done()
            .iter()
            .filter_map(|f| f.strip_suffix(".task.md"))
            .map(|s| (s[..16].to_owned(), s[17..].to_owned()))
            .collect()
    }

    /// The prompts of the stub's work calls (the grader's prompt carries
    /// the verdict instructions).
    fn work_prompts(&self) -> Vec<String> {
        self.fx
            .calls()
            .iter()
            .map(|c| String::from_utf8_lossy(&c.prompt).into_owned())
            .filter(|p| !p.contains("VERDICT: PASS"))
            .collect()
    }

    fn no_state_files(&self) {
        let left: Vec<_> = fs::read_dir(self.path("run"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(left.is_empty(), "run/ not empty: {left:?}");
    }
}

fn completed() -> RunOutcome {
    RunOutcome::Completed {
        grade_only: false,
        agent_status: 0,
    }
}

#[test]
fn dependency_chain_runs_in_order() {
    let g = G0::new("", &[WORK, PASS, WORK, PASS, WORK, PASS]);
    // Oldest first would be c, then b: only the chain orders them.
    let a = g.task("a", "", 3_000);
    let b = g.task("b", "\n## Depends-on\na\n", 2_000);
    let c = g.task("c", "\n## Depends-on\nb\n", 1_000);

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events(),
        [
            ("a".into(), completed()),
            ("b".into(), completed()),
            ("c".into(), completed()),
        ]
    );
    let archived = g.archived();
    let order: Vec<&str> = archived.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(order, ["a", "b", "c"], "done/ pairs: {:?}", g.done());
    let stamps: std::collections::BTreeSet<_> = archived.iter().map(|(ts, _)| ts).collect();
    assert_eq!(stamps.len(), 3, "one minute per run: {archived:?}");
    for ((ts, name), body) in archived.iter().zip([&a, &b, &c]) {
        assert_eq!(g.read(&format!("done/{ts}_{name}.task.md")), *body);
        assert!(g.path(&format!("done/{ts}_{name}.md")).is_file());
    }
    let prompts = g.work_prompts();
    assert_eq!(prompts.len(), 3);
    for (p, name) in prompts.iter().zip(["a", "b", "c"]) {
        assert!(p.contains(&format!("Do {name}.")), "{name}: {p}");
    }
    let log = g.read("DONE.md");
    let at = |t: &str| log.find(&format!(" - {t}\n")).expect(t);
    assert!(at("a") < at("b") && at("b") < at("c"), "{log}");
    assert_eq!(log.matches("**Status:** completed\n").count(), 3);
    g.no_state_files();
}

#[test]
fn fail_retry_with_feedback_then_pass() {
    let g = G0::new("", &[WORK, FAIL, WORK, PASS]);
    let t = g.task("t", "", 1_000);

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events(),
        [
            ("t".into(), RunOutcome::Requeued { retry: 1 }),
            ("t".into(), completed()),
        ]
    );
    let feedback = format!("\n## Evaluator Feedback (Attempt 1)\n\n{FAIL_REPORT}\n");
    let prompts = g.work_prompts();
    assert_eq!(prompts.len(), 2);
    assert!(!prompts[0].contains("## Evaluator Feedback (Attempt 1)"));
    assert!(
        prompts[1].contains(&feedback),
        "second work prompt: {}",
        prompts[1]
    );
    // The archived task: the feedback, and the retry counted once.
    let archived = g.archived();
    assert_eq!(archived.len(), 1);
    let task = g.read(&format!("done/{}_t.task.md", archived[0].0));
    assert!(task.starts_with(&t), "{task}");
    assert!(task.contains(&feedback));
    assert_eq!(retries_from_task(&task), Some(1));
    let log = g.read("DONE.md");
    assert!(log.contains("**Status:** requeued (retry 1/3)\n"), "{log}");
    assert!(log.ends_with(&format!(
        "**Status:** completed\n**Result:** `{}`\n\n",
        g.path(&format!("done/{}_t.md", archived[0].0)).display()
    )));
    g.no_state_files();
}

#[test]
fn retries_spent_parks_in_review_and_blocks_dependent() {
    let g = G0::new("max_retries=1\n", &[WORK, FAIL, WORK, FAIL]);
    g.task("a", "", 2_000);
    let b = g.task("b", "\n## Depends-on\na\n", 1_000);

    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [
            ("a".into(), RunOutcome::Requeued { retry: 1 }),
            ("a".into(), RunOutcome::NeedsReview(Review::RetriesSpent)),
        ]
    );
    assert_eq!(g.fx.calls().len(), 4, "work and grading, twice; no more");
    let parked = g.read("review/a.md");
    assert!(
        parked.contains("## Evaluator Feedback (Attempt 1)"),
        "{parked}"
    );
    assert_eq!(retries_from_task(&parked), Some(1));
    // The final verdict goes to the last report, one per run.
    let reports = g.done();
    assert_eq!(reports.len(), 2, "{reports:?}");
    assert!(reports.iter().all(|f| f.ends_with("_a.md")));
    let last = g.read(&format!("done/{}", reports[1]));
    assert!(
        last.ends_with(&format!(
            "\n---\n\n## Evaluator Feedback (Final Attempt)\n\n{FAIL_REPORT}"
        )),
        "{last}"
    );
    assert_eq!(g.proposals.0.borrow().as_slice(), ["a"]);
    // The dependent never runs while its dependency waits in review/.
    assert_eq!(g.read("inbox/b.md"), b);
    assert!(g.archived().is_empty());
    assert!(!g.path("inbox/a.md").exists());
    assert!(
        g.read("DONE.md")
            .contains("**Status:** NEEDS REVIEW (failed after 1 retries)\n")
    );
    // Later sweeps change nothing.
    advance(60);
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(g.events().len(), 2);
    g.no_state_files();
}

#[test]
fn auth_failure_pauses_one_runner_only() {
    let g = G0::new("", &[AUTH_FAIL, WORK, PASS, WORK, PASS]);
    let a = g.task("a", "", 1_000);
    let b = g.task("b", "\n## Runner\nbeta\n", 2_000);
    let marker = g.path(".auth-cooldown-alpha");

    // alpha fails to authenticate; beta's task is claimed by the very next
    // sweep; then the queue idles while alpha is paused.
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    {
        let ev = g.events.borrow();
        assert_eq!(ev.len(), 2, "{ev:?}");
        assert_eq!((ev[0].task.as_str(), ev[0].runner.as_str()), ("a", "alpha"));
        assert_eq!(ev[0].outcome, RunOutcome::Deferred(Deferral::AuthFailure));
        assert_eq!((ev[1].task.as_str(), ev[1].runner.as_str()), ("b", "beta"));
        assert_eq!(ev[1].outcome, completed());
        assert_eq!(ev[1].sweep, ev[0].sweep + 1);
    }
    assert!(marker.is_file());
    assert!(!g.path(".auth-cooldown-beta").exists());
    assert_eq!(g.read("inbox/a.md"), a, "the deferral burns no retry");

    // The cooldown runs out on the fake clock: alpha resumes on its own.
    advance(COOLDOWN_MIN);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    let ev = g.events();
    assert_eq!(ev.len(), 3);
    assert_eq!(ev[2], ("a".into(), completed()));
    assert!(!marker.exists(), "a successful call clears the marker");
    assert_eq!(g.fx.calls().len(), 5);
    let archived = g.archived();
    let names: Vec<&str> = archived.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(names, ["b", "a"]);
    let a_ts = &archived[1].0;
    assert_eq!(g.read(&format!("done/{a_ts}_a.task.md")), a);
    let b_ts = &archived[0].0;
    assert_eq!(g.read(&format!("done/{b_ts}_b.task.md")), b);
    assert!(
        g.read("DONE.md")
            .contains("**Status:** DEFERRED (auth failure — not counted as retry)\n")
    );
    g.no_state_files();
}

#[test]
fn grader_down_then_grade_only_resume_never_reruns() {
    let g = G0::new("eval_runner=beta\n", &[WORK, AUTH_FAIL, PASS]);
    let t = g.task("t", "", 1_000);
    let marker = g.path(".auth-cooldown-beta");

    // The work is done, the grader cannot authenticate: the report waits.
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [("t".into(), RunOutcome::Deferred(Deferral::GraderAuth))]
    );
    assert!(marker.is_file());
    assert!(!g.path(".auth-cooldown-alpha").exists());
    let waiting = g.read("inbox/t.md");
    assert!(waiting.starts_with(&t));
    assert!(waiting.contains("\n## Awaiting-Eval\n"), "{waiting}");
    assert_eq!(retries_from_task(&waiting), None, "no retry burned");
    let reports: Vec<String> = g
        .done()
        .into_iter()
        .filter(|f| f.ends_with("_t.md"))
        .collect();
    assert_eq!(reports.len(), 1);

    // Once the grader's cooldown is over, the next claim grades only.
    advance(COOLDOWN_MIN);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events()[1],
        (
            "t".into(),
            RunOutcome::Completed {
                grade_only: true,
                agent_status: 0
            }
        )
    );
    assert_eq!(g.fx.calls().len(), 3, "two grading calls, one work call");
    let runners: Vec<String> = g.fx.calls().into_iter().map(|c| c.runner).collect();
    assert_eq!(
        runners,
        ["alpha", "beta", "beta"],
        "work on alpha, grading on beta"
    );
    assert_eq!(g.work_prompts().len(), 1, "the task never runs twice");
    // The pair keeps the first run's timestamp.
    let stem = reports[0].strip_suffix(".md").unwrap();
    assert_eq!(g.done(), [reports[0].clone(), format!("{stem}.task.md")]);
    // Stripping `## Awaiting-Eval` keeps the blank line before it, as bash.
    let archived = g.read(&format!("done/{stem}.task.md"));
    assert_eq!(archived, format!("{t}\n"));
    assert!(
        g.read(&format!("done/{}", reports[0]))
            .contains("execution was not repeated")
    );
    // Quirk: a successful grade never removes the grader's marker (bash
    // touches `EVAL_COOLDOWN_FILE` but has no `rm` for it); it only ages out.
    assert!(marker.is_file());
    g.no_state_files();
}
