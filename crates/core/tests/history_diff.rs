//! Differential: bash `ai-history` against `history::run`, the project
//! list and `--facts`, on ONE tree per case (both write nothing, so both
//! read the same directory order). Compared as bytes: stdout, stderr and
//! the status; the tree under `tasks/` must be unchanged by each side
//! (bytes, mode, mtime) and no agent call made. The plain palette (bash's
//! stdout is not a terminal), and once the marker palette (bash under
//! `script` with a marker `tput`).
//!
//! Masks: `<TREE>` (the fixture root).

#[macro_use]
mod support;

use std::fs;
use std::time::{Duration, SystemTime};
use support::diff::same;
use support::history::{
    BASE, Hx, Inv, Side, assert_untouched, bash_side, brief_b, rust_side, shell_tree,
};
use support::launcher::git_in;

/// Runs every invocation on `hx`, bash then Rust; each pair must be equal
/// and neither may touch the tree. Returns the Rust sides.
fn compare(name: &str, hx: &Hx, invs: &[Inv]) -> Vec<Side> {
    eprintln!("case {name}");
    invs.iter()
        .map(|inv| {
            let what = format!("{name} {inv:?}");
            let bash = assert_untouched(hx, &what, || bash_side(hx, inv));
            let rust = assert_untouched(hx, &what, || rust_side(hx, inv));
            same(&rust, &bash, &what, "history-diff-mismatch");
            rust
        })
        .collect()
}

fn shell() -> Hx {
    let hx = Hx::new(BASE);
    shell_tree(&hx);
    hx
}

fn set_mtime(p: &std::path::Path, t: SystemTime) {
    fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

#[test]
fn history_facts_match_bash() {
    bashref_test!();
    let hx = shell();
    let sides = compare(
        "shell",
        &hx,
        &[
            Inv::list(),
            Inv::facts("demo"),
            Inv::facts("other"),
            Inv::facts("idle"),
            Inv::facts("iso"),
            Inv::facts("DEMO-ALIAS"),
            Inv::facts("../x/demo"),
            Inv::facts("demo").n("1"),
            Inv::facts("demo").n("007"),
            Inv::facts("demo").n("00"),
            Inv::facts("demo").n("0"),
            Inv::facts("demo").n("x"),
            Inv::facts("demo").n(""),
            Inv::list().n("0"),
            Inv::facts("no-such-project"),
            Inv::facts("no-such-project").n("x"),
        ],
    );
    assert!(sides[1].out().contains("✗ broken"), "{}", sides[1].out());
    assert_eq!(sides[14].status, 1);

    let hx = shell();
    edge_tree(&hx);
    let sides = compare(
        "edges",
        &hx,
        &[
            Inv::list(),
            Inv::facts("demo"),
            Inv::facts("demo").n("3"),
            Inv::facts("other"),
            Inv::facts("iso"),
            Inv::facts("odd"),
            Inv::facts("home"),
        ],
    );
    let demo = sides[1].out();
    assert!(
        demo.contains("… and 3 more in ~/tasks/suggestions/"),
        "{demo}"
    );
    assert!(
        !demo.contains("linked"),
        "a symlink in done/ is skipped:\n{demo}"
    );
    let iso = sides[4].out();
    for action in [
        "ready to merge into feature/x",
        "tasks still to run",
        "a task failed review",
    ] {
        assert!(iso.contains(action), "{action}:\n{iso}");
    }
    assert!(iso.contains("ready to merge into odd\tbase"), "%b:\n{iso}");
    assert!(
        sides[6].out().starts_with("home   ~X/elsewhere"),
        "{}",
        sides[6].out()
    );

    let hx = shell();
    compare(
        "colour",
        &hx,
        &[
            Inv::list().tty(),
            Inv::facts("demo").tty(),
            Inv::facts("iso").tty(),
        ],
    );

    let hx = Hx::bare(BASE);
    compare(
        "empty tree",
        &hx,
        &[Inv::list(), Inv::facts("demo"), Inv::list().n("x")],
    );
}

/// The edge cases added to the shell tree.
fn edge_tree(hx: &Hx) {
    let b = brief_b(hx);
    // `## Projects` is a prefix match; a whitespace-only line under
    // `## Project` ends the search with an empty token (not indexed).
    hx.put(
        "done/2026-10-08_10-00_2026-10-08_plural.task.md",
        "## Projects\nother\n",
    );
    hx.put(
        "done/2026-10-08_10-00_2026-10-08_plural.md",
        "## Summary\n1. **Plural** `heading` works! And more.\n",
    );
    hx.put(
        "done/2026-10-08_11-00_2026-10-08_blank.task.md",
        "## Project\n   \nother\n",
    );
    // A symlinked task file in done/ (find -type f skips it).
    hx.put("elsewhere/linked.task.md", "## Project\ndemo\n");
    std::os::unix::fs::symlink(
        hx.t("elsewhere/linked.task.md"),
        hx.t("done/2026-10-09_10-00_2026-10-09_linked.task.md"),
    )
    .unwrap();
    // A summary over 110 bytes, cut at 107 inside `é`; a fenced message
    // with a language tag and blank lines; a report with neither section;
    // a name with no time; CRLF; inline and indented `## Brief`.
    hx.task(
        "done/2026-10-06_08-00_2026-10-06_long.task.md",
        "demo",
        Some(&format!("`{b}` trailing words")),
    );
    hx.put(
        "done/2026-10-06_08-00_2026-10-06_long.md",
        format!("## Summary\n\n  {}é and no stop\n", "a".repeat(104)),
    );
    hx.task(
        "done/2026-10-06_09-00_2026-10-06_fenced.task.md",
        "demo",
        Some("~/tasks/briefs/demo-second-brief.md"),
    );
    hx.put(
        "done/2026-10-06_09-00_2026-10-06_fenced.md",
        "## Suggested Commit Message\n\n```text\n\n   - fenced: subject. Body?\n```\n## Summary\nnot this\n",
    );
    hx.put(
        "done/2026-10-06_x-notime.task.md",
        "## Project\r\ndemo\r\n\r\n## Brief: rel/dir/demo-third-brief.md\r\n",
    );
    hx.put("done/2026-10-06_x-notime.md", "## Notes\nnothing\n");
    hx.put(
        "done/2026-10-06_10-00_2026-10-06_indented.task.md",
        "## Project\ndemo\n## Brief\n  /abs/demo-indented-brief.md\n",
    );
    hx.put(
        "done/2026-10-06_10-30_2026-10-06_bytes.task.md",
        "## Project\ndemo\n",
    );
    hx.put(
        "done/2026-10-06_10-30_2026-10-06_bytes.md",
        b"## Summary\nraw \xff\xfe bytes. after\n".as_slice(),
    );
    // More than ten briefs, sorted by their first task.
    for i in 0..11 {
        hx.task(
            &format!("backlog-for-review/2026-11-{:02}_many-{i}.md", i + 1),
            "demo",
            Some(&format!("/b/demo-many-{i}-brief.md")),
        );
    }
    // Queued and review lists in directory order (created unsorted).
    for name in ["zeta", "alpha", "mid", "beta"] {
        hx.task(&format!("inbox/2026-10-07_{name}.md"), "demo", None);
        hx.task(&format!("review/2026-10-07_{name}.md"), "demo-alias", None);
    }
    for name in ["run-b", "run-a"] {
        hx.task(&format!("run/2026-10-07_{name}.md"), "demo", None);
    }
    // Seven suggestions, five at one mtime (the name breaks the tie), one
    // newer, one with no `# ` title, a dotfile (find lists it).
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_790_000_000);
    for name in ["s-c", "s-a", "s-e", "s-b", "s-d"] {
        let p = hx.put(
            &format!("suggestions/{name}.md"),
            format!("# Title {name}\n\n## Project\ndemo\n"),
        );
        set_mtime(&p, t0);
    }
    let p = hx.put("suggestions/s-new.md", "#no title\n## Project\ndemo\n");
    set_mtime(&p, t0 + Duration::from_secs(60));
    let p = hx.put("suggestions/.s-dot.md", "# Dotfile\n## Project\ndemo\n");
    set_mtime(&p, t0 - Duration::from_secs(60));

    // Worktree actions on iso: wait (a queued task of the brief), fix (one
    // in review), done (merged: not listed), merge into a base holding a
    // backslash (printf %b).
    let repo = hx.root().join("Projects/iso");
    for br in [
        "ai/iso-live-brief",
        "ai/iso-fix-brief",
        "ai/merged",
        "ai/iso-odd-brief",
    ] {
        git_in(&repo, &["branch", br, "main"]);
    }
    git_in(&repo, &["checkout", "-q", "ai/iso-odd-brief"]);
    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "odd"]);
    git_in(&repo, &["checkout", "-q", "main"]);
    hx.task(
        "inbox/2026-10-07_live.md",
        "iso",
        Some("~/tasks/briefs/iso-live-brief.md"),
    );
    hx.task(
        "review/2026-10-07_fix.md",
        "iso",
        Some("~/tasks/briefs/iso-fix-brief.md"),
    );
    hx.put(
        "briefs/done/iso-odd-brief.md",
        "## Base Branch: `odd\\tbase`\n",
    );
    hx.task(
        "done/2026-10-07_10-00_2026-10-07_odd.task.md",
        "iso",
        Some("~/tasks/briefs/done/iso-odd-brief.md"),
    );
    // An unknown isolation; a working directory under a HOME-prefixed name.
    hx.put(
        "projects/odd.md",
        "## Working Directory\n/opt/odd\n\n## Isolation: sideways\n",
    );
    hx.put(
        "projects/home.md",
        format!("## Working Directory\n{}X/elsewhere\n", hx.root().display()),
    );
}

/// Departure, pinned (non-root only: root reads any file). An unreadable
/// task file stops bash's index: gawk's `fatal: cannot open file` ends the
/// `xargs` batch, so every file after it (the rest of `done/`, then the
/// queues) is dropped. Rust skips that one file and reads on, silently.
#[test]
fn history_nonroot_unreadable_task() {
    bashref_test!();
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root ignores mode bits");
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let hx = shell();
    let rel = "done/2026-10-02_09-30_2026-10-02_second-step.task.md";
    fs::set_permissions(hx.t(rel), fs::Permissions::from_mode(0o000)).unwrap();
    let inv = Inv::facts("demo");
    let bash = assert_untouched(&hx, "bash", || bash_side(&hx, &inv));
    let rust = assert_untouched(&hx, "rust", || rust_side(&hx, &inv));
    assert!(
        bash.err().contains(&format!(
            "fatal: cannot open file `<TREE>/tasks/{rel}' for reading: Permission denied"
        )),
        "{bash:?}"
    );
    assert!(
        bash.out()
            .contains("queued 0 · in review 0 · awaiting your review 0 · suggestions 1"),
        "{}",
        bash.out()
    );
    assert_eq!((rust.status, rust.err()), (0, String::new()), "{rust:?}");
    assert!(
        rust.out()
            .contains("queued 1 · in review 1 · awaiting your review 1 · suggestions 1"),
        "{}",
        rust.out()
    );
    assert!(!rust.out().contains("second-step"), "{}", rust.out());
}
