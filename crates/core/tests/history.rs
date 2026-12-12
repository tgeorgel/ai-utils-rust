//! `reference/ai-utils/tests/test_history.sh`, the facts groups (the
//! listing, one project's facts, the refusals `core` owns, the alias
//! table, read-only, the empty tree) and the WHERE THINGS STAND groups,
//! ported onto `history::run`: same tree, same assertions (the fake CLI's
//! answers come from the `stub` provider), plus the fingerprint against
//! `sha256sum` and the prompt against the reference.

#[macro_use]
mod support;

use ai_core::history::stand::{fingerprint, prompt};
use ai_core::history::{Canon, Project};
use ai_core::project::canonical_project;
use regex::Regex;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use support::history::{
    BASE, Hx, Inv, assert_only_history, assert_untouched, rust_side, shell_tree,
};

fn fixture() -> Hx {
    let hx = Hx::new(BASE);
    shell_tree(&hx);
    hx
}

fn line<'a>(out: &'a str, re: &str) -> Option<&'a str> {
    let re = Regex::new(re).unwrap();
    out.lines().find(|l| re.is_match(l))
}

#[test]
fn listing_orders_by_last_done() {
    let hx = fixture();
    let s = assert_untouched(&hx, "listing", || rust_side(&hx, &Inv::list()));
    assert_eq!(s.status, 0, "{s:?}");
    let out = s.out();
    let second = out.lines().nth(1).unwrap_or("");
    assert_eq!(
        second.split_whitespace().next(),
        Some("other"),
        "most recently active project first:\n{out}"
    );
    assert!(
        line(&out, r"^iso +10-04 10:00 +0$").is_some(),
        "iso:\n{out}"
    );
    assert!(
        line(&out, r"^demo +10-02 09:30 +2$").is_some(),
        "demo: last done 10-02 09:30, 2 open:\n{out}"
    );
    assert!(line(&out, r"^idle +never +0$").is_some(), "idle:\n{out}");
}

#[test]
fn project_view_counts_and_lists() {
    let hx = fixture();
    let s = assert_untouched(&hx, "facts", || rust_side(&hx, &Inv::facts("demo")));
    assert_eq!(s.status, 0, "{s:?}");
    let out = s.out();
    assert!(!out.contains("WHERE THINGS STAND"), "{out}");
    assert!(
        out.contains("queued 1 · in review 1 · awaiting your review 1 · suggestions 1"),
        "NOW counts:\n{out}"
    );
    assert!(out.contains("✗ broken"), "review task:\n{out}");
    assert!(out.contains("Suggested follow-up"), "suggestion:\n{out}");
    assert!(
        line(&out, r"first-step .*demo: add the first step$").is_some(),
        "commit subject:\n{out}"
    );
    assert!(
        line(&out, r"second-step .*The second step works\.$").is_some(),
        "summary's first sentence:\n{out}"
    );
    assert_eq!(out.matches("second-step").count(), 1, "{out}");
    assert!(line(&out, r"feature +2/3 done").is_some(), "brief:\n{out}");
    let briefs = out
        .lines()
        .filter(|l| Regex::new(r"[0-9]+/[0-9]+ done$").unwrap().is_match(l))
        .count();
    assert_eq!(briefs, 1, "only the stamped brief:\n{out}");
    assert!(!out.contains("elsewhere"), "{out}");

    let one = rust_side(&hx, &Inv::facts("demo").n("1"));
    assert_eq!(one.out().matches('✓').count(), 1, "{}", one.out());
}

#[test]
fn alias_and_brief_rules() {
    let hx = fixture();
    let s = rust_side(&hx, &Inv::facts("DEMO-ALIAS"));
    assert_eq!(s.status, 0, "{s:?}");
    let first = s.out().lines().next().unwrap_or("").to_owned();
    assert_eq!(first.split_whitespace().next(), Some("demo"), "{first}");
    // Same facts whichever spelling opens the project.
    assert_eq!(s, rust_side(&hx, &Inv::facts("demo")));
}

#[test]
fn worktree_brief_base_is_merge_target() {
    let hx = fixture();
    let s = rust_side(&hx, &Inv::facts("iso"));
    let out = s.out();
    assert!(
        line(&out, r"ai/iso-hotfix-brief .*ready to merge into feature/x").is_some(),
        "brief's own base:\n{out}"
    );
    assert!(
        out.lines()
            .next()
            .is_some_and(|l| l.ends_with("worktree isolation, base main")),
        "{out}"
    );
}

#[test]
fn refusals() {
    let hx = fixture();
    let s = assert_untouched(&hx, "unknown", || {
        rust_side(&hx, &Inv::facts("no-such-project"))
    });
    assert_eq!(s.status, 1, "{s:?}");
    assert_eq!(
        s.err(),
        "ai-history: no project file for 'no-such-project' in <TREE>/tasks/projects\n"
    );
    assert!(s.out().is_empty());
    for n in ["0", "", "x", "1x", "-1"] {
        let s = rust_side(&hx, &Inv::facts("demo").n(n));
        assert_eq!(s.status, 2, "-n {n:?}: {s:?}");
        assert_eq!(s.err(), "ai-history: -n needs a positive number\n");
        assert!(s.out().is_empty());
    }
    // Checked before anything else: an unknown project with a bad -n.
    let s = rust_side(&hx, &Inv::facts("no-such-project").n("0"));
    assert_eq!(s.status, 2, "{s:?}");
    // `00` passes the filter and lists nothing; `007` lists seven.
    let s = rust_side(&hx, &Inv::facts("demo").n("00"));
    assert_eq!(s.status, 0);
    assert!(
        s.out().contains("RECENT   (last 00 finished)"),
        "{}",
        s.out()
    );
    assert!(!s.out().contains('✓'), "{}", s.out());
    let s = rust_side(&hx, &Inv::facts("demo").n("007"));
    assert!(s.out().contains("(last 007 finished)"), "{}", s.out());
    assert_eq!(s.out().matches('✓').count(), 3, "{}", s.out());
}

#[test]
fn canon_agrees_with_canonical_project() {
    let hx = fixture();
    // An alias declared by two projects (the first in glob order wins),
    // and one written in uppercase.
    hx.put(
        "projects/aaa.md",
        "## Aliases\n- `shared-alias`\n- `UPPER-Alias`\n",
    );
    hx.put("projects/zzz.md", "## Aliases\n- shared-alias\n");
    let mut canon = Canon::new(&hx.ctx().tree);
    for tok in [
        "demo",
        "demo-alias",
        "DEMO-Alias",
        "other",
        "not-a-project",
        "../@@@",
        "@@@",
        "a/b/demo",
        "shared-alias",
        "SHARED-ALIAS",
        "upper-alias",
        "Upper-ALIAS",
    ] {
        let want = canonical_project(&hx.ctx().tree, tok).unwrap();
        assert_eq!(canon.canon(tok), want, "token {tok:?}");
        // Cached: asked again, the same answer.
        assert_eq!(canon.canon(tok), want, "token {tok:?} (cached)");
    }
    assert_eq!(canon.canon("shared-alias"), "aaa");
    assert_eq!(canon.canon("upper-alias"), "aaa");
}

#[test]
fn facts_write_nothing_no_call() {
    let hx = fixture();
    for inv in [
        Inv::list(),
        Inv::facts("demo"),
        Inv::facts("iso"),
        Inv::facts("DEMO-ALIAS").n("1"),
        Inv::facts("no-such-project"),
    ] {
        assert_untouched(&hx, &format!("{inv:?}"), || rust_side(&hx, &inv));
    }
    assert!(!hx.t(".history").exists());
}

#[test]
fn empty_tree_prints_nothing() {
    let hx = Hx::bare(BASE);
    let s = rust_side(&hx, &Inv::list());
    assert_eq!(s.status, 0, "{s:?}");
    assert!(s.out().is_empty() && s.err().is_empty(), "{s:?}");
    // Projects but no project file: nothing either.
    std::fs::create_dir_all(hx.t("projects")).unwrap();
    let s = rust_side(&hx, &Inv::list());
    assert!(s.out().is_empty() && s.err().is_empty(), "{s:?}");
}

// ── WHERE THINGS STAND ─────────────────────────────────────────────────────

const FIRST: &str = "First paragraph. It says where demo stands.";

/// `test_history.sh`'s tree with the first answer scripted.
fn paragraph_fixture() -> Hx {
    let hx = fixture();
    hx.answer(0, None, FIRST);
    hx
}

fn view(hx: &Hx, inv: &Inv) -> support::history::Side {
    assert_only_history(hx, &format!("{inv:?}"), || rust_side(hx, inv))
}

#[test]
fn first_view_calls_once_and_caches() {
    let hx = paragraph_fixture();
    let s = view(&hx, &Inv::view("demo"));
    assert_eq!(s.status, 0, "{s:?}");
    assert_eq!(hx.call_count(), 1);
    let out = s.out();
    assert!(out.contains(FIRST), "{out}");
    assert!(!out.contains("STALE"), "{out}");
    assert!(hx.cache("demo").is_file());
    let calls = hx.fx.calls();
    let p = String::from_utf8_lossy(&calls[0].prompt);
    assert!(p.contains("demo: add the first step"), "facts: {p}");
    assert!(p.contains("long summary. More text."), "summaries: {p}");
    assert!(!p.contains("elsewhere"), "another project: {p}");
    // Model `default` unaliased, five minutes.
    assert_eq!(calls[0].args[0], "");
    assert_eq!(calls[0].args[2], "300");
    // The section sits between the header and the facts.
    let at = |t: &str| out.find(t).unwrap_or_else(|| panic!("{t}:\n{out}"));
    assert!(at("WHERE THINGS STAND") < at(FIRST) && at(FIRST) < at("\nNOW\n"));
    let cache = std::fs::read_to_string(hx.cache("demo")).unwrap();
    let re = Regex::new(
        "^fingerprint: [0-9a-f]{64}\nwritten: 2026-12-06 09:41\ntasks: 3\nrunner: stub\nmodel: default\n\nFirst paragraph. It says where demo stands.\n$",
    )
    .unwrap();
    assert!(re.is_match(&cache), "{cache:?}");
}

#[test]
fn unchanged_project_reuses_cache() {
    let hx = paragraph_fixture();
    view(&hx, &Inv::view("demo"));
    let before = std::fs::read(hx.cache("demo")).unwrap();
    let s = view(&hx, &Inv::view("demo"));
    assert_eq!(
        hx.call_count(),
        1,
        "an unchanged project must reuse the cache"
    );
    assert!(
        s.out().contains(FIRST) && !s.out().contains("STALE"),
        "{s:?}"
    );
    assert!(
        s.out()
            .contains("(written 2026-12-06 09:41, from 3 finished tasks)"),
        "{}",
        s.out()
    );
    assert_eq!(std::fs::read(hx.cache("demo")).unwrap(), before);
    // Another spelling of the project is the same cache.
    view(&hx, &Inv::view("DEMO-ALIAS"));
    assert_eq!(hx.call_count(), 1);
}

#[test]
fn refresh_calls_again() {
    let hx = paragraph_fixture();
    view(&hx, &Inv::view("demo"));
    hx.answer(0, None, "Refreshed.");
    let s = view(&hx, &Inv::view("demo").refresh());
    assert_eq!(hx.call_count(), 2, "--refresh must call again");
    assert!(s.out().contains("Refreshed."), "{}", s.out());
    // --facts never calls, even with --refresh.
    let mut inv = Inv::facts("demo");
    inv.refresh = true;
    assert_untouched(&hx, "facts", || rust_side(&hx, &inv));
}

#[test]
fn new_task_rewrites() {
    let hx = paragraph_fixture();
    view(&hx, &Inv::view("demo"));
    hx.task(
        "done/2026-10-06_10-00_2026-10-06_fourth-step.task.md",
        "demo",
        None,
    );
    hx.answer(0, None, "Second paragraph.");
    let s = view(&hx, &Inv::view("demo"));
    assert_eq!(
        hx.call_count(),
        2,
        "a new finished task must trigger a rewrite"
    );
    assert!(s.out().contains("Second paragraph."), "{}", s.out());
    assert!(s.out().contains("from 4 finished tasks"), "{}", s.out());
}

#[test]
fn failed_refresh_keeps_cache_marked_stale() {
    let hx = paragraph_fixture();
    view(&hx, &Inv::view("demo"));
    hx.task(
        "done/2026-10-06_11-00_2026-10-06_fifth-step.task.md",
        "demo",
        None,
    );
    let before = std::fs::read(hx.cache("demo")).unwrap();
    hx.answer(1, None, "");
    let s = view(&hx, &Inv::view("demo"));
    assert_eq!(s.status, 0, "a failed call must not fail the view: {s:?}");
    let out = s.out();
    assert!(
        out.contains("(STALE, written 2026-12-06 09:41, from 3 finished tasks; could not refresh: empty answer (exit 1))"),
        "{out}"
    );
    assert!(out.contains(FIRST), "{out}");
    assert_eq!(std::fs::read(hx.cache("demo")).unwrap(), before);
    // A failed --refresh of an up-to-date cache is not stale.
    hx.answer(0, None, "Up to date.");
    view(&hx, &Inv::view("demo"));
    hx.answer(1, None, "");
    let s = view(&hx, &Inv::view("demo").refresh());
    assert!(!s.out().contains("STALE"), "{}", s.out());
    assert!(s.out().contains("Up to date."), "{}", s.out());
}

#[test]
fn auth_failure_no_cooldown_marker() {
    let hx = paragraph_fixture();
    view(&hx, &Inv::view("demo"));
    hx.task(
        "done/2026-10-06_11-00_2026-10-06_fifth-step.task.md",
        "demo",
        None,
    );
    hx.answer(1, Some("STUB-AUTH-FAIL"), "");
    let s = view(&hx, &Inv::view("demo"));
    assert!(
        s.out()
            .contains("could not refresh: auth failure on runner 'stub'"),
        "{}",
        s.out()
    );
    assert!(!hx.t(".auth-cooldown-stub").exists());
}

/// A usage limit: the reason shown, as on auth, and no marker written.
#[test]
fn usage_limit_no_cooldown_marker() {
    let hx = paragraph_fixture();
    view(&hx, &Inv::view("demo"));
    // 09:41 UTC + 3 h 19 min = 13:00.
    let reset = support::launcher::FIXED_EPOCH + 3 * 3_600 + 19 * 60;
    for (n, (body, why)) in [
        (
            format!("limit={reset}\n"),
            "runner 'stub' hit its usage limit (resets 13:00)",
        ),
        (
            "limit=\n".to_owned(),
            "runner 'stub' hit its usage limit (no reset time given)",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        hx.task(
            &format!("done/2026-10-06_11-0{n}_2026-10-06_limit-{n}.task.md"),
            "demo",
            None,
        );
        hx.answer(1, None, body);
        let s = view(&hx, &Inv::view("demo"));
        assert!(
            s.out().contains(&format!("could not refresh: {why}")),
            "{}",
            s.out()
        );
        assert!(!hx.t(".auth-cooldown-stub").exists());
    }
}

#[test]
fn cooldown_runner_not_called() {
    let hx = paragraph_fixture();
    hx.put(".auth-cooldown-stub", "");
    let marker = hx.t(".auth-cooldown-stub");
    // The window (`auth_cooldown_min=30`) is judged on the view's clock
    // (`FIXED_EPOCH`), whatever the wall clock says: the marker is moved,
    // the clock stays.
    let stamp = |min_before: u64| {
        std::fs::File::options()
            .write(true)
            .open(&marker)
            .unwrap()
            .set_modified(
                std::time::SystemTime::UNIX_EPOCH
                    + std::time::Duration::from_secs(
                        support::launcher::FIXED_EPOCH as u64 - min_before * 60,
                    ),
            )
            .unwrap();
    };
    for min_before in [0, 29] {
        stamp(min_before);
        let s = view(&hx, &Inv::view("demo"));
        assert_eq!(
            hx.call_count(),
            0,
            "a runner in cooldown must not be called ({min_before} min)"
        );
        assert!(
            s.out()
                .contains("no summary yet: runner 'stub' is in auth cooldown"),
            "{}",
            s.out()
        );
    }
    // Past the window: called.
    stamp(31);
    let s = view(&hx, &Inv::view("demo"));
    assert_eq!(hx.call_count(), 1, "{s:?}");
    assert!(s.out().contains(FIRST), "{}", s.out());
}

#[test]
fn no_cache_no_answer_says_so() {
    let hx = fixture();
    hx.answer(0, None, " \n\t\n");
    let s = view(&hx, &Inv::view("other"));
    assert_eq!(s.status, 0, "{s:?}");
    assert!(
        s.out()
            .contains("\nWHERE THINGS STAND\n  no summary yet: empty answer (exit 0)\n"),
        "{}",
        s.out()
    );
    assert!(!hx.cache("other").exists());
    assert!(!hx.t(".history").exists());
}

fn project(done: &[&str], queued: &[&str], review: &[&str], backlog: &[&str]) -> Project {
    let v = |l: &[&str]| l.iter().map(PathBuf::from).collect::<Vec<_>>();
    Project {
        name: "demo".into(),
        done: v(done),
        queued: v(queued),
        review: v(review),
        backlog: v(backlog),
        suggestions: v(&["/t/suggestions/s.md"]),
        wd: None,
        iso: "shared".into(),
        base: String::new(),
        briefs: BTreeMap::new(),
    }
}

/// Literal hex from bash's `history_fingerprint` (GNU `sort`, `grep`,
/// `sha256sum`, C locale) on the same lists and facts.
#[test]
fn fingerprint_matches_sha256sum() {
    let empty = project(&[], &[], &[], &[]);
    assert_eq!(
        fingerprint(&empty, b""),
        "01ba4719c80b6fe911b091a7c05124b64eeece964e09c058ef8f9805daca546b"
    );
    let p = project(
        &[
            "/t/done/2026-10-01_10-00_2026-10-01_a.task.md",
            "/t/done/2026-09-01_08-00_2026-09-01_c.task.md",
        ],
        &["/t/inbox/2026-10-03_b.md", "/t/run/2026-10-03_Z.md"],
        &["/t/review/2026-10-02_x.md"],
        &["/t/backlog-for-review/2026-10-03_y.md"],
    );
    let facts = "\nNOW\n  queued 2\n  branch ai/k  ⏳ tasks still to run\n  other branch\n  branch ai/j  · finished\n\nRECENT";
    assert_eq!(
        fingerprint(&p, facts.as_bytes()),
        "3087dfcd6f3afe5fb8e179499b543e3db6e9200a70568974e87a478371ea9a99"
    );
}

/// The prompt is the `prompt=` assignment of `history_generate`, rendered
/// by bash with placeholders.
#[test]
fn prompt_derives_from_reference() {
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/ai-history");
    let out = Command::new("bash")
        .arg("-c")
        .arg(
            r#"PROJECT='<PROJECT>'
history_input() { printf '<INPUT>\n\n'; }
eval "$(sed -n '/^    prompt="You are writing/,/^\$(history_input)"$/p' "$1")"
printf '%s' "$prompt""#,
        )
        .arg("_")
        .arg(&script)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let want = out.stdout;
    assert!(
        want.starts_with(b"You are writing a short status note") && want.ends_with(b"\n\n<INPUT>"),
        "{}",
        String::from_utf8_lossy(&want)
    );
    assert_eq!(
        String::from_utf8_lossy(&prompt("<PROJECT>", b"<INPUT>")),
        String::from_utf8_lossy(&want)
    );
}
