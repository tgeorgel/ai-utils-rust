//! Inbox order and dependency location.
mod support;

use ai_core::queue::*;
use ai_core::taskfile::awaiting_eval_from_task;
use ai_core::tree::Tree;
use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, SystemTime};

fn tree() -> (tempfile::TempDir, Tree) {
    let d = tempfile::tempdir().unwrap();
    let t = Tree::new(d.path());
    for p in [t.inbox(), t.run(), t.done(), t.review(), t.backlog_review()] {
        fs::create_dir_all(p).unwrap();
    }
    (d, t)
}

fn put(dir: &Path, name: &str, body: &str) {
    fs::write(dir.join(name), body).unwrap();
}

fn child(dep: &str) -> String {
    format!("# child\n\n## Depends-on\n{dep}\n")
}

#[test]
fn task_md_parent_waiting_then_running_then_done() {
    let (_d, t) = tree();
    put(&t.inbox(), "2026-11-12_21-00_child.md", &child("parent"));
    put(&t.inbox(), "2026-11-12_21-00_parent.task.md", "# parent\n");
    let rows = blocked_inbox_tasks(&t);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].task, "2026-11-12_21-00_child");
    assert_eq!(rows[0].dep, "parent");
    assert_eq!(rows[0].loc, DepLocation::Inbox);

    fs::rename(
        t.inbox().join("2026-11-12_21-00_parent.task.md"),
        t.run().join("2026-11-12_21-00_parent.task.md"),
    )
    .unwrap();
    put(&t.done(), "2026-11-12_21-30_parent.task.md", "# result\n");
    let rows = blocked_inbox_tasks(&t);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].loc, DepLocation::Run);

    fs::remove_file(t.run().join("2026-11-12_21-00_parent.task.md")).unwrap();
    assert!(blocked_inbox_tasks(&t).is_empty());
}

#[test]
fn dep_satisfied_requires_done_task_md() {
    let (_d, t) = tree();
    let c = child("parent.md");
    put(&t.done(), "2026-11-12_21-30_parent.task.md", "r");
    put(&t.run(), "2026-11-12_parent.md", "p");
    assert!(!dep_satisfied(&t, &c));
    fs::remove_file(t.run().join("2026-11-12_parent.md")).unwrap();
    assert!(dep_satisfied(&t, &c));
    put(&t.review(), "parent.md", "p");
    assert!(!dep_satisfied(&t, &c));
    fs::remove_file(t.review().join("parent.md")).unwrap();
    fs::remove_file(t.done().join("2026-11-12_21-30_parent.task.md")).unwrap();
    assert!(!dep_satisfied(&t, &c));
    assert!(dep_satisfied(&t, "# no deps\n"));
}

#[test]
fn locate_order() {
    let (_d, t) = tree();
    put(&t.review(), "x.md", "");
    put(&t.done(), "2026-01-01_00-00_x.task.md", "");
    assert_eq!(locate_dep_slug(&t, "x"), DepLocation::Review);
    put(&t.backlog_review(), "y.md", "");
    assert_eq!(locate_dep_slug(&t, "y.md"), DepLocation::Backlog);
    assert_eq!(locate_dep_slug(&t, "nope"), DepLocation::Missing);
    assert_eq!(locate_dep_slug(&t, ""), DepLocation::None);
    assert_eq!(locate_dep_slug(&t, ".md"), DepLocation::None);
    assert_eq!(DepLocation::Backlog.as_str(), "backlog");
}

#[test]
fn equal_mtime_orders_by_path() {
    let (_d, t) = tree();
    let when = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
    for n in ["b.md", "a b.md", "-c.md", "skip.txt"] {
        put(&t.inbox(), n, "");
    }
    fs::create_dir(t.inbox().join("dir.md")).unwrap();
    for n in ["b.md", "a b.md", "-c.md"] {
        File::options()
            .write(true)
            .open(t.inbox().join(n))
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    let names: Vec<_> = inbox_by_age(&t)
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["-c.md", "a b.md", "b.md"]);
}

#[test]
fn awaiting_eval_first_token() {
    assert_eq!(
        awaiting_eval_from_task("## Awaiting-Eval\nreport.md extra\n"),
        "report.md"
    );
    assert_eq!(
        awaiting_eval_from_task("## Awaiting-Eval\n## Next\nx\n"),
        ""
    );
}

/// `basename "$f" .md` on raw bytes: the suffix stays when it is the whole name.
#[test]
fn task_stem_and_name() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let cases: [(&[u8], &[u8]); 5] = [
        (b"a.md", b"a"),
        (b"a.b.md", b"a.b"),
        (b".md", b".md"),
        (b"..md", b"."),
        (b"caf\xe9.md", b"caf\xe9"),
    ];
    for (file, stem) in cases {
        let p = Path::new("/x/inbox").join(OsStr::from_bytes(file));
        assert_eq!(task_stem(&p).as_bytes(), stem, "{p:?}");
    }
    assert_eq!(task_name(Path::new("/x/caf\u{e9}.md")), "caf\u{e9}");
    assert_eq!(task_name(Path::new("/x/.md")), ".md");
}
