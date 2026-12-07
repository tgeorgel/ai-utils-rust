//! `ai_core::agents` == bash `ai-agent`, view by view.
//!
//! Each fixture of `support::agents::cases` is built twice from one setup;
//! bash `ai-agent` runs every view on one, the Rust views (after
//! `agents_dir`) on the other, at the `date` shim's instant. stdout,
//! stderr and the exit status must be equal, and neither tree may change.
#[macro_use]
mod support;

use pretty_assertions::assert_eq;
use std::os::unix::fs::PermissionsExt;
use support::agents::{
    Case, Mode, bash, cases, charter, default_root, fixture, job, modes, routine, rust, snapshot,
    write,
};

fn compare(case: &Case) {
    let (bx, _) = fixture(case.config);
    let (rx, cfg) = fixture(case.config);
    (case.setup)(&bx);
    (case.setup)(&rx);
    // `bash` runs from `<root>/cwd`: made first, so the snapshots hold it.
    std::fs::create_dir_all(bx.root().join("cwd")).unwrap();
    let (b0, r0) = (snapshot(bx.root()), snapshot(rx.root()));
    for mode in modes(case.known) {
        let b = bash(&bx, mode);
        let r = rust(&rx, &cfg, mode);
        assert_eq!(r, b, "{} {mode:?}", case.name);
    }
    assert_eq!(snapshot(bx.root()), b0, "{}: bash wrote", case.name);
    assert_eq!(snapshot(rx.root()), r0, "{}: rust wrote", case.name);
}

#[test]
fn agents_match_bash() {
    bashref_test!();
    for case in cases() {
        compare(&case);
    }
}

/// Unreadable definitions, as an ordinary user (root ignores modes):
/// - an unreadable directory at depth 1 makes bash's `find` fail, and
///   `adirs=$(agent_dirs)` under `set -e` ends `--list` and `--validate`
///   with status 1 and no output, while `--show` and `--publish-plan`
///   carry on with the partial list;
/// - an unreadable routine, charter, `routines/` or plain job reads as
///   empty fields;
/// - `--show` of an unreadable routine prints the headers, then stops with
///   status 1 (bash prints `cat`'s message, Rust its own line).
#[test]
fn agents_nonroot_matches_bash() {
    bashref_test!();
    if support::sched::is_root() {
        eprintln!("skipped: running as root, modes are ignored");
        return;
    }
    let lock = |fx: &support::launcher::Fixture, rel: &str| {
        let p = fx.root().join(rel);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
    };
    let unlock = |fx: &support::launcher::Fixture| {
        for rel in [
            "app/agents/blocked",
            "app/agents/alpha/routines/u.md",
            "app/agents/beta/AGENT.md",
            "app/agents/gamma/routines",
            "tasks/scheduled/u.md",
        ] {
            let p = fx.root().join(rel);
            if p.symlink_metadata().is_ok() {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    };
    let setup = |fx: &support::launcher::Fixture, blocked: bool| {
        let base = default_root(fx);
        charter(&base, "alpha", "act");
        routine(
            &base,
            "alpha",
            "r.md",
            &job("monitor", "daily", "alpha", ""),
        );
        routine(
            &base,
            "alpha",
            "u.md",
            &job("monitor", "daily", "alpha", ""),
        );
        charter(&base, "beta", "act");
        routine(&base, "beta", "b.md", &job("monitor", "daily", "beta", ""));
        charter(&base, "gamma", "act");
        routine(
            &base,
            "gamma",
            "g.md",
            &job("monitor", "daily", "gamma", ""),
        );
        write(&fx.tasks().join("scheduled/u.md"), "## Agent: alpha\n");
        lock(fx, "app/agents/alpha/routines/u.md");
        lock(fx, "app/agents/beta/AGENT.md");
        lock(fx, "app/agents/gamma/routines");
        lock(fx, "tasks/scheduled/u.md");
        if blocked {
            charter(&base, "blocked", "act");
            lock(fx, "app/agents/blocked");
        }
    };
    for blocked in [false, true] {
        let (bx, _) = fixture("");
        let (rx, cfg) = fixture("");
        setup(&bx, blocked);
        setup(&rx, blocked);
        for mode in [
            Mode::List,
            Mode::Validate,
            Mode::Show("r"),
            Mode::Publish(None),
        ] {
            let b = bash(&bx, mode);
            let r = rust(&rx, &cfg, mode);
            assert_eq!(r, b, "blocked={blocked} {mode:?}");
        }
        let mode = Mode::Show("u");
        let (mut b, mut r) = (bash(&bx, mode), rust(&rx, &cfg, mode));
        eprintln!(
            "show u: bash stderr:\n{}rust stderr:\n{}",
            b.stderr, r.stderr
        );
        assert!(!b.stderr.is_empty() && !r.stderr.is_empty());
        b.stderr.clear();
        r.stderr.clear();
        assert_eq!(r, b, "blocked={blocked} show u");
        assert_eq!(r.status, 1);
        unlock(&bx);
        unlock(&rx);
    }
}
