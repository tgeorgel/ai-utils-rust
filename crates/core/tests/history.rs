//! `reference/ai-utils/tests/test_history.sh`, the facts groups (the
//! listing, one project's facts, the refusals `core` owns, the alias
//! table, read-only, the empty tree), ported onto `history::run`: same
//! tree, same assertions. The paragraph groups are Task 5's.

#[macro_use]
mod support;

use ai_core::history::Canon;
use ai_core::project::canonical_project;
use regex::Regex;
use support::history::{BASE, Hx, Inv, assert_untouched, rust_side, shell_tree};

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
