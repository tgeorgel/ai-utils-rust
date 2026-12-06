//! Smoke tests for the launcher harness (`support::launcher`).

#[macro_use]
mod support;

use std::path::Path;

use support::launcher::Fixture;

#[test]
fn bash_dry_run_on_empty_inbox() {
    bashref_test!();
    let fx = Fixture::new();
    fx.config("default_runner=alpha\n");
    fx.provider("alpha");
    let run = fx.bash(&["--dry-run"], &[]);
    assert_eq!(run.status, 1, "stderr: {}", run.stderr);
    assert_eq!(
        run.stdout,
        "runner: automatic\nwould claim: (nothing eligible)\n"
    );
}

#[test]
fn mask_replaces_timestamps_and_tree() {
    let masked = support::mask(
        "a 2026-12-06 09:41 b 2026-12-06 09:41:07 c 2026-12-06 d /x/tree/inbox/t.md",
        Path::new("/x/tree"),
    );
    assert_eq!(masked, "a <TS> b <TS> c 2026-12-06 d <TREE>/inbox/t.md");
}

#[test]
fn snapshot_and_clone_tree_agree() {
    let fx = Fixture::new();
    fx.task("one", "# one\n", 1_000);
    let copy = fx.clone_tree();
    assert_eq!(fx.snapshot(), copy.snapshot());
    assert_eq!(
        std::fs::metadata(fx.tasks().join("inbox/one.md"))
            .unwrap()
            .modified()
            .unwrap(),
        std::fs::metadata(copy.tasks().join("inbox/one.md"))
            .unwrap()
            .modified()
            .unwrap()
    );
}

#[test]
fn date_shim_fixes_the_clock() {
    bashref_test!();
    let fx = Fixture::new();
    let out = std::process::Command::new(fx.root().join("bin/date"))
        .arg("+%Y-%m-%d_%H-%M %s")
        .env("TZ", "UTC")
        .env(
            "AIU_FIXED_EPOCH",
            support::launcher::FIXED_EPOCH.to_string(),
        )
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "2026-12-06_09-41 1796550060\n"
    );
    // A call naming its own date is not overridden.
    let out = std::process::Command::new(fx.root().join("bin/date"))
        .args(["-d", "@0", "+%Y"])
        .env("TZ", "UTC")
        .env(
            "AIU_FIXED_EPOCH",
            support::launcher::FIXED_EPOCH.to_string(),
        )
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "1970\n");
}

#[test]
fn bash_run_with_script_provider_records_one_call() {
    bashref_test!();
    let fx = Fixture::new();
    fx.config("default_runner=alpha\n");
    fx.script_provider("alpha");
    fx.respond(1, 0, None, "## Summary\ndone\n");
    let task = fx.task("plain", "# plain\n\nDo the thing.\n", 1_000);
    let run = fx.bash(&["--run", task.to_str().unwrap()], &[]);
    assert_eq!(
        run.status, 0,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    let calls = fx.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let prompt = String::from_utf8(calls[0].prompt.clone()).unwrap();
    assert!(prompt.starts_with("AUTONOMOUS MODE:"), "{prompt}");
    assert!(
        prompt.ends_with("extra for plain.md\n\n# plain\n\nDo the thing."),
        "{prompt}"
    );
    assert_eq!(calls[0].args, ["", "", "2700"]);
}
