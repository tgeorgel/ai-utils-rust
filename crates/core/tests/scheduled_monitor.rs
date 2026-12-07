//! The monitor kind of `scheduled::jobs_run`: what a run that did not
//! happen leaves behind (nothing), and what a `read` monitor is shown. The
//! byte comparison with bash is `scheduled_monitor_diff.rs`.
#[macro_use]
mod support;

use ai_core::scheduled::monitor::{
    NO_PREV, NOSTUB, PROMPT, SNAP_REFRESHED, STUB_NO_PROJECT, STUB_PROJECT, STUB_READ,
    extract_block, monitor_prompt,
};
use pretty_assertions::assert_eq;
use std::time::{Duration, SystemTime};
use support::launcher::Fixture;
use support::sched::{Inv, MAILER, fixed_now, fixture, job, rust_side, serial, set_mtime};

const RUNNER: &str = "default_runner=fake\n";
const SNAP: &str = "===SNAPSHOT===\nstate\n===END===\n===SIGNAL===\nno\n===END===\n";

fn monitor(extra: &str) -> String {
    format!("## Kind: monitor\n## Schedule: daily\n{extra}\nWatch the thing.\n")
}

fn state(fx: &Fixture) -> std::path::PathBuf {
    fx.tasks().join("scheduled/.state")
}

#[test]
fn read_monitor_never_sees_stub_template() {
    let _s = serial();
    let (fx, cfg) = fixture(RUNNER);
    std::fs::create_dir_all(fx.tasks().join("projects")).unwrap();
    std::fs::write(fx.tasks().join("projects/demo.md"), "# demo\n").unwrap();
    job(
        &fx,
        "w.md",
        &monitor("## Project: demo\n## Agent: ops\n## Permission: read\n"),
    );
    let (side, _) = rust_side(&fx, &cfg, &Inv::show_prompt());
    assert!(
        side.stdout
            .starts_with("ai-scheduled: job 'w': permission 'read' — suggestion stub suppressed\n"),
        "{}",
        side.stdout
    );
    assert!(
        !side.stdout.contains("===SUGGESTION===\nslug:"),
        "{}",
        side.stdout
    );
    assert!(
        side.stdout.contains("4. This routine runs at permission level 'read', so DO NOT output a ===SUGGESTION=== block"),
        "{}",
        side.stdout
    );

    // The same job as `propose` is shown the template.
    job(
        &fx,
        "w.md",
        &monitor("## Project: demo\n## Agent: ops\n## Permission: propose\n"),
    );
    let (side, _) = rust_side(&fx, &cfg, &Inv::show_prompt());
    assert!(
        side.stdout.contains("===SUGGESTION===\nslug:"),
        "{}",
        side.stdout
    );
    assert!(side.calls.is_empty());
    assert!(
        side.tree
            .keys()
            .all(|k| k == "scheduled/w.md" || k == "projects/demo.md"),
        "{:?}",
        side.tree
    );
}

#[test]
fn failed_send_stamps_nothing() {
    let _s = serial();
    let (fx, cfg) = fixture(RUNNER);
    let mailer = MAILER
        .replace("$MAIL_LOG", &fx.root().join("mail").to_string_lossy())
        .replace("${MAIL_EXIT:-0}", "1");
    std::fs::write(fx.root().join("fakemail"), mailer).unwrap();
    job(
        &fx,
        "w.md",
        &monitor("## Agent: ops\n## Permission: act\n## Routes: message, brief\n"),
    );
    fx.respond(
        1,
        0,
        None,
        &format!(
            "{SNAP}===MESSAGE===\nsubject: one\n---\nfirst\n===END===\n===BRIEF===\nslug: b\n---\nx\n===END===\n"
        ),
    );
    let (side, _) = rust_side(&fx, &cfg, &Inv::force());
    assert!(
        side.stdout.contains("message FAILED to send"),
        "{}",
        side.stdout
    );
    assert_eq!(side.mails.len(), 1, "the failing send was attempted");
    assert!(!state(&fx).exists(), "no .run, snapshot or memory");
    assert!(!fx.tasks().join("briefs").exists());
    assert_eq!(
        side.notifications,
        [
            "-u critical ai-scheduled: message failed w: could not email the operator; the run will be retried."
        ]
    );
}

#[test]
fn cooldown_untouched_by_good_call() {
    let _s = serial();
    let (fx, cfg) = fixture(&format!("{RUNNER}auth_cooldown_min=5\n"));
    job(&fx, "w.md", &monitor(""));
    let marker = fx.tasks().join(".auth-cooldown-fake");
    std::fs::write(&marker, "").unwrap();
    let aged = SystemTime::from(fixed_now()) - Duration::from_secs(600);
    set_mtime(&marker, aged);
    fx.respond(1, 0, None, SNAP);
    let (side, _) = rust_side(&fx, &cfg, &Inv::force());
    assert_eq!(side.calls.len(), 1, "a lapsed cooldown lets the call run");
    assert!(state(&fx).join("w.run").exists());
    let mtime = std::fs::metadata(&marker).unwrap().modified().unwrap();
    assert_eq!(mtime, aged, "a good call neither clears nor touches it");

    // A fresh marker skips the job: no call, no state.
    std::fs::remove_dir_all(state(&fx)).unwrap();
    set_mtime(&marker, SystemTime::from(fixed_now()));
    let (side, _) = rust_side(&fx, &cfg, &Inv::force());
    assert_eq!(
        side.stdout,
        "ai-scheduled: job 'w': skipped, runner 'fake' is in auth cooldown — retries once it lapses\n"
    );
    assert_eq!(side.calls.len(), 1, "no new call");
    assert!(!state(&fx).exists());
}

#[test]
fn memory_only_on_conclusive_run() {
    let _s = serial();
    let agent = monitor("## Agent: ops\n## Permission: propose\n");
    let memory = |fx: &Fixture| state(fx).join("w.memory.md");

    // auth, 124, empty: one call each, nothing written.
    for (rc, stderr, text, line) in [
        (
            1,
            Some("STUB-AUTH-FAIL"),
            "",
            "auth failure on runner 'fake' — deferred, no state write, that runner paused",
        ),
        (
            124,
            None,
            SNAP,
            "monitor timed out after 30m — inconclusive, deferred (no state write)",
        ),
        (
            0,
            None,
            "\n\n",
            "monitor returned nothing (exit 0) — inconclusive, deferred (no state write)",
        ),
    ] {
        let (fx, cfg) = fixture(RUNNER);
        job(&fx, "w.md", &agent);
        fx.respond(1, rc, stderr, text);
        let (side, _) = rust_side(&fx, &cfg, &Inv::force());
        assert_eq!(side.stdout, format!("ai-scheduled: job 'w': {line}\n"));
        assert!(!memory(&fx).exists(), "{line}");
        assert!(!state(&fx).exists(), "{line}");
    }

    // A dry run: no call, no memory.
    let (fx, cfg) = fixture(RUNNER);
    job(&fx, "w.md", &agent);
    let (side, _) = rust_side(&fx, &cfg, &Inv::dry_run());
    assert!(side.calls.is_empty());
    assert!(!state(&fx).exists());

    // A conclusive run writes one line.
    fx.respond(1, 0, None, SNAP);
    rust_side(&fx, &cfg, &Inv::force());
    let m = std::fs::read_to_string(memory(&fx)).unwrap();
    assert_eq!(m, "2026-12-06 09:41 | perm=propose | signal=no | nothing\n");
}

/// The double-quoted assignment `<name>="…"` in `src`, the n-th one.
fn assigned(src: &str, name: &str, n: usize) -> String {
    let open = format!("{name}=\"");
    let mut from = 0;
    for _ in 0..=n {
        from += src[from..].find(&open).unwrap_or_else(|| panic!("{name}")) + open.len();
    }
    let len = src[from..].find('"').unwrap();
    let raw = &src[from..from + len];
    assert!(!raw.contains(['\\', '`']), "{raw}");
    raw.to_owned()
}

/// Joins `pieces` with `$<name>` between them: the bash text they were
/// split from.
fn joined(pieces: &[&str], names: &[&str]) -> String {
    assert_eq!(pieces.len(), names.len() + 1);
    let mut out = pieces[0].to_owned();
    for (n, p) in names.iter().zip(&pieces[1..]) {
        out.push('$');
        out.push_str(n);
        out.push_str(p);
    }
    out
}

#[test]
fn texts_derive_from_reference() {
    let src = support::bashref::cut_functions(
        &support::bashref::ai_scheduled_source(),
        &["dispatch_monitor"],
    );
    assert_eq!(assigned(&src, "prev", 0), NO_PREV);
    assert_eq!(assigned(&src, "nostub", 0), NOSTUB);
    assert_eq!(
        assigned(&src, "stub_spec", 0),
        format!("{STUB_READ}$nostub")
    );
    assert_eq!(
        assigned(&src, "stub_spec", 1),
        joined(
            &STUB_PROJECT,
            &["project", "project", "project", "project", "slug"]
        )
    );
    assert_eq!(
        assigned(&src, "stub_spec", 2),
        format!("{STUB_NO_PROJECT}$nostub")
    );
    assert_eq!(
        assigned(&src, "prompt", 0),
        joined(
            &PROMPT,
            &[
                "perm_block",
                "stub_spec",
                "routes_spec",
                "body",
                "prev",
                "mem_block"
            ]
        )
    );
    assert_eq!(assigned(&src, "snap_note", 0), SNAP_REFRESHED);
    // The other `snap_note` and the show_prompt frame are in the log lines.
    assert_eq!(
        assigned(&src, "snap_note", 1),
        "previous snapshot kept (none returned)"
    );
    // A `$name` in a part is never expanded again.
    let p = monitor_prompt(["", "$stub_spec", "", "$prev", "$mem_block", ""]);
    assert!(p.contains("4. $stub_spec\n"), "{p}");
    assert!(p.ends_with("--- PREVIOUS SNAPSHOT (what you reported last time) ---\n$mem_block"));
}

#[test]
fn extract_block_like_awk() {
    let t = "x\n===S===\na\n===S===\nb\n===END=== tail\n===S===\nc\n===END===";
    assert_eq!(
        extract_block(t, "===S==="),
        "a\nb",
        "a second start is skipped, the first END ends it"
    );
    assert_eq!(
        extract_block("===S===\r\na\n===END===", "===S==="),
        "",
        "CRLF never matches"
    );
    assert_eq!(
        extract_block("===S===\nopen\n\n\n", "===S==="),
        "open",
        "to the end, newlines stripped"
    );
    assert_eq!(extract_block(" ===S===\na", "===S==="), "");
}

/// The window under the injected clock (`deps.now`, here the fixed
/// instant): a marker is active until exactly `auth_cooldown_min * 60`
/// seconds have passed, and clear from then on. A non-numeric window is
/// never active (bash's `find` fails).
#[test]
fn cooldown_window_on_injected_clock() {
    let now = SystemTime::from(fixed_now());
    for (cfg, age, active) in [
        ("auth_cooldown_min=5\n", 5 * 60 - 1, true),
        ("auth_cooldown_min=5\n", 5 * 60, false),
        ("", 30 * 60 - 1, true),
        ("", 30 * 60, false),
        ("auth_cooldown_min=abc\n", 0, false),
    ] {
        let (fx, cfg) = fixture(&format!("{RUNNER}{cfg}"));
        job(&fx, "w.md", &monitor(""));
        let marker = fx.tasks().join(".auth-cooldown-fake");
        std::fs::write(&marker, "").unwrap();
        set_mtime(&marker, now - Duration::from_secs(age));
        let (side, _) = rust_side(&fx, &cfg, &Inv::dry_run());
        assert_eq!(
            side.stdout.contains("is in auth cooldown"),
            active,
            "{cfg:?} age {age}: {}",
            side.stdout
        );
    }
}
