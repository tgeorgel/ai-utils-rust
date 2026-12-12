//! Usage-limit interop: Rust pauses a runner until a reset 3 hours ahead
//! (cooldown 30 minutes) by dating the shared `.auth-cooldown-<runner>`
//! marker `reset − 30 min`; bash's `ai-task` (`find -mmin -30`) and
//! `dtask` (`_cooldown_left`) then wait for the reset too. Linux only
//! (`AIU_BASHREF=1`).
//!
//! `find -mmin` reads the real clock, not the fixture's `date` shim, so
//! the hours are not slept: each later instant is simulated by moving the
//! marker's mtime back by that much from the one Rust wrote. `dtask`'s
//! `date +%s` goes through the shim, pinned here to the real now.
#[macro_use]
mod support;

use ai_core::run::{Deferral, RunOutcome};
use regex::Regex;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use support::g0::{G0, fake_now};
use support::launcher::{BashRun, output_retrying};

const MIN: i64 = 60;

fn epoch(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

fn set_mtime(p: &Path, e: i64) {
    fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(e as u64))
        .unwrap();
}

fn mtime(p: &Path) -> i64 {
    epoch(fs::metadata(p).unwrap().modified().unwrap())
}

/// bash `app/<script> <args>`, its `date` at the real now.
fn bash(g: &G0, script: &str, args: &[&str]) -> BashRun {
    let now = epoch(SystemTime::now()).to_string();
    let mut cmd = g.fx.command(script, args, &[("AIU_FIXED_EPOCH", &now)]);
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

/// What bash's picker would claim, `ai-task --dry-run`.
fn would_claim(g: &G0) -> String {
    let b = bash(g, "ai-task", &["--dry-run"]);
    let line = b
        .stdout
        .lines()
        .find_map(|l| l.strip_prefix("would claim: "))
        .unwrap_or_else(|| panic!("{}\n{}", b.stdout, b.stderr))
        .to_owned();
    match Path::new(&line).file_name() {
        Some(f) if line.starts_with('/') => f.to_string_lossy().into_owned(),
        _ => line,
    }
}

/// `dtask`'s minutes left for `runner`, `None` when it shows no cooldown.
fn dtask_left(g: &G0, runner: &str) -> Option<i64> {
    let b = bash(g, "dtask", &[]);
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    let re = Regex::new(&format!(
        r"AUTH COOLDOWN \({runner}\)\s+(?:\x1b\[[0-9;]*m)*(-?[0-9]+)m remaining"
    ))
    .unwrap();
    re.captures(&b.stdout).map(|c| c[1].parse().unwrap())
}

#[test]
fn bash_waits_for_shifted_marker() {
    bashref_test!();
    let reset = epoch(fake_now().0) + 3 * 3_600;
    let limit = format!("limit={reset}\n");
    let g = G0::new(
        "auth_cooldown_min=30\n",
        &[(1, None, limit.as_str()), (0, None, "STUB-AUTH-FAIL")],
    );
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/dtask"),
        g.fx.root().join("app/dtask"),
    )
    .unwrap();
    g.task("a", "", 1_000);
    g.task("b", "\n## Runner\nbeta\n", 2_000);
    let marker = g.path(".auth-cooldown-alpha");

    // Rust: alpha hits its limit on `a` (the oldest task).
    assert!(matches!(
        g.sweep_once(),
        ai_core::sweep::SweepOutcome::Claimed(_)
    ));
    assert_eq!(
        g.events()[0].1,
        RunOutcome::Deferred(Deferral::UsageLimit {
            reset: Some(UNIX_EPOCH + Duration::from_secs(reset as u64))
        })
    );
    let shifted = reset - 30 * MIN;
    assert_eq!(mtime(&marker), shifted);
    assert_eq!(
        fs::read_to_string(&marker).unwrap(),
        format!("usage-limit {reset}\n")
    );

    // dtask, now: about 180 minutes left (the shift, not 30).
    let left = dtask_left(&g, "alpha").expect("dtask shows alpha's cooldown");
    eprintln!("measured: dtask left after the Rust pause = {left} min");
    assert!((179..=180).contains(&left), "{left}");

    // bash's picker skips alpha's `a` at +1 h and +2 h 50, claims it at
    // +3 h 01 (each instant: the marker moved back by that much).
    for (after, want) in [(60, "b.md"), (170, "b.md"), (181, "a.md")] {
        set_mtime(&marker, shifted - after * MIN);
        let got = would_claim(&g);
        eprintln!("measured: bash --dry-run at +{after} min would claim {got}");
        assert_eq!(got, want, "at +{after} min");
    }
    // dtask at +3 h 01: no cooldown shown.
    assert_eq!(dtask_left(&g, "alpha"), None);

    // A bash auth failure in between (the marker back at +1 h): bash's
    // `touch` makes it a plain 30-minute cooldown from now again.
    set_mtime(&marker, shifted - 60 * MIN);
    let run = g.path("run");
    fs::create_dir_all(&run).unwrap();
    let c = run.join("c.md");
    fs::write(&c, "# c\n\n## Project\ndemo\n\nDo c.\n").unwrap();
    let b = bash(
        &g,
        "ai-task",
        &["--run", &c.to_string_lossy(), "--runner", "alpha"],
    );
    assert!(
        g.read("DONE.md")
            .contains("**Status:** DEFERRED (auth failure — not counted as retry)\n"),
        "{}\n{}",
        b.stdout,
        b.stderr
    );
    let now = epoch(SystemTime::now());
    assert!((now - 5..=now).contains(&mtime(&marker)), "touched to now");
    let left = dtask_left(&g, "alpha").expect("plain cooldown shown");
    eprintln!("measured: dtask left after bash's auth failure = {left} min");
    assert!((29..=30).contains(&left), "{left}");
    assert_eq!(would_claim(&g), "b.md");
    // bash's `touch` keeps the content line: 1c reads it only when the
    // mtime is `reset − cooldown`, which it no longer is.
    assert_eq!(
        fs::read_to_string(&marker).unwrap(),
        format!("usage-limit {reset}\n")
    );
    set_mtime(&marker, now - 31 * MIN);
    assert_eq!(would_claim(&g), "a.md");
}
