//! `reference/ai-utils/tests/test_propose.sh`, ported case by case onto
//! `propose::run` with the scriptable `stub` provider: same tree, same
//! answers, same assertions. Plus the Review Focus case of a task file that
//! changed between draft and apply, and a busy inbox lock.

#[macro_use]
mod support;

use ai_core::locks::lock_exclusive;
use ai_core::propose::{INSTRUCTIONS, Mode, USAGE};
use std::collections::BTreeMap;
use std::process::Command;
use std::time::Duration;
use support::propose::{ANSWER, Px, Side, rust_side, rust_side_wait, shell_tree, tree};

const FIRST: &str = "review/2026-11-06_first.md";
const SECOND: &str = "inbox/2026-11-06_second.md";
const OTHER: &str = "inbox/2026-11-06_other.md";
const PR: &str = "review/2026-11-06_first.proposal";
const PJ: &str = "review/2026-11-06_first.proposal.json";

fn answer(px: &Px, rc: i32, text: &str) {
    px.respond(px.call_count() + 1, rc, None, text);
}

fn text(px: &Px, rel: &str) -> String {
    String::from_utf8(px.read(rel)).unwrap()
}

/// The tree and the first draft of `test_propose.sh`.
fn drafted() -> (Px, Side) {
    let px = Px::new("");
    shell_tree(&px);
    answer(&px, 0, ANSWER);
    let s = rust_side(&px, Mode::Draft, "first");
    (px, s)
}

/// The files whose bytes differ between two snapshots.
fn changed(
    a: &BTreeMap<String, (support::propose::Bytes, u32)>,
    b: &BTreeMap<String, (support::propose::Bytes, u32)>,
) -> Vec<String> {
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}

#[test]
fn draft_keeps_three_rejects_three() {
    let px = Px::new("");
    shell_tree(&px);
    answer(&px, 0, ANSWER);
    let before = tree(&px);
    let s = rust_side(&px, Mode::Draft, "first");
    assert_eq!(s.status, 0, "{s:?}");
    assert!(px.path(PR).is_file() && px.path(PJ).is_file());
    assert!(
        s.out().contains("3 edit(s) kept, 3 rejected"),
        "{}",
        s.out()
    );
    let json: serde_json::Value = serde_json::from_slice(&px.read(PJ)).unwrap();
    assert_eq!(json["edits"].as_array().unwrap().len(), 3);
    let pr = text(&px, PR);
    assert!(pr.contains("occurs 2 times"));
    assert!(pr.contains("not this task or a pending task of the same brief"));
    assert!(pr.contains("evaluator history"));
    assert!(pr.lines().any(|l| l.starts_with("category: bad-criterion")));
    assert!(pr.lines().any(|l| l.starts_with("+- sed -n '32,63p'")));
    assert!(text(&px, FIRST).contains("31,62p' cols prints"));
    // The ../../etc edit is reduced to its basename, which names this task.
    for e in json["edits"].as_array().unwrap() {
        let f = e["file"].as_str().unwrap();
        assert!(
            f == "2026-11-06_first.md" || f == "2026-11-06_second.md",
            "{f}"
        );
    }
    // Drafting writes the two proposal files and nothing else.
    assert_eq!(changed(&before, &tree(&px)), [PR, PJ]);
    // One call, in an empty directory, with the task's runner timeout.
    assert_eq!(s.calls.len(), 1);
    assert_eq!(s.calls[0].args, ["", "<WORKDIR>", "600"]);
    assert_eq!(s.calls[0].workdir, "");
    assert_eq!(
        s.notifications,
        [format!(
            "ai-propose: Fix Proposal Ready 2026-11-06_first: 3 edit(s) kept, 3 rejected. Read <TREE>/tasks/{PR}"
        )]
    );
}

#[test]
fn apply_edits_task_and_sibling_only() {
    let (px, _) = drafted();
    let other = px.read(OTHER);
    let before = tree(&px);
    let s = rust_side(&px, Mode::Apply, "first");
    assert_eq!(s.status, 0, "{s:?}");
    assert!(text(&px, FIRST).contains("32,63p' cols prints"));
    assert!(text(&px, FIRST).contains("31,62p' starts at the CREATE"));
    assert!(text(&px, SECOND).contains("32,63p' cols again"));
    assert_eq!(px.read(OTHER), other);
    assert!(!px.path(PJ).exists());
    assert!(text(&px, PR).lines().any(|l| l.starts_with("_Applied ")));
    assert!(
        text(&px, PR).ends_with("\n_Applied 2026-12-06 09:41._\n"),
        "{}",
        text(&px, PR)
    );
    assert!(
        s.out().ends_with("Next: ai-task --unblock first\n"),
        "{}",
        s.out()
    );
    // The lock file is created, as bash's `exec 8>` does.
    assert_eq!(
        changed(&before, &tree(&px)),
        [".locks/inbox.lock", SECOND, FIRST, PR, PJ]
    );
    assert!(s.calls.len() == 1, "apply makes no call");
}

#[test]
fn apply_refuses_stale_all_or_nothing() {
    let (px, _) = drafted();
    assert_eq!(rust_side(&px, Mode::Apply, "first").status, 0);
    // The old text is gone now: nothing kept.
    answer(&px, 0, ANSWER);
    rust_side(&px, Mode::Draft, "first");
    assert!(!px.path(PJ).exists(), "no edit should be kept once applied");
    answer(
        &px,
        0,
        "===CAUSE===\ncategory: bad-criterion\nx\n===EDIT 2026-11-06_first.md===\n---OLD---\n- single line A\n---NEW---\n- B\n===END EDIT===\n===END===\n",
    );
    // sed 's/^- dup line$/- single line A/; 0,/^- single line A$/! s/…/- dup line/'
    let t = text(&px, FIRST).replacen("- dup line\n", "- single line A\n", 1);
    px.put(FIRST, t);
    assert_eq!(rust_side(&px, Mode::Draft, "first").status, 0);
    assert!(px.path(PJ).exists(), "second draft kept nothing");
    let t = text(&px, FIRST).replace("- single line A\n", "- edited by hand\n");
    px.put(FIRST, &t);
    let s = rust_side(&px, Mode::Apply, "first");
    assert_ne!(s.status, 0, "stale apply should fail");
    assert_eq!(text(&px, FIRST), t, "stale apply changed the file");
}

#[test]
fn failures_write_nothing_pause_nothing() {
    let px = Px::new("");
    shell_tree(&px);
    let before = tree(&px);
    for (rc, ans, line) in [
        (
            0,
            "",
            "empty answer (exit 0), no proposal for 2026-11-06_first",
        ),
        (
            0,
            "STUB-AUTH-FAIL\n",
            "auth failure on runner 'stub', no proposal for 2026-11-06_first",
        ),
        (124, "", "no answer within 10m for 2026-11-06_first"),
        // A usage limit (the stub's `limit=` line), with and without a
        // reset: 09:41 UTC + 3 h 19 min. An auth hit beside one is auth.
        (
            1,
            "limit=1796562000\n",
            "runner 'stub' hit its usage limit (resets 13:00)",
        ),
        (
            1,
            "limit=\n",
            "runner 'stub' hit its usage limit (no reset time given)",
        ),
        (
            1,
            "limit=1796562000\nSTUB-AUTH-FAIL\n",
            "auth failure on runner 'stub', no proposal for 2026-11-06_first",
        ),
    ] {
        answer(&px, rc, ans);
        let s = rust_side(&px, Mode::Draft, "first");
        assert_eq!(s.status, 1, "{s:?}");
        assert_eq!(s.err(), format!("ai-propose: {line}\n"));
        assert_eq!(s.out(), "");
        assert!(s.notifications.is_empty());
        assert!(!px.path(PR).exists());
        assert_eq!(tree(&px), before, "a failure wrote something");
    }
    let markers = std::fs::read_dir(px.tasks())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".auth-cooldown-")
        })
        .count();
    assert_eq!(markers, 0, "a cooldown marker was touched");
}

#[test]
fn orphans_cleared_and_none_proposal() {
    let (px, _) = drafted();
    px.put("review/2026-11-06_gone.proposal", "x\n");
    px.put("review/2026-11-06_gone.proposal.json", "{}\n");
    answer(
        &px,
        0,
        "===CAUSE===\ncategory: implementation\nx\n===END===\n",
    );
    let s = rust_side(&px, Mode::Draft, "first");
    assert_eq!(s.status, 0, "{s:?}");
    assert!(!px.path("review/2026-11-06_gone.proposal").exists());
    assert!(!px.path("review/2026-11-06_gone.proposal.json").exists());
    assert!(text(&px, PR).lines().any(|l| l == "(none)"));
    assert!(!px.path(PJ).exists());
}

#[test]
fn slug_resolution_refuses() {
    let px = Px::new("");
    shell_tree(&px);
    let s = rust_side(&px, Mode::Draft, "nothing-here");
    assert_eq!(s.status, 1);
    assert_eq!(
        s.err(),
        "ai-propose: no task matching 'nothing-here' in <TREE>/tasks/review\n"
    );
    let s = rust_side(&px, Mode::Draft, "../inbox/2026-11-06_second");
    assert_eq!(s.status, 1, "a path must not reach outside review/");
    px.put("review/2026-11-07_first.md", "x\n");
    let s = rust_side(&px, Mode::Draft, "first");
    assert_eq!(
        s.err(),
        "ai-propose: ambiguous: 'first' matches 2 files in <TREE>/tasks/review, pass the full basename\n"
    );
    assert_eq!(s.status, 1);
    assert_eq!(px.call_count(), 0);
}

/// Review Focus: a task file changed between draft and apply. `--apply`
/// refuses, every file keeps its bytes, the JSON stays, no `_Applied`.
#[test]
fn apply_refuses_changed_files() {
    type Change = fn(&Px);
    let cases: [(&str, Change); 3] = [
        ("sibling claimed into run/", |px| {
            std::fs::rename(px.path(SECOND), px.path("run/2026-11-06_second.md")).unwrap();
        }),
        ("sibling deleted", |px| {
            std::fs::remove_file(px.path(SECOND)).unwrap();
        }),
        ("task edited", |px| {
            let t = text(px, FIRST).replace("cols prints 32 names", "cols prints 33 names");
            px.put(FIRST, t);
        }),
    ];
    for (name, change) in cases {
        let (px, _) = drafted();
        change(&px);
        let before = tree(&px);
        let s = rust_side(&px, Mode::Apply, "first");
        let mut after = tree(&px);
        assert!(after.remove(".locks/inbox.lock").is_some(), "{name}");
        assert_eq!(s.status, 1, "{name}: {s:?}");
        assert_eq!(s.out(), "", "{name}");
        assert!(!s.err().is_empty(), "{name}");
        assert_eq!(after, before, "{name}: a file changed");
        assert!(px.path(PJ).exists(), "{name}");
        assert!(!text(&px, PR).contains("_Applied"), "{name}");
    }
}

#[test]
fn lock_busy_refuses() {
    let (px, _) = drafted();
    let guard = lock_exclusive(&px.path(".locks/inbox.lock"), Duration::ZERO).unwrap();
    let before = tree(&px);
    let s = rust_side_wait(&px, Mode::Apply, "first", Duration::from_millis(100));
    drop(guard);
    assert_eq!(s.status, 1);
    assert_eq!(s.err(), "ai-propose: inbox lock busy, try again\n");
    assert_eq!(s.out(), "");
    assert_eq!(tree(&px), before);
}

/// `USAGE` is what bash's `usage` cuts from the script; `INSTRUCTIONS` is
/// the quoted heredoc as `read -r -d ''` leaves it.
#[test]
fn usage_and_instructions_derive_from_reference() {
    let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../reference/ai-utils/ai-propose");
    let out = Command::new("bash")
        .arg("-c")
        .arg(r#"sed -n '/^# Usage:/,/^set -euo/p' "$1" | sed '$d; s/^# \{0,1\}//'"#)
        .arg("_")
        .arg(&script)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), USAGE);
    let out = Command::new("bash")
        .arg("-c")
        .arg(
            r#"eval "$(sed -n "/^read -r -d '' INSTRUCTIONS <<'EOF'/,/^EOF\$/p" "$1")"; printf '%s' "$INSTRUCTIONS""#,
        )
        .arg("_")
        .arg(&script)
        .output()
        .unwrap();
    assert!(out.status.success());
    let want = String::from_utf8(out.stdout).unwrap();
    assert!(want.starts_with("FIX PROPOSAL MODE.") && want.ends_with("===END==="));
    assert_eq!(INSTRUCTIONS, want);
}
