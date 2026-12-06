//! Rust queue helpers == bash `lib.sh` over a tree with tasks everywhere.
#[macro_use]
mod support;

use ai_core::queue::*;
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, SystemTime};
use support::bashref::call;

fn put(dir: &Path, name: &str, body: &str, secs: u64, nanos: u32) {
    fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    fs::write(&p, body).unwrap();
    File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000 + secs, nanos))
        .unwrap();
}

fn dep(d: &str) -> String {
    format!("# t\n\n## Depends-on\n{d}\n")
}

fn fixture() -> (tempfile::TempDir, Tree) {
    let d = tempfile::tempdir().unwrap();
    let t = Tree::new(d.path());
    put(&t.review(), "2026-01-01_rev.md", "r", 0, 0);
    put(&t.run(), "2026-01-01_running.task.md", "r", 0, 0);
    put(&t.inbox(), "2026-01-01_waiting.md", "r", 0, 0);
    put(&t.backlog_review(), "bl.md", "r", 0, 0);
    put(&t.done(), "2026-01-01_00-00_fin.task.md", "r", 0, 0);
    put(&t.done(), "2026-01-01_00-00_rev.task.md", "r", 0, 0);
    // Blocked and unblocked inbox tasks, with ties and sub-second spacing.
    put(&t.inbox(), "a-on-review.md", &dep("rev.md"), 5, 100);
    put(&t.inbox(), "b-on-run.md", &dep("`running`"), 5, 100);
    put(
        &t.inbox(),
        "c-on-inbox.md",
        &dep("2026-01-01_waiting"),
        4,
        999_999_999,
    );
    put(&t.inbox(), "d-on-backlog.md", &dep("bl"), 6, 0);
    put(&t.inbox(), "e-on-done.md", &dep("fin"), 1, 0);
    put(&t.inbox(), "f-on-missing.md", &dep("ghost.md"), 5, 101);
    put(&t.inbox(), "g-no-dep.md", "# t\n", 0, 5);
    put(&t.inbox(), "h-weird.md", &dep("..."), 7, 0);
    put(&t.inbox(), "not-md.txt", &dep("ghost"), 0, 0);
    (d, t)
}

#[test]
fn blocked_inbox_tasks_match_bash() {
    bashref_test!();
    let (d, t) = fixture();
    let want = call(
        "blocked_inbox_tasks",
        &[],
        &[("TASKS_DIR", d.path().to_str().unwrap())],
    );
    let got: String = blocked_inbox_tasks(&t)
        .iter()
        .map(|b| format!("{}\t{}\t{}\n", b.task, b.dep, b.loc.as_str()))
        .collect();
    assert_eq!(got, want.stdout);
    assert!(!got.is_empty());
}

#[test]
fn locate_dep_slug_matches_bash() {
    bashref_test!();
    let (d, t) = fixture();
    for slug in [
        "rev",
        "running",
        "waiting",
        "bl.md",
        "fin",
        "ghost",
        "",
        "2026-01-01_rev",
    ] {
        let want = call(
            "locate_dep_slug",
            &[slug],
            &[("TASKS_DIR", d.path().to_str().unwrap())],
        );
        assert_eq!(
            format!("{}\n", locate_dep_slug(&t, slug).as_str()),
            want.stdout,
            "slug {slug:?}"
        );
    }
}
