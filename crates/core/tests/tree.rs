#[macro_use]
mod support;

use ai_core::tree::Tree;
use std::path::{Path, PathBuf};

fn t() -> Tree {
    Tree::new("/t")
}

#[test]
fn paths_match_bash_names() {
    let t = t();
    let cases: [(PathBuf, &str); 16] = [
        (t.inbox(), "/t/inbox"),
        (t.run(), "/t/run"),
        (t.done(), "/t/done"),
        (t.review(), "/t/review"),
        (t.projects(), "/t/projects"),
        (t.briefs(), "/t/briefs"),
        (t.briefs_done(), "/t/briefs/done"),
        (t.backlog_review(), "/t/backlog-for-review"),
        (t.locks(), "/t/.locks"),
        (t.precondition(), "/t/.precondition"),
        (t.done_log(), "/t/DONE.md"),
        (t.scheduled(), "/t/scheduled"),
        (t.sched_state(), "/t/scheduled/.state"),
        (t.suggestions(), "/t/suggestions"),
        (t.backlog(), "/t/backlog"),
        (t.history(), "/t/.history"),
    ];
    for (got, want) in cases {
        assert_eq!(got, Path::new(want));
    }
}

#[test]
fn cooldown_path_normalises() {
    let t = t();
    assert_eq!(
        t.cooldown_path(" Claude \n"),
        Some(PathBuf::from("/t/.auth-cooldown-claude"))
    );
    // tr -d '[:space:]' also removes \r, \v and \f.
    assert_eq!(
        t.cooldown_path("a\r\x0b\x0cb"),
        Some(PathBuf::from("/t/.auth-cooldown-ab"))
    );
    assert_eq!(t.cooldown_path(""), None);
    assert_eq!(t.cooldown_path("  "), None);
}

#[test]
fn agent_memory_path_normalises() {
    let t = t();
    assert_eq!(
        t.agent_memory_path("My-Routine"),
        Some(PathBuf::from("/t/scheduled/.state/my-routine.memory.md"))
    );
    // bash concatenates strings: a leading "/" does not replace the base.
    assert_eq!(
        t.agent_memory_path("/x"),
        Some(PathBuf::from("/t/scheduled/.state//x.memory.md"))
    );
    assert!(
        t.agent_memory_path("/x")
            .unwrap()
            .starts_with("/t/scheduled/.state")
    );
    assert_eq!(t.agent_memory_path(""), None);
    assert_eq!(t.agent_memory_path(" \t"), None);
}

#[test]
fn nothing_created_for_missing_root() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("absent");
    let t = Tree::new(&root);
    let _ = (
        t.inbox(),
        t.run(),
        t.done(),
        t.review(),
        t.projects(),
        t.briefs(),
        t.briefs_done(),
        t.backlog_review(),
        t.locks(),
        t.precondition(),
        t.done_log(),
        t.scheduled(),
        t.sched_state(),
        t.suggestions(),
        t.backlog(),
        t.history(),
    );
    let _ = t.cooldown_path("claude");
    let _ = t.agent_memory_path("x");
    assert!(!root.exists());
}

fn bash_path(func: &str, arg: &str) -> Option<PathBuf> {
    let out = support::bashref::call(func, &[arg], &[("TASKS_DIR", "/t")]);
    (out.status == 0).then(|| PathBuf::from(out.stdout.trim_end_matches('\n')))
}

#[test]
fn bashref_cooldown_path() {
    bashref_test!();
    let t = t();
    for input in [
        "claude",
        " Claude ",
        "GROK",
        "a b",
        "",
        "  ",
        "a\r\x0b\x0cb",
        "/x",
    ] {
        assert_eq!(
            t.cooldown_path(input),
            bash_path("cooldown_path", input),
            "input {input:?}"
        );
    }
}

#[test]
fn bashref_agent_memory_path() {
    bashref_test!();
    let t = t();
    for input in ["My-Routine", " daily ", "", "a b", "/x"] {
        assert_eq!(
            t.agent_memory_path(input),
            bash_path("agent_memory_path", input),
            "input {input:?}"
        );
    }
}
