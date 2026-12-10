//! Claim safety: the bash `ai-task` and the Rust `sweep` share one inbox
//! (and so one `.locks/inbox.lock`), run concurrently, and must never claim
//! the same task, nor leave one unclaimed.
#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::notify::Notifier;
use ai_core::picker::Sessions;
use ai_core::sweep::*;
use ai_core::tree::Tree;
use ai_core::worktree::prune_isolated_worktrees;
use chrono::{Local, NaiveDateTime};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime};
use support::launcher::Fixture;

const TASKS: usize = 40;
/// Upper bound on launcher runs per side, so a bug cannot hang the test.
const MAX_RUNS: usize = 300;

/// Like the shared stub, but appends the command line of every spawn to
/// `$CLAIM_LOG`, since the shared one keeps only the last.
const TMUX_APPEND_STUB: &str = r#"#!/bin/bash
if [ "$1" = has-session ]; then
    exit 1
fi
printf '%s\n' "${@: -1}" >> "$CLAIM_LOG"
"#;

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

#[derive(Default)]
struct Recorder(RefCell<Vec<Claimed>>);
impl Spawner for Recorder {
    fn spawn(&self, c: &Claimed) -> io::Result<()> {
        self.0.borrow_mut().push(c.clone());
        Ok(())
    }
}

fn now() -> (SystemTime, NaiveDateTime) {
    (SystemTime::now(), Local::now().naive_local())
}

fn inbox_empty(root: &Path) -> bool {
    fs::read_dir(root.join("tasks/inbox"))
        .expect("read inbox")
        .flatten()
        .all(|e| e.path().extension().is_none_or(|x| x != "md"))
}

/// `tNN` from a path or command line containing `/run/tNN.md`.
fn claimed_name(text: &str) -> Option<String> {
    let rest = &text[text.rfind("/run/")? + 5..];
    Some(rest[..rest.find(".md")?].to_owned())
}

fn rust_loop(root: &Path, bash_log: &Path) -> Vec<String> {
    // Start only once bash has claimed something, so both run concurrently.
    let start = std::time::Instant::now();
    while fs::metadata(bash_log).map_or(true, |m| m.len() == 0)
        && start.elapsed() < Duration::from_secs(30)
    {
        std::thread::sleep(Duration::from_millis(2));
    }
    let home = root.to_path_buf();
    let ctx = Ctx {
        tree: Tree::new(root.join("tasks")),
        cfg: Config::parse("default_runner=alpha\n", &home),
        providers_dir: Some(root.join("app/providers")),
        cli_path: None,
        home,
    };
    let (sessions, notifier, spawner) = (NoSessions, Silent, Recorder::default());
    let deps = SweepDeps {
        sessions: &sessions,
        notifier: &notifier,
        spawner: &spawner,
        prune: &prune_isolated_worktrees,
        now,
        lock_wait: Duration::from_secs(30),
    };
    let args = SweepArgs {
        runner_flag: None,
        task: None,
        task_display: None,
        dry_run: false,
    };
    for _ in 0..MAX_RUNS {
        if inbox_empty(root) {
            break;
        }
        let outcome = sweep(&ctx, &args, &deps, &mut Vec::new(), &mut Vec::new());
        assert!(
            matches!(outcome, SweepOutcome::Claimed(_) | SweepOutcome::EmptyInbox),
            "rust sweep: {outcome:?}"
        );
        // Pace the fast side so the two launchers really interleave.
        std::thread::sleep(Duration::from_millis(25));
    }
    spawner
        .0
        .into_inner()
        .iter()
        .map(|c| claimed_name(&c.task_file.to_string_lossy()).expect("claimed path"))
        .collect()
}

fn bash_loop(fx: &Fixture, log: &Path) -> usize {
    let env = [("CLAIM_LOG", log.to_str().expect("utf-8 path"))];
    let mut runs = 0;
    for _ in 0..MAX_RUNS {
        if inbox_empty(fx.root()) {
            break;
        }
        let run = fx.bash(&[], &env);
        assert!(
            run.status == 0 || run.status == 1,
            "bash ai-task exit {}: {}",
            run.status,
            run.stderr
        );
        runs += 1;
    }
    runs
}

#[test]
fn bash_and_rust_never_claim_the_same_task() {
    bashref_test!();
    let fx = Fixture::new();
    fx.config("default_runner=alpha\n");
    fx.provider("alpha");
    let stub = fx.root().join("bin/tmux");
    fs::write(&stub, TMUX_APPEND_STUB).expect("write tmux stub");
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).expect("chmod");
    let names: BTreeSet<String> = (1..=TASKS).map(|i| format!("t{i:02}")).collect();
    for (i, n) in names.iter().enumerate() {
        fx.task(n, &format!("# {n}\n"), 1000 + i as i64);
    }
    let log = fx.root().join("claims.txt");

    let (bash_runs, rust_claims) = std::thread::scope(|s| {
        let rust = s.spawn(|| rust_loop(fx.root(), &log));
        let runs = bash_loop(&fx, &log);
        (runs, rust.join().expect("rust loop"))
    });

    let bash_claims: Vec<String> = fs::read_to_string(&log)
        .expect("bash claim log missing: bash claimed nothing")
        .lines()
        .map(|l| claimed_name(l).expect("claimed task in tmux command"))
        .collect();
    let mut all: Vec<&String> = bash_claims.iter().chain(&rust_claims).collect();
    all.sort();
    let union: BTreeSet<String> = all.iter().map(|s| (*s).clone()).collect();
    eprintln!(
        "interop_claim: bash {} claim(s) in {bash_runs} run(s), rust {} claim(s)",
        bash_claims.len(),
        rust_claims.len()
    );
    assert!(
        bash_claims.len() >= 3,
        "bash claimed too few: {bash_claims:?}"
    );
    assert!(
        rust_claims.len() >= 3,
        "rust claimed too few: {rust_claims:?}"
    );
    assert_eq!(all.len(), union.len(), "a task was claimed twice: {all:?}");
    assert_eq!(union, names, "claims and tasks differ");

    let tree = fx.root().join("tasks");
    for n in &names {
        assert!(
            tree.join(format!("run/{n}.md")).is_file(),
            "{n} not in run/"
        );
        assert!(
            tree.join(format!("run/{n}.state")).is_file(),
            "{n} has no state"
        );
        assert!(!tree.join(format!("inbox/{n}.md")).exists(), "{n} in inbox");
    }
    let in_run = |ext: &str| {
        fs::read_dir(tree.join("run"))
            .expect("read run")
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == ext))
            .count()
    };
    assert_eq!(in_run("md"), TASKS);
    assert_eq!(in_run("state"), TASKS);
}
