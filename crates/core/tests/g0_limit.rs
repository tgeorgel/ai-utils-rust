//! G0, the usage-limit pause: a runner that hits its usage limit is paused
//! until the reset its CLI gave, through the auth cooldown marker (mtime
//! `reset − auth_cooldown_min`); other runners carry on; the task waits in
//! `inbox/` with no retry burned, then runs on its own once the reset has
//! passed. Unattended sweeps on the fake clock (`support::g0`).
//!
//! The limit is the `script.sh` stub's `limit=` line (its `ai_usage_limit`);
//! one variant goes through the compiled `claude` provider and a fake CLI.

#[macro_use]
mod support;

use ai_core::providers::limit::local_minute;
use ai_core::run::{Deferral, RunOutcome};
use ai_core::sweep::SweepOutcome;
use ai_core::taskfile::retries_from_task;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use support::g0::{COOLDOWN_MIN, G0, PASS, WORK, advance_to, completed, fake_now, local_time};

const HOUR: u64 = 60;

fn epoch(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

fn at(e: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(e as u64)
}

/// A stub response: the CLI's usage limit, with a reset epoch or none.
fn limit_text(reset: Option<i64>) -> String {
    format!(
        "limit={}\n",
        reset.map(|r| r.to_string()).unwrap_or_default()
    )
}

fn mtime(p: &Path) -> i64 {
    epoch(fs::metadata(p).unwrap().modified().unwrap())
}

/// The one report of `task` in `done/`.
fn report(g: &G0, task: &str) -> String {
    let tail = format!("_{task}.md");
    let reports: Vec<String> = g
        .done()
        .into_iter()
        .filter(|f| f.ends_with(&tail))
        .collect();
    assert_eq!(reports.len(), 1, "{reports:?}");
    g.read(&format!("done/{}", reports[0]))
}

#[test]
fn usage_limit_pauses_until_reset() {
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let limit = limit_text(Some(reset));
    let g = G0::new("", &[(1, None, limit.as_str()), WORK, PASS, WORK, PASS]);
    let a = g.task("a", "", 1_000);
    let marker = g.path(".auth-cooldown-alpha");

    // alpha hits its limit: no retry, the task back in inbox/.
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    let r = Some(at(reset));
    assert_eq!(
        g.events(),
        [(
            "a".into(),
            RunOutcome::Deferred(Deferral::UsageLimit { reset: r })
        )]
    );
    assert_eq!(g.read("inbox/a.md"), a, "the deferral burns no retry");
    assert_eq!(retries_from_task(&g.read("inbox/a.md")), None);
    let until = local_minute(at(reset), &local_time);
    let rep = report(&g, "a");
    assert!(
        rep.contains("Deferred: usage limit reached (no work performed, retry not counted).\n"),
        "{rep}"
    );
    assert!(
        rep.contains(&format!(
            " — requeued to inbox; runner paused until {until}.\n"
        )),
        "{rep}"
    );
    assert!(
        g.read("DONE.md")
            .contains("**Status:** DEFERRED (usage limit — not counted as retry)\n")
    );
    let notes = g.notifications.0.borrow().clone();
    assert!(
        notes.contains(&format!(
            "-u critical ai-task [alpha]: Usage Limit a deferred — alpha is paused until {until}."
        )),
        "{notes:?}"
    );
    // The marker: the content line, its mtime the reset less the cooldown.
    assert_eq!(
        g.read(".auth-cooldown-alpha"),
        format!("usage-limit {reset}\n")
    );
    assert_eq!(mtime(&marker), reset - COOLDOWN_MIN as i64 * 60);

    // +1 h: another runner's task runs; alpha's does not.
    advance_to(HOUR);
    g.task("b", "\n## Runner\nbeta\n", 2_000);
    assert!(matches!(g.sweep_once(), SweepOutcome::Claimed(_)));
    assert_eq!(g.events()[1], ("b".into(), completed()));
    assert_eq!(g.read("inbox/a.md"), a);
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);

    // +2 h 59: still paused, long after the 5-minute cooldown.
    advance_to(3 * HOUR - 1);
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(g.events().len(), 2);

    // +3 h 01: past the reset, it runs to PASS and the marker goes.
    advance_to(3 * HOUR + 1);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(g.events()[2], ("a".into(), completed()));
    assert!(!marker.exists(), "a successful call clears the marker");
    assert_eq!(g.fx.calls().len(), 5);
    let names: Vec<String> = g.archived().into_iter().map(|(_, t)| t).collect();
    assert_eq!(names, ["b", "a"]);
    g.no_state_files();
}

/// The grader at its limit defers the verdict; once its reset has passed,
/// the next claim grades only and never reruns the work.
#[test]
fn grader_limit_defers_verdict() {
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let limit = limit_text(Some(reset));
    let g = G0::new(
        "eval_runner=beta\n",
        &[WORK, (1, None, limit.as_str()), PASS],
    );
    let t = g.task("t", "", 1_000);
    let marker = g.path(".auth-cooldown-beta");

    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [(
            "t".into(),
            RunOutcome::Deferred(Deferral::GraderUsageLimit {
                reset: Some(at(reset))
            })
        )]
    );
    assert_eq!(
        g.read(".auth-cooldown-beta"),
        format!("usage-limit {reset}\n")
    );
    assert_eq!(mtime(&marker), reset - COOLDOWN_MIN as i64 * 60);
    assert!(!g.path(".auth-cooldown-alpha").exists());
    let waiting = g.read("inbox/t.md");
    assert!(waiting.starts_with(&t));
    assert!(waiting.contains("\n## Awaiting-Eval\n"), "{waiting}");
    assert_eq!(retries_from_task(&waiting), None, "no retry burned");
    assert!(
        g.read("DONE.md").contains(
            "**Status:** DEFERRED (evaluator usage limit on 'beta' — not counted as retry)"
        )
    );

    // Well past the cooldown but before the reset: still waiting.
    advance_to(HOUR);
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(g.events().len(), 1);

    advance_to(3 * HOUR + 1);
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
    assert_eq!(g.fx.calls().len(), 3, "the work never reruns");
    // As for an auth pause, bash never removes a grader's marker: it ages
    // out (its reset is past).
    assert!(marker.exists());
    g.no_state_files();
}

/// No reset time given: a plain cooldown.
#[test]
fn limit_without_reset_is_a_cooldown() {
    let limit = limit_text(None);
    let g = G0::new("", &[(1, None, limit.as_str()), WORK, PASS]);
    let a = g.task("a", "", 1_000);
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [(
            "a".into(),
            RunOutcome::Deferred(Deferral::UsageLimit { reset: None })
        )]
    );
    assert_eq!(g.read(".auth-cooldown-alpha"), "usage-limit -\n");
    assert_eq!(g.read("inbox/a.md"), a);
    assert!(
        report(&g, "a").contains(" — requeued to inbox; runner paused until the cooldown ends.\n")
    );

    advance_to(COOLDOWN_MIN + 2);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(g.events()[1], ("a".into(), completed()));
    assert!(!g.path(".auth-cooldown-alpha").exists());
}

/// The same pause through the compiled `claude` provider: a fake `claude`
/// first on `cli_path` (GNU `timeout` from the process `PATH`) says its
/// limit on stderr, then works once it is lifted.
#[test]
fn compiled_provider_limit() {
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let mut g = G0::new("", &[]);
    let bin = g.fx.root().join("fakebin");
    let state = g.fx.root().join("fakestate");
    support::fakecli::install_scripted(&bin, "claude", &state);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut cli = bin.into_os_string();
    cli.push(":");
    cli.push(path);
    g.ctx.cli_path = Some(cli);
    fs::write(
        state.join("stderr"),
        format!("Claude AI usage limit reached|{reset}\n"),
    )
    .unwrap();
    fs::write(state.join("rc"), "1").unwrap();
    let a = g.task("a", "\n## Runner\nclaude\n", 1_000);
    let marker = g.path(".auth-cooldown-claude");

    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [(
            "a".into(),
            RunOutcome::Deferred(Deferral::UsageLimit {
                reset: Some(at(reset))
            })
        )]
    );
    assert_eq!(g.read("inbox/a.md"), a);
    assert_eq!(
        g.read(".auth-cooldown-claude"),
        format!("usage-limit {reset}\n")
    );
    assert_eq!(mtime(&marker), reset - COOLDOWN_MIN as i64 * 60);

    // The limit is lifted; the same answer serves the work and the grade.
    fs::remove_file(state.join("stderr")).unwrap();
    fs::write(state.join("rc"), "0").unwrap();
    fs::write(
        state.join("stdout"),
        r###"{"type":"result","is_error":false,"result":"## Summary\ndone\n\nVERDICT: PASS"}"###,
    )
    .unwrap();
    advance_to(HOUR);
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(g.events().len(), 1);

    advance_to(3 * HOUR + 1);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(g.events()[1], ("a".into(), completed()));
    assert!(!marker.exists());
}

/// The decomposing runner at its limit: the brief restored, the runner
/// paused until the reset; the next unattended launch skips.
#[test]
fn brief_limit_restores_and_pauses() {
    use ai_core::brief::decompose::DecomposeOutcome;
    use ai_core::brief::launch::LaunchOutcome;
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let g = G0::new("", &[]);
    g.fx.respond(1, 1, None, &limit_text(Some(reset)));
    let brief = "## Project\ndemo\n\n## Goal\nShip it.\n";
    g.brief("feature", brief, 1_000);
    assert!(matches!(g.decompose_once(), LaunchOutcome::Started(_)));
    assert_eq!(
        g.decompositions(),
        [DecomposeOutcome::UsageLimitDeferred {
            reset: Some(at(reset))
        }]
    );
    assert_eq!(g.read("briefs/feature.md"), brief);
    assert_eq!(
        g.read(".auth-cooldown-alpha"),
        format!("usage-limit {reset}\n")
    );
    let until = local_minute(at(reset), &local_time);
    assert!(
        g.brief_outputs.borrow()[0]
            .0
            .contains("\nUsage limit. Brief restored to "),
        "{:?}",
        g.brief_outputs.borrow()
    );
    let notes = g.notifications.0.borrow().clone();
    assert!(
        notes.contains(&format!(
            "-u critical ai-brief [alpha]: Usage Limit feature deferred: alpha is paused until {until}."
        )),
        "{notes:?}"
    );
    advance_to(HOUR);
    assert_eq!(g.decompose_once(), LaunchOutcome::CooldownSkip);
    assert_eq!(g.fx.calls().len(), 1);
}

/// A scheduled job's runner at its limit: no state write, the runner
/// paused until the reset; at +1 h the job is still skipped.
#[test]
fn scheduled_limit_pauses_runner() {
    use ai_core::scheduled::JobsOutcome;
    let _s = support::sched::serial();
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let g = G0::scheduled("", &[]);
    g.job(
        "a-watch",
        "## Kind: monitor\n## Schedule: daily\n## Runner: alpha\n\nWatch alpha.\n",
    );
    g.fx.respond(1, 1, None, &limit_text(Some(reset)));
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert_eq!(
        g.read(".auth-cooldown-alpha"),
        format!("usage-limit {reset}\n")
    );
    assert!(!g.path("scheduled/.state/a-watch.run").exists());
    let until = local_minute(at(reset), &local_time);
    let out = g.job_outputs.borrow()[0].0.clone();
    assert!(
        out.contains(&format!(
            "job 'a-watch': usage limit on runner 'alpha' — deferred, no state write, that runner paused until {until}"
        )),
        "{out}"
    );
    assert_eq!(
        g.notifications.0.borrow().clone(),
        [format!(
            "-u critical ai-scheduled [alpha]: Usage Limit Monitor 'a-watch' deferred: alpha is paused until {until}."
        )]
    );
    advance_to(HOUR);
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert_eq!(g.fx.calls().len(), 1, "a paused runner is not called");
    assert!(!g.path("scheduled/.state/a-watch.run").exists());
}

/// An auth failure beside a limit is an auth failure, at the work call and
/// at the grader: the auth deferral, and the marker truncated to a plain
/// cooldown from now (no content line).
#[test]
fn auth_beside_limit_is_auth() {
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let both = format!("{}STUB-AUTH-FAIL\n", limit_text(Some(reset)));
    let marker_now = |g: &G0, runner: &str| {
        let m = g.path(&format!(".auth-cooldown-{runner}"));
        assert_eq!(fs::read(&m).unwrap(), b"", "{runner}: no content line");
        let now = epoch(SystemTime::now());
        assert!(
            (now - 5..=now).contains(&mtime(&m)),
            "{runner}: stamped now"
        );
    };

    // The work call.
    let g = G0::new("", &[(1, None, both.as_str())]);
    g.task("a", "", 1_000);
    // A stale limit line from an earlier pause: the auth pause empties it.
    fs::write(g.path(".auth-cooldown-alpha"), "usage-limit 1\n").unwrap();
    filetime_past(&g.path(".auth-cooldown-alpha"));
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [("a".into(), RunOutcome::Deferred(Deferral::AuthFailure))]
    );
    marker_now(&g, "alpha");

    // The grader.
    let g = G0::new("eval_runner=beta\n", &[WORK, (1, None, both.as_str())]);
    g.task("t", "", 1_000);
    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [("t".into(), RunOutcome::Deferred(Deferral::GraderAuth))]
    );
    marker_now(&g, "beta");
}

/// Dates `p` a day back, so it does not pause its runner.
fn filetime_past(p: &Path) {
    let t = SystemTime::now() - Duration::from_secs(86_400);
    fs::File::options()
        .write(true)
        .open(p)
        .and_then(|f| f.set_modified(t))
        .unwrap();
}

/// The criteria repair call at its limit: the batch is rejected as on a
/// repair auth failure, the brief restored, and the decomposing runner
/// paused until the reset (content line, shifted mtime).
#[test]
fn brief_repair_limit_pauses() {
    use ai_core::brief::decompose::{BriefFailure, DecomposeOutcome};
    use ai_core::brief::launch::LaunchOutcome;
    use support::briefrun::{BAD, draft};
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let g = G0::new("", &[]);
    g.fx.respond(1, 0, None, &draft(BAD));
    g.fx.respond(2, 1, None, &limit_text(Some(reset)));
    let brief = "## Project\ndemo\n\n## Goal\nShip it.\n";
    g.brief("feature", brief, 1_000);
    assert!(matches!(g.decompose_once(), LaunchOutcome::Started(_)));
    assert_eq!(
        g.decompositions(),
        [DecomposeOutcome::Failed(BriefFailure::CriteriaRejected)]
    );
    assert_eq!(g.fx.calls().len(), 2);
    assert_eq!(g.read("briefs/feature.md"), brief);
    let marker = g.path(".auth-cooldown-alpha");
    assert_eq!(
        g.read(".auth-cooldown-alpha"),
        format!("usage-limit {reset}\n")
    );
    assert_eq!(mtime(&marker), reset - COOLDOWN_MIN as i64 * 60);
    let out = g.brief_outputs.borrow()[0].0.clone();
    let raw = out
        .rsplit_once("Debug: ")
        .map(|(_, r)| r.trim_end().to_owned())
        .unwrap_or_else(|| panic!("{out}"));
    let raw = fs::read_to_string(&raw).unwrap();
    assert!(
        raw.contains(
            "## Criteria repair validation\nCriteria repair failed (exit 1, usage limit).\n"
        ),
        "{raw}"
    );
    advance_to(HOUR);
    assert_eq!(g.decompose_once(), LaunchOutcome::CooldownSkip);
    assert_eq!(g.fx.calls().len(), 2);
}

/// A call that completed is never a limit, whatever its stderr says: the
/// work call and the grader both log a recovered limit (`limit=` line,
/// and a retry warning) yet answer with status 0. The task is graded
/// normally, PASS, and no marker is written.
#[test]
fn completed_call_with_limit_stderr_is_kept() {
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let work = format!("limit={reset}\n## Summary\ndone\n");
    let pass = format!("limit={reset}\n- [PASS] it works: yes\n\nVERDICT: PASS\n");
    let warn = Some("rate limited, retrying (HTTP 429)");
    let g = G0::new("", &[(0, warn, work.as_str()), (0, warn, pass.as_str())]);
    g.task("a", "", 1_000);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(g.events(), [("a".into(), completed())]);
    assert!(!g.path(".auth-cooldown-alpha").exists());
    assert_eq!(g.fx.calls().len(), 2, "the work call and the grader");
    let r = report(&g, "a");
    assert!(r.contains("## Summary\ndone"), "{r}");
    assert!(!r.contains("usage limit"), "{r}");
    // Graded PASS: archived, and logged with no deferral.
    let names: Vec<String> = g.archived().into_iter().map(|(_, t)| t).collect();
    assert_eq!(names, ["a"]);
    let done = g.read("DONE.md");
    assert!(!done.contains("DEFERRED"), "{done}");
    g.no_state_files();
}

/// claude's own error envelope (`is_error: true`) quoting a limit, at exit
/// 0: the call did not complete, so it defers and pauses the runner until
/// the reset, with no retry burned (not a FAIL graded from the limit text).
#[test]
fn claude_error_envelope_at_rc0_defers() {
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let mut g = G0::new("", &[]);
    let bin = g.fx.root().join("fakebin");
    let state = g.fx.root().join("fakestate");
    support::fakecli::install_scripted(&bin, "claude", &state);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut cli = bin.into_os_string();
    cli.push(":");
    cli.push(path);
    g.ctx.cli_path = Some(cli);
    fs::write(state.join("rc"), "0").unwrap();
    fs::write(
        state.join("stdout"),
        format!(
            r#"{{"type":"result","is_error":true,"result":"Claude AI usage limit reached|{reset}"}}"#
        ),
    )
    .unwrap();
    let a = g.task("a", "\n## Runner\nclaude\n", 1_000);

    assert_eq!(g.drive(), SweepOutcome::NothingEligible);
    assert_eq!(
        g.events(),
        [(
            "a".into(),
            RunOutcome::Deferred(Deferral::UsageLimit {
                reset: Some(at(reset))
            })
        )]
    );
    assert_eq!(g.fx.calls().len(), 0, "the fake claude, not script.sh");
    let calls = fs::read_dir(state.join("rec")).unwrap().count();
    assert_eq!(calls, 1, "one work call: no grader, no strategy call");
    assert_eq!(g.read("inbox/a.md"), a, "requeued unchanged");
    assert_eq!(retries_from_task(&a), None, "no retry burned");
    let marker = g.path(".auth-cooldown-claude");
    assert_eq!(
        g.read(".auth-cooldown-claude"),
        format!("usage-limit {reset}\n")
    );
    assert_eq!(mtime(&marker), reset - COOLDOWN_MIN as i64 * 60);
}
