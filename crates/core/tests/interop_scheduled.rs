//! Scheduled interop: bash's `ai-scheduled` and Rust's `jobs_run` share one
//! `scheduled/.state/` (`<slug>.run`, `<slug>.snapshot.md`,
//! `<slug>.memory.md`), so during the cutover either engine may run a job
//! and each sees the other's stamp, snapshot and memory; and a task Rust
//! rendered is run by bash's `ai-task`. Linux only (`AIU_BASHREF=1`).
//!
//! Both engines read one clock here: bash the `date` shim at
//! `AIU_FIXED_EPOCH`, overridden per invocation, Rust the same instant.
#[macro_use]
mod support;

use ai_core::scheduled::JobsOutcome;
use chrono::{DateTime, FixedOffset};
use std::fs;
use support::g0::{AUTH_FAIL, G0, PASS, WORK};
use support::launcher::{BashRun, FIXED_EPOCH, output_retrying};

const DAY: i64 = 86_400;

/// bash `app/<script> <args>` at `epoch`, from an empty working directory.
fn bash_at(g: &G0, script: &str, args: &[&str], epoch: i64) -> BashRun {
    let e = epoch.to_string();
    let mut cmd = g.fx.command(script, args, &[("AIU_FIXED_EPOCH", &e)]);
    let cwd = g.fx.root().join("cwd");
    fs::create_dir_all(&cwd).unwrap();
    cmd.current_dir(&cwd);
    let out = output_retrying(&mut cmd);
    BashRun {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        status: out.status.code().unwrap_or(-1),
        tmux_args: None,
        notifications: Vec::new(),
    }
}

fn at(epoch: i64) -> impl Fn() -> DateTime<FixedOffset> {
    move || DateTime::from_timestamp(epoch, 0).unwrap().fixed_offset()
}

fn prompt(g: &G0, n: usize) -> String {
    String::from_utf8_lossy(&g.fx.calls()[n].prompt).into_owned()
}

fn no_signal(state: &str) -> String {
    format!("===SNAPSHOT===\n{state}\n===END===\n===SIGNAL===\nno\n===END===\n")
}

/// bash runs a daily agent monitor; Rust at the same instant finds it not
/// due. A day later Rust runs it, and its prompt carries bash's snapshot
/// and memory line; bash then finds Rust's stamp not yet due, and a day
/// after that its prompt carries Rust's snapshot and memory line.
#[test]
fn interop_engines_share_state() {
    bashref_test!();
    let _s = support::sched::serial();
    let g = G0::scheduled("", &[]);
    g.job(
        "watch",
        "## Kind: monitor\n## Schedule: daily\n## Agent: ops\n## Permission: propose\n\nWatch the thing.\n",
    );
    g.fx.respond(1, 0, None, &no_signal("seen by bash"));
    g.fx.respond(2, 0, None, &no_signal("seen by rust"));
    g.fx.respond(3, 0, None, &no_signal("seen by bash again"));
    let run = "scheduled/.state/watch.run";
    let memory = "scheduled/.state/watch.memory.md";
    let t0 = FIXED_EPOCH;

    // bash runs it first.
    let b = bash_at(&g, "ai-scheduled", &[], t0);
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    assert_eq!(g.fx.calls().len(), 1);
    assert_eq!(g.read(run), format!("{t0}\n"));
    assert_eq!(
        g.read("scheduled/.state/watch.snapshot.md"),
        "seen by bash\n"
    );
    let bash_line = g.read(memory);
    assert_eq!(bash_line.lines().count(), 1, "{bash_line}");

    // Rust at the same instant: not due, silent, nothing called.
    assert_eq!(g.jobs_at(&at(t0)), JobsOutcome::Swept);
    assert_eq!(g.job_outputs.borrow()[0], (String::new(), String::new()));
    assert_eq!(g.fx.calls().len(), 1);
    // Nor an hour short of the daily period (23 h).
    assert_eq!(g.jobs_at(&at(t0 + 82_799)), JobsOutcome::Swept);
    assert_eq!(g.fx.calls().len(), 1);

    // A day later Rust runs it with bash's snapshot and memory.
    let t1 = t0 + DAY;
    assert_eq!(g.jobs_at(&at(t1)), JobsOutcome::Swept);
    assert_eq!(g.fx.calls().len(), 2);
    let p = prompt(&g, 1);
    assert!(
        p.contains("--- PREVIOUS SNAPSHOT (what you reported last time) ---\nseen by bash\n"),
        "{p}"
    );
    assert!(p.contains(bash_line.trim_end()), "{p}");
    assert_eq!(g.read(run), format!("{t1}\n"));
    assert_eq!(
        g.read("scheduled/.state/watch.snapshot.md"),
        "seen by rust\n"
    );
    let both = g.read(memory);
    assert!(both.starts_with(&bash_line), "{both}");
    let rust_line = both[bash_line.len()..].to_owned();
    assert_eq!(rust_line.lines().count(), 1, "{both}");

    // bash an hour later: Rust's stamp makes it not due.
    let b = bash_at(&g, "ai-scheduled", &[], t1 + 3_600);
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    assert_eq!(b.stdout, "");
    assert_eq!(g.fx.calls().len(), 2);

    // A day later bash runs it with Rust's snapshot and memory.
    let t2 = t1 + DAY;
    let b = bash_at(&g, "ai-scheduled", &[], t2);
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    assert_eq!(g.fx.calls().len(), 3);
    let p = prompt(&g, 2);
    assert!(
        p.contains("--- PREVIOUS SNAPSHOT (what you reported last time) ---\nseen by rust\n"),
        "{p}"
    );
    assert!(p.contains(bash_line.trim_end()), "{p}");
    assert!(p.contains(rust_line.trim_end()), "{p}");
    assert_eq!(g.read(run), format!("{t2}\n"));
    assert_eq!(g.read(memory).lines().count(), 3);

    // Neither engine wrote into inbox/.
    assert!(!g.path("inbox").read_dir().unwrap().any(|_| true));
}

/// A daily monitor on the default runner `alpha`.
fn watch_tree() -> G0 {
    let g = G0::scheduled("", &[]);
    g.job(
        "watch",
        "## Kind: monitor\n## Schedule: daily\n\nWatch the thing.\n",
    );
    g.fx.respond(1, 0, None, AUTH_FAIL.2);
    g
}

const SKIP: &str = "ai-scheduled: job 'watch': skipped, runner 'alpha' is in auth cooldown — retries once it lapses\n";

/// The per-runner cooldown marker is shared: one engine's auth failure
/// pauses that runner for the other. Each marker is touched with the wall
/// clock and bash's `find -mmin` reads the wall clock, so the Rust sweeps
/// here read the G0 clock (the wall clock), not the `date` shim's instant.
#[test]
fn interop_cooldown_markers_shared() {
    bashref_test!();
    let _s = support::sched::serial();

    // bash meets an auth failure; Rust, inside the window, skips.
    let g = watch_tree();
    let marker = g.ctx.tree.cooldown_path("alpha").unwrap();
    let b = bash_at(&g, "ai-scheduled", &[], FIXED_EPOCH);
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    assert!(
        b.stdout.contains("auth failure on runner 'alpha'"),
        "{}",
        b.stdout
    );
    assert!(marker.is_file());
    assert_eq!(g.fx.calls().len(), 1);
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert_eq!(g.job_outputs.borrow()[0], (SKIP.to_owned(), String::new()));
    assert_eq!(g.fx.calls().len(), 1);
    assert!(!g.path("scheduled/.state/watch.run").exists());

    // Rust meets an auth failure; bash, inside the window, skips.
    let g = watch_tree();
    let marker = g.ctx.tree.cooldown_path("alpha").unwrap();
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert!(marker.is_file());
    assert_eq!(g.fx.calls().len(), 1);
    let b = bash_at(&g, "ai-scheduled", &[], FIXED_EPOCH);
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    assert_eq!(b.stdout, SKIP);
    assert_eq!(g.fx.calls().len(), 1);
    assert!(!g.path("scheduled/.state/watch.run").exists());
}

/// A template task Rust rendered is promoted by the human and claimed and
/// run to `done/` by bash's `ai-task`.
#[test]
fn interop_rust_template_runs_in_bash() {
    bashref_test!();
    let _s = support::sched::serial();
    let g = G0::scheduled("", &[]);
    g.fx.respond(1, WORK.0, None, WORK.2);
    g.fx.respond(2, PASS.0, None, PASS.2);
    g.job(
        "digest",
        "## Kind: template\n## Schedule: daily\n## Project: demo\n\nDo the digest.\n\n## Acceptance Criteria\n- it works\n",
    );
    assert_eq!(g.jobs_at(&at(FIXED_EPOCH)), JobsOutcome::Swept);
    let name = "2026-12-06_digest.md";
    assert_eq!(
        g.read(&format!("backlog-for-review/{name}")),
        "## Project\ndemo\n\n## Runner\nalpha\n\nDo the digest.\n\n## Acceptance Criteria\n- it works\n"
    );

    // bash's picker sees nothing before the promotion.
    let s = bash_at(&g, "ai-task", &[], FIXED_EPOCH);
    assert_eq!(s.status, 1, "{}\n{}", s.stdout, s.stderr);
    assert!(g.fx.calls().is_empty());

    g.promote_from("backlog-for-review", name);
    let s = bash_at(&g, "ai-task", &[], FIXED_EPOCH);
    assert_eq!(s.status, 0, "{}\n{}", s.stdout, s.stderr);
    let claimed = g.path(&format!("run/{name}"));
    assert!(claimed.is_file());
    let r = bash_at(
        &g,
        "ai-task",
        &["--run", &claimed.to_string_lossy(), "--runner", "alpha"],
        FIXED_EPOCH,
    );
    assert_eq!(r.status, 0, "{}\n{}", r.stdout, r.stderr);
    let archived: Vec<String> = g.archived().into_iter().map(|(_, t)| t).collect();
    assert_eq!(archived, ["2026-12-06_digest"]);
    assert_eq!(g.fx.calls().len(), 2);
    assert_eq!(g.fx.calls()[0].runner, "alpha");

    // bash's sweep the same day finds the job not due either.
    let b = bash_at(&g, "ai-scheduled", &[], FIXED_EPOCH + 60);
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    assert_eq!(b.stdout, "");
    assert!(
        g.path("backlog-for-review")
            .read_dir()
            .unwrap()
            .next()
            .is_none()
    );
}
