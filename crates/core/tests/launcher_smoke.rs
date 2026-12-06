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
