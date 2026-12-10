//! Preconditions: section parsing, command running, status markers.
mod support;

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::notify::Notifier;
use ai_core::precondition::*;
use ai_core::tree::Tree;
use chrono::NaiveDate;
use pretty_assertions::assert_eq;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn at(h: u32, m: u32) -> chrono::NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 3, 4)
        .unwrap()
        .and_hms_opt(h, m, 0)
        .unwrap()
}

fn task(tree: &Tree, name: &str, body: &str) -> std::path::PathBuf {
    fs::create_dir_all(tree.inbox()).unwrap();
    let p = tree.inbox().join(name);
    fs::write(&p, body).unwrap();
    p
}

fn fail_of(r: Result<(), Failure>) -> Failure {
    r.expect_err("precondition should fail")
}

#[test]
fn lines_skip_blank_and_comments() {
    let c = "# t\n## Precondition\n\n  # note\nssh host true\n\ntest -f x\n## Next\nignored\n";
    assert_eq!(precondition_lines(c), ["ssh host true", "test -f x"]);
    assert!(has_section("## Precondition  \nx\n"));
    assert!(!has_section("## Preconditions\nx\n"));
}

#[test]
fn report_format() {
    let d = tempfile::tempdir().unwrap();
    let t = Tree::new(d.path());
    let p = task(
        &t,
        "a.md",
        "## Precondition\necho out; echo err >&2; exit 3\n",
    );
    let f = fail_of(precondition_check(&t, &p, 5, d.path()));
    assert_eq!(f.exit, 3);
    assert_eq!(f.tail, ["out", "err"]);
    assert_eq!(
        f.to_string(),
        "command: echo out; echo err >&2; exit 3\nexit: 3\nout\nerr"
    );
}

#[test]
fn timeout_reports_124() {
    let d = tempfile::tempdir().unwrap();
    let t = Tree::new(d.path());
    let p = task(&t, "a.md", "## Precondition\nsleep 5\n");
    let f = fail_of(precondition_check(&t, &p, 1, d.path()));
    assert_eq!(f.exit, 124);
    assert_eq!(f.timed_out_after, Some(1));
    assert!(f.to_string().contains("exit: 124 (timed out after 1s)"));
}

#[test]
fn quirk_exit_124_reads_as_timeout() {
    let d = tempfile::tempdir().unwrap();
    let t = Tree::new(d.path());
    let p = task(&t, "a.md", "## Precondition\nexit 124\n");
    let f = fail_of(precondition_check(&t, &p, 5, d.path()));
    assert!(f.to_string().contains("exit: 124 (timed out after 5s)"));
}

/// A zero timeout means the default 30s, never no limit.
#[test]
fn zero_timeout_is_not_unbounded() {
    let d = tempfile::tempdir().unwrap();
    let t = Tree::new(d.path());
    let p = task(&t, "a.md", "## Precondition\nexit 124\n");
    let f = fail_of(precondition_check(&t, &p, 0, d.path()));
    assert_eq!(f.timed_out_after, Some(30));
    assert!(f.to_string().contains("exit: 124 (timed out after 30s)"));
}

#[test]
fn background_child_does_not_hang() {
    let d = tempfile::tempdir().unwrap();
    let t = Tree::new(d.path());
    // Exits at once while a background child holds the output: its own
    // status at the deadline (bash's `$(...)` would wait for the child).
    let p = task(&t, "a.md", "## Precondition\nsleep 100 & echo started\n");
    let start = Instant::now();
    assert_eq!(precondition_check(&t, &p, 1, d.path()), Ok(()));
    assert!(start.elapsed() < Duration::from_secs(3));

    // Never exits: timed out.
    let p = task(&t, "a.md", "## Precondition\nsleep 100\n");
    let start = Instant::now();
    let f = fail_of(precondition_check(&t, &p, 1, d.path()));
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(f.exit, 124);
    assert_eq!(f.timed_out_after, Some(1));
}

#[test]
fn runs_in_project_dir_else_home() {
    let d = tempfile::tempdir().unwrap();
    let t = Tree::new(d.path());
    let home = d.path().join("home");
    let work = d.path().join("work");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(t.projects()).unwrap();
    fs::write(
        t.projects().join("proj.md"),
        format!("## Working Directory\n{}\n", work.display()),
    )
    .unwrap();
    fs::write(
        t.projects().join("gone.md"),
        format!("## Working Directory\n{}/nope\n", d.path().display()),
    )
    .unwrap();
    let body = |p: &str| format!("## Project\n{p}\n\n## Precondition\npwd; false\n");
    let p = task(&t, "a.md", &body("proj"));
    let f = fail_of(precondition_check(&t, &p, 5, &home));
    assert_eq!(f.tail, [work.display().to_string()]);
    let p = task(&t, "b.md", &body("gone"));
    let f = fail_of(precondition_check(&t, &p, 5, &home));
    assert_eq!(f.tail, [home.display().to_string()]);
}

#[derive(Default)]
struct Rec(Mutex<Vec<(String, String)>>);
impl Notifier for Rec {
    fn critical(&self, title: &str, body: &str) {
        self.0.lock().unwrap().push((title.into(), body.into()));
    }
    fn normal(&self, title: &str, body: &str) {
        self.0.lock().unwrap().push((title.into(), body.into()));
    }
}

fn ctx(root: &Path) -> Ctx {
    Ctx {
        tree: Tree::new(root),
        cfg: Config::parse("", root),
        providers_dir: None,
        cli_path: None,
        home: root.to_path_buf(),
    }
}

fn run(c: &Ctx, rec: &Rec, now: chrono::NaiveDateTime) -> String {
    let mut out = Vec::new();
    refresh_preconditions(
        c,
        &c.tree.precondition(),
        Some(rec),
        now,
        &|_, _| true,
        &mut out,
    )
    .unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn refresh_carries_since_and_notifies_once() {
    let d = tempfile::tempdir().unwrap();
    let c = ctx(d.path());
    let flag = d.path().join("flag");
    let body = format!("# t\n\n## Precondition\ntest -f {}\n", flag.display());
    let p = task(&c.tree, "first.md", &body);
    let marker = c.tree.precondition().join("first");
    let stray = c.tree.precondition().join("gone");
    fs::create_dir_all(c.tree.precondition()).unwrap();
    fs::write(&stray, "since: x\n").unwrap();
    let rec = Rec::default();

    let out = run(&c, &rec, at(9, 0));
    assert_eq!(out, "Waiting on precondition: first (1)\n");
    let want = format!(
        "since: 2026-03-04 09:00\nchecked: 2026-03-04 09:00\ncommand: test -f {}\nexit: 1\n",
        flag.display()
    );
    assert_eq!(fs::read_to_string(&marker).unwrap(), want);
    assert!(!stray.exists());
    assert_eq!(
        rec.0.lock().unwrap().as_slice(),
        [(
            "ai-task: Waiting on Precondition".to_string(),
            format!(
                "first will not be claimed until its ## Precondition passes. Failed: test -f {}",
                flag.display()
            )
        )]
    );

    let out = run(&c, &rec, at(9, 15));
    assert_eq!(out, "Waiting on precondition: first (1)\n");
    let got = fs::read_to_string(&marker).unwrap();
    assert!(got.starts_with("since: 2026-03-04 09:00\nchecked: 2026-03-04 09:15\n"));
    assert_eq!(rec.0.lock().unwrap().len(), 1);

    fs::write(&flag, "").unwrap();
    let out = run(&c, &rec, at(9, 30));
    assert_eq!(out, "Precondition met, task claimable again: first\n");
    assert!(!marker.exists());
    assert_eq!(fs::read_to_string(&p).unwrap(), body);

    fs::write(&marker, "since: x\n").unwrap();
    fs::remove_file(&p).unwrap();
    assert_eq!(run(&c, &rec, at(10, 0)), "");
    assert!(!marker.exists());
}

#[test]
fn filter_skips_tasks() {
    let d = tempfile::tempdir().unwrap();
    let c = ctx(d.path());
    task(&c.tree, "blocked.md", "## Precondition\nfalse\n");
    let mut out = Vec::new();
    refresh_preconditions(
        &c,
        &c.tree.precondition(),
        None,
        at(9, 0),
        &|_, _| false,
        &mut out,
    )
    .unwrap();
    assert!(out.is_empty());
    assert!(!c.tree.precondition().join("blocked").exists());
}

#[test]
fn symlinked_working_dir_shows_logical_path() {
    let d = tempfile::tempdir().unwrap();
    let t = Tree::new(d.path());
    let real = d.path().join("real");
    let link = d.path().join("link");
    fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    fs::create_dir_all(t.projects()).unwrap();
    fs::write(
        t.projects().join("p.md"),
        format!("## Working Directory\n{}\n", link.display()),
    )
    .unwrap();
    let p = task(&t, "a.md", "## Project\np\n\n## Precondition\npwd; false\n");
    let f = fail_of(precondition_check(&t, &p, 5, d.path()));
    assert_eq!(f.tail, [link.display().to_string()]);
}

#[test]
fn dangling_marker_does_not_abort_sweep() {
    let d = tempfile::tempdir().unwrap();
    let c = ctx(d.path());
    fs::create_dir_all(c.tree.precondition()).unwrap();
    std::os::unix::fs::symlink(
        d.path().join("nowhere"),
        c.tree.precondition().join("dangling"),
    )
    .unwrap();
    task(&c.tree, "t.md", "## Precondition\nfalse\n");
    let out = run(&c, &Rec::default(), at(9, 0));
    assert_eq!(out, "Waiting on precondition: t (1)\n");
}
