//! Differential: bash `ai-history` against `history::run`, the project
//! list, `--facts` and the paragraph view, on ONE tree per case (so both
//! read the same directory order; the view's `.history/` and call log are
//! put back between the sides, `support::history::both_sides`). Compared as bytes: stdout, stderr and
//! the status; the tree under `tasks/` must be unchanged by each side
//! (bytes, mode, mtime) and no agent call made. The plain palette (bash's
//! stdout is not a terminal), and once the marker palette (bash under
//! `script` with a marker `tput`).
//!
//! The paragraph view also compares the calls (prompt, model, `<WORKDIR>`,
//! timeout, the working directory's listing) and `.history/` (bytes and
//! mode); nothing outside `.history/` may change.
//!
//! Locale: `Fixture::command` clears the environment, so bash and its
//! tools (`sort`, `grep`, `sed`, `fold`, `head -c`) run in the C locale,
//! byte-wise, as Rust does; `compare` asserts no `LANG`/`LC_*` reaches it.
//!
//! Masks: `<TREE>` (the fixture root).

#[macro_use]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, SystemTime};
use support::diff::{lossy_prompts, same};
use support::history::{
    BASE, C_LOCALE, Hx, Inv, Side, assert_untouched, bash_side, both_sides, brief_b, rust_side,
    shell_tree,
};
use support::launcher::git_in;

/// Runs every invocation on `hx`, bash then Rust; each pair must be equal
/// and neither may touch the tree. Returns the Rust sides.
fn compare(name: &str, hx: &Hx, invs: &[Inv]) -> Vec<Side> {
    eprintln!("case {name}");
    c_locale(hx);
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

/// The bash side runs with `LC_ALL=C` and no other locale variable: a probe
/// script run through the same `Fixture::command` + `C_LOCALE` as
/// `bash_side` prints what a bash process there sees.
fn c_locale(hx: &Hx) {
    let probe = hx.root().join("app/probe-locale");
    fs::write(
        &probe,
        "#!/bin/bash\nprintf 'LC_ALL=%s LANG=%s\\n' \"${LC_ALL-unset}\" \"${LANG-unset}\"\nenv | grep -E '^(LANG|LC_)' | sort\n",
    )
    .unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();
    let out = hx
        .fx
        .command("probe-locale", &[], C_LOCALE)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "LC_ALL=C LANG=unset\nLC_ALL=C\n",
        "the bash side's locale"
    );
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
/// queues) is dropped. Rust skips that one file, says so in one line, and
/// reads on.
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
    assert_eq!(
        (rust.status, rust.err()),
        (
            0,
            format!("ai-history: cannot read <TREE>/tasks/{rel}: Permission denied\n")
        ),
        "{rust:?}"
    );
    assert!(
        rust.out()
            .contains("queued 1 · in review 1 · awaiting your review 1 · suggestions 1"),
        "{}",
        rust.out()
    );
    assert!(!rust.out().contains("second-step"), "{}", rust.out());
}

// ── WHERE THINGS STAND ─────────────────────────────────────────────────────

/// One paragraph-view step: call 1 answers `answer` (status, stderr line,
/// bytes) on each side; the sides must be equal. Returns Rust's.
fn step(hx: &Hx, what: &str, inv: Inv, answer: Option<(i32, Option<&str>, &str)>) -> Side {
    eprintln!("step {what}");
    c_locale(hx);
    match answer {
        Some((rc, err, text)) => hx.respond(1, rc, err, text),
        None => {
            let _ = fs::remove_file(hx.root().join("script/responses/1"));
        }
    }
    let (mut bash, mut rust) = both_sides(hx, &inv, what);
    // The demo prompts carry a summary cut inside `é` (lossy-prompt family).
    if bash
        .calls
        .iter()
        .any(|c| std::str::from_utf8(&c.prompt.0).is_err())
    {
        lossy_prompts(&mut bash.calls, &mut rust.calls);
    }
    same(&rust, &bash, what, "history-diff-mismatch");
    rust
}

fn touch_at(p: &std::path::Path, t: SystemTime) {
    if !p.exists() {
        fs::write(p, "").unwrap();
    }
    set_mtime(p, t);
}

/// The view tree: the shell tree, a report for the review task (two
/// attempts: the last one counts), and a summary cut by
/// `head -c 2500` inside `é`.
fn view_tree() -> Hx {
    let hx = shell();
    hx.put(
        "done/2026-10-01_07-00_2026-10-01_broken.md",
        "## Summary\nfirst attempt.\n",
    );
    hx.put(
        "done/2026-10-02_07-00_2026-10-02_broken.md",
        "# r\n## Summary\nBroke on the import.\n## Summary again\nkept\n## Next\nnot this\n",
    );
    hx.task("done/2026-10-03_08-00_2026-10-03_big.task.md", "demo", None);
    hx.put(
        "done/2026-10-03_08-00_2026-10-03_big.md",
        format!("## Summary\n{}é tail\n", "a".repeat(2499)),
    );
    hx
}

#[test]
fn history_stand_matches_bash() {
    bashref_test!();
    let mut hx = view_tree();
    let first = "First paragraph. It says where demo stands.";
    let s = step(&hx, "first view", Inv::view("demo"), Some((0, None, first)));
    assert_eq!(s.calls.len(), 1);
    assert!(s.out().contains(first), "{}", s.out());
    let prompt = String::from_utf8_lossy(&s.calls[0].prompt.0).into_owned();
    assert!(
        prompt.ends_with("--- broken (FAILED, in review/) ---\nBroke on the import.\nkept"),
        "{prompt}"
    );
    assert!(
        prompt.contains(&format!("{}\u{fffd}\n--- second-step", "a".repeat(2499))),
        "cut inside é"
    );
    let s = step(&hx, "cached view", Inv::view("demo"), None);
    assert!(s.calls.is_empty());
    step(
        &hx,
        "refresh",
        Inv::view("demo").refresh(),
        Some((0, None, "Refreshed.")),
    );
    hx.task(
        "done/2026-10-06_10-00_2026-10-06_fourth-step.task.md",
        "demo",
        None,
    );
    let s = step(
        &hx,
        "new task",
        Inv::view("demo"),
        Some((0, None, "Second paragraph.")),
    );
    assert!(s.out().contains("Second paragraph."), "{}", s.out());

    // Failed refreshes: the cache is kept, marked STALE with the reason.
    hx.task(
        "done/2026-10-06_11-00_2026-10-06_fifth-step.task.md",
        "demo",
        None,
    );
    let s = step(
        &hx,
        "empty answer",
        Inv::view("demo"),
        Some((3, None, "  \n\t\n")),
    );
    assert!(
        s.out().contains("STALE") && s.out().contains("empty answer (exit 3)"),
        "{}",
        s.out()
    );
    step(
        &hx,
        "timeout",
        Inv::view("demo"),
        Some((124, None, "late text")),
    );
    step(
        &hx,
        "auth",
        Inv::view("demo"),
        Some((1, Some("STUB-AUTH-FAIL"), "")),
    );
    assert!(!hx.t(".auth-cooldown-stub").exists());
    let marker = hx.t(".auth-cooldown-stub");
    // Bash's `find -mmin` reads the wall clock, Rust `deps.now`
    // (`FIXED_EPOCH`, in the past): a marker at the wall clock is in the
    // window for both, but says nothing about the window's edge on the Rust
    // side. That edge (29 min in, 31 min out, on the injected clock) is
    // pinned by `history::cooldown_runner_not_called`.
    touch_at(&marker, SystemTime::now());
    let s = step(&hx, "cooldown", Inv::view("demo"), Some((0, None, "never")));
    assert!(
        s.calls.is_empty() && s.out().contains("is in auth cooldown"),
        "{s:?}"
    );
    touch_at(
        &marker,
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000),
    );
    let s = step(
        &hx,
        "expired cooldown",
        Inv::view("demo"),
        Some((2, None, "")),
    );
    assert_eq!(s.calls.len(), 1);
    fs::remove_file(&marker).unwrap();
    hx.set_config("default_runner=nonexistent\nhistory_runner=missing\n");
    step(&hx, "unusable provider", Inv::view("demo"), None);
    hx.set_config("auth_cooldown_min=30\n");
    let s = step(&hx, "no runner", Inv::view("demo"), None);
    assert!(
        s.out()
            .contains("no history_runner or default_runner in config"),
        "{}",
        s.out()
    );
    hx.set_config(BASE);
    let s = step(
        &hx,
        "exit 2 with text",
        Inv::view("demo"),
        Some((2, None, "Text despite exit 2.")),
    );
    assert!(!s.out().contains("STALE"), "{}", s.out());
    let s = step(
        &hx,
        "failed refresh, up to date",
        Inv::view("demo").refresh(),
        Some((1, None, "")),
    );
    assert!(!s.out().contains("STALE"), "{}", s.out());

    // Folding at 78 inside a long word; blank lines and runs of spaces.
    hx.task(
        "done/2026-10-06_12-00_2026-10-06_sixth-step.task.md",
        "demo",
        None,
    );
    let long = format!(
        "  Line one   has\t runs.\n\n\n  Second line with a {} word and more words to wrap at seventy-eight columns, more and more text here.\n   \n\n",
        "x".repeat(100)
    );
    let s = step(&hx, "fold", Inv::view("demo"), Some((0, None, &long)));
    assert!(
        s.out().contains(&format!("\n  {}\n", "x".repeat(78))),
        "{}",
        s.out()
    );
    let words = format!("{} {} end", "w".repeat(78), "v".repeat(10));
    step(
        &hx,
        "fold at a blank",
        Inv::view("demo").refresh(),
        Some((0, None, &words)),
    );
    let mut cfg = BASE.to_owned();
    cfg.push_str("history_model=big\n");
    hx.set_config(&cfg);
    let s = step(
        &hx,
        "model alias",
        Inv::view("demo").refresh(),
        Some((0, None, "Big.")),
    );
    assert_eq!(s.calls[0].args[0], "stub-large");
    hx.set_config(BASE);
    step(
        &hx,
        "tty",
        Inv::view("demo").refresh().tty(),
        Some((0, None, "Coloured.")),
    );
    hx.task(
        "done/2026-10-06_13-00_2026-10-06_seventh-step.task.md",
        "demo",
        None,
    );
    step(
        &hx,
        "tty stale",
        Inv::view("demo").tty(),
        Some((1, None, "")),
    );

    // `%b` in the note: a hand-written cache (a backslash cannot reach
    // `why`: the config refuses one in a runner name).
    hx.put(
        ".history/demo.md",
        "fingerprint: not-this\nwritten: \\101\\0102 \\x43\nfingerprint: no\n\ntasks: no\nhand text \\101\n",
    );
    hx.set_config("default_runner=nonexistent\nhistory_runner=missing\n");
    let s = step(&hx, "%b note", Inv::view("demo"), None);
    assert!(s.out().contains("written AB C, from  finished tasks; could not refresh: runner 'missing' has no usable provider"), "{}", s.out());
    hx.put(
        ".history/demo.md",
        "fingerprint: not-this\nwritten: w\ntasks: 3\\c cut\n\nhand text\n",
    );
    let s = step(&hx, "%b \\c", Inv::view("demo"), None);
    assert!(s.out().contains("from 3  hand text\n"), "{}", s.out());
    let s = step(&hx, "no summary", Inv::view("other"), None);
    assert!(
        s.out()
            .contains("no summary yet: runner 'missing' has no usable provider"),
        "{}",
        s.out()
    );
    hx.put(
        ".history/demo.md",
        "fingerprint: x\r\nwritten: w\r\n\r\nCRLF text\r\n",
    );
    step(&hx, "CRLF cache", Inv::view("demo"), None);
    hx.put(".history/demo.md", "fingerprint: x\nno blank line\n");
    step(&hx, "no blank line", Inv::view("demo"), None);
    hx.set_config(BASE);

    // An empty project (the lone newline of the fingerprint), a worktree
    // project (its branch lines), an unknown project.
    step(
        &hx,
        "empty project",
        Inv::view("idle"),
        Some((0, None, "Idle.")),
    );
    step(&hx, "empty project cached", Inv::view("idle"), None);
    step(
        &hx,
        "worktree project",
        Inv::view("iso"),
        Some((0, None, "Iso.")),
    );
    step(&hx, "worktree project cached", Inv::view("iso"), None);
    step(
        &hx,
        "no project",
        Inv::view("no-such-project"),
        Some((0, None, "x")),
    );
}

/// Review Focus: a paragraph bash wrote is shown by Rust with zero calls
/// and no STALE, and the reverse; neither side touches the cache.
#[test]
fn cache_shared_with_bash() {
    bashref_test!();
    for project in ["demo", "iso", "idle"] {
        // bash writes, Rust reads.
        let hx = view_tree();
        hx.respond(1, 0, None, "Written by bash.");
        let bash = bash_side(&hx, &Inv::view(project));
        assert_eq!(bash.calls.len(), 1, "{bash:?}");
        let cache = fs::read(hx.cache(project)).unwrap();
        hx.clear_calls();
        let rust = rust_side(&hx, &Inv::view(project));
        assert!(rust.calls.is_empty(), "{project}: Rust called: {rust:?}");
        assert!(!rust.out().contains("STALE"), "{}", rust.out());
        assert!(rust.out().contains("Written by bash."), "{}", rust.out());
        assert_eq!(fs::read(hx.cache(project)).unwrap(), cache);

        // Rust writes, bash reads.
        let hx = view_tree();
        hx.respond(1, 0, None, "Written by Rust.");
        let rust = rust_side(&hx, &Inv::view(project));
        assert_eq!(rust.calls.len(), 1, "{rust:?}");
        let cache = fs::read(hx.cache(project)).unwrap();
        hx.clear_calls();
        let bash = bash_side(&hx, &Inv::view(project));
        assert!(bash.calls.is_empty(), "{project}: bash called: {bash:?}");
        assert!(!bash.out().contains("STALE"), "{}", bash.out());
        assert!(bash.out().contains("Written by Rust."), "{}", bash.out());
        assert_eq!(fs::read(hx.cache(project)).unwrap(), cache);
    }
}

/// Carry (c): registered worktrees, one clean (prune) and one dirty
/// (commit), each with a tracked file touched but unchanged, so a `git
/// status` that may take optional locks would rewrite its index. Neither
/// side may change the main index or a worktree's.
#[test]
fn history_worktree_reads_take_no_lock() {
    bashref_test!();
    let hx = shell();
    let repo = hx.root().join("Projects/iso");
    for key in ["iso-clean-brief", "iso-dirty-brief"] {
        let wt = format!(".ai-worktrees/{key}");
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &format!("ai/{key}"),
                &wt,
                "main",
            ],
        );
        let dir = repo.join(&wt);
        fs::write(dir.join("f.txt"), "tracked\n").unwrap();
        git_in(&dir, &["add", "f.txt"]);
        git_in(&dir, &["commit", "-q", "-m", "f"]);
        set_mtime(
            &dir.join("f.txt"),
            SystemTime::now() + Duration::from_secs(5),
        );
    }
    fs::write(
        repo.join(".ai-worktrees/iso-dirty-brief/f.txt"),
        "changed\n",
    )
    .unwrap();
    let indexes = || {
        ["iso-clean-brief", "iso-dirty-brief"]
            .iter()
            .map(|k| repo.join(format!(".git/worktrees/{k}/index")))
            .chain([repo.join(".git/index")])
            .map(|p| {
                (
                    p.clone(),
                    fs::metadata(&p)
                        .ok()
                        .map(|m| (m.modified().unwrap(), m.len())),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = indexes();
    assert!(before[0].1.is_some() && before[1].1.is_some(), "{before:?}");
    let sides = compare("worktrees", &hx, &[Inv::facts("iso")]);
    let out = sides[0].out();
    assert!(
        out.contains("branch ai/iso-clean-brief  · finished, worktree removed by the next sweep"),
        "{out}"
    );
    assert!(
        out.contains("branch ai/iso-dirty-brief  ⚠ uncommitted changes, no task left"),
        "{out}"
    );
    assert_eq!(indexes(), before, "an index was rewritten");
    step(
        &hx,
        "worktrees view",
        Inv::view("iso"),
        Some((0, None, "Iso.")),
    );
    assert_eq!(indexes(), before, "an index was rewritten");
}

/// Non-root only (root reads and writes anything): a cache bash cannot
/// read ends its script at `cache_field` (`sed`, errexit, status 2) after
/// the header; a `.history/` it cannot write ends it at `mktemp`, with
/// status 1, after the call. Rust stops at the same points with the same status;
/// its one stderr line is worded differently (departure, stderr wording).
#[test]
fn history_nonroot_cache() {
    bashref_test!();
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root ignores mode bits");
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let hx = view_tree();
    hx.put(".history/demo.md", "fingerprint: x\n\nold\n");
    fs::set_permissions(hx.cache("demo"), fs::Permissions::from_mode(0o000)).unwrap();
    hx.respond(1, 0, None, "never");
    let (bash, rust) = sides_in_place(&hx, &Inv::view("demo"));
    assert_eq!(
        (rust.status, &rust.stdout, &rust.calls),
        (bash.status, &bash.stdout, &bash.calls)
    );
    assert_eq!((bash.status, bash.calls.len()), (2, 0), "{bash:?}");
    assert_eq!(
        bash.err(),
        "sed: can't read <TREE>/tasks/.history/demo.md: Permission denied\n"
    );
    assert_eq!(
        rust.err(),
        "ai-history: cannot read <TREE>/tasks/.history/demo.md: Permission denied\n"
    );

    fs::set_permissions(hx.cache("demo"), fs::Permissions::from_mode(0o644)).unwrap();
    fs::remove_file(hx.cache("demo")).unwrap();
    fs::set_permissions(hx.t(".history"), fs::Permissions::from_mode(0o555)).unwrap();
    let (mut bash, mut rust) = sides_in_place(&hx, &Inv::view("demo"));
    fs::set_permissions(hx.t(".history"), fs::Permissions::from_mode(0o755)).unwrap();
    lossy_prompts(&mut bash.calls, &mut rust.calls);
    assert_eq!(
        (rust.status, &rust.stdout, &rust.calls),
        (bash.status, &bash.stdout, &bash.calls)
    );
    assert_eq!((bash.status, bash.calls.len()), (1, 1), "{bash:?}");
    assert_eq!(
        bash.err(),
        "mktemp: failed to create file via template '<TREE>/tasks/.history/.demo.XXXXXX': Permission denied\n"
    );
    assert_eq!(
        rust.err(),
        "ai-history: cannot write <TREE>/tasks/.history: Permission denied\n"
    );
    assert_eq!(fs::read_dir(hx.t(".history")).unwrap().count(), 0);
}

/// Both sides where bash writes nothing to `.history/` (it stops first):
/// no restore, only the call log cleared between them.
fn sides_in_place(hx: &Hx, inv: &Inv) -> (Side, Side) {
    hx.clear_calls();
    let bash = bash_side(hx, inv);
    hx.clear_calls();
    let rust = rust_side(hx, inv);
    (bash, rust)
}

/// `test_history.sh`'s own setup, the vendor path: the real
/// `providers/codex.sh` for bash, the compiled `codex` for Rust (resolved
/// first), `history_runner=codex`, and the same fake `codex` binary first
/// on bash's `PATH` and on Rust's `cli_path`. On one tree, as
/// `both_sides` (`.history/` and the fake's records put back between the
/// sides). Compared: stdout, stderr, status, `.history/`, nothing written
/// elsewhere, and every call the fake recorded (argv, `<WORKDIR>` masked,
/// and the prompt on stdin).
#[test]
fn history_vendor_codex_matches_bash() {
    bashref_test!();
    use support::fakecli::{codex_answer, vendor_calls};
    use support::history::{assert_only_history, restore_history, save_history};
    let mut hx = Hx::new(&BASE.replace("history_runner=stub", "history_runner=codex"));
    let fake = hx.vendor_codex();
    shell_tree(&hx);
    c_locale(&hx);
    let step = |what: &str| {
        eprintln!("step {what}");
        let inv = Inv::view("demo");
        let saved = save_history(&hx);
        fake.clear();
        let bash = assert_only_history(&hx, what, || bash_side(&hx, &inv));
        let bcalls = vendor_calls(&fake);
        restore_history(&hx, &saved);
        fake.clear();
        let rust = assert_only_history(&hx, what, || rust_side(&hx, &inv));
        let rcalls = vendor_calls(&fake);
        same(&rust, &bash, what, "history-diff-mismatch");
        pretty_assertions::assert_eq!(rcalls, bcalls, "{what}: calls");
        (rust, rcalls)
    };

    let first = "First paragraph. It says where demo stands.";
    fake.script(Some(&codex_answer(first)), None, 0);
    let (s, calls) = step("answer");
    assert_eq!(s.status, 0);
    assert!(s.out().contains(first), "{}", s.out());
    assert_eq!(calls.len(), 1);
    assert!(calls[0].1.ends_with('\n'));

    // A new task changes the fingerprint; the refresh hits an auth failure:
    // stale, reported, no marker.
    hx.task(
        "done/2026-10-06_11-00_2026-10-06_fifth-step.task.md",
        "demo",
        None,
    );
    fake.script(None, Some(b"Please run codex login"), 0);
    let (s, calls) = step("auth");
    assert!(s.out().contains("auth failure"), "{}", s.out());
    assert!(s.out().contains(first), "{}", s.out());
    assert_eq!(calls.len(), 1);
    assert!(!hx.t(".auth-cooldown-codex").exists());

    // A runner in cooldown is not called.
    hx.put(".auth-cooldown-codex", "");
    fake.script(Some(&codex_answer("never asked")), None, 0);
    let (s, calls) = step("marker");
    assert!(s.out().contains("auth cooldown"), "{}", s.out());
    assert!(calls.is_empty());
}
