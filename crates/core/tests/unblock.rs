//! `unblock` (`ai-task --unblock`): unit cases plus differential cases
//! against the bash reference.
#[macro_use]
mod support;

use ai_core::locks::lock_exclusive;
use ai_core::queue::DepLocation;
use ai_core::tree::Tree;
use ai_core::unblock::{UnblockOutcome, exit_code, unblock};
use pretty_assertions::assert_eq;
use std::fs;
use std::time::Duration;
use support::launcher::{BashRun, Fixture};

const NOTE: &str = "Note: nothing here checked the task file. If the reason it reached\n\
review/ is still in it, the next evaluation sends it straight back.\n";

fn put(fx: &Fixture, rel: &str, body: &str) {
    let p = fx.tasks().join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

fn read(fx: &Fixture, rel: &str) -> String {
    fs::read_to_string(fx.tasks().join(rel)).unwrap()
}

fn run(fx: &Fixture, slug: &str, wait: Duration) -> (UnblockOutcome, String, String) {
    let tree = Tree::new(fx.tasks());
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let o = unblock(&tree, slug, wait, &mut out, &mut err);
    (
        o,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[test]
fn moves_resets_and_lists_dependents() {
    let fx = Fixture::new();
    put(&fx, "review/2026-11-01_p.md", "# p\n\n## Retries\n3\n");
    put(&fx, "inbox/child.md", "# child\n\n## Depends-on\np\n");
    let (o, out, err) = run(&fx, "p", secs(1));
    assert_eq!(
        o,
        UnblockOutcome::Unblocked {
            file: fx.tasks().join("inbox/2026-11-01_p.md"),
            old_retries: 3,
            also: vec!["child".to_owned()],
        }
    );
    assert_eq!(exit_code(&o), 0);
    assert_eq!(err, "");
    assert_eq!(
        out,
        format!(
            "Unblocked: 2026-11-01_p.md\n  review/ → inbox/\n  ## Retries reset: 3 → 0\n  also unblocks:\n  - child\n{NOTE}"
        )
    );
    assert!(!fx.tasks().join("review/2026-11-01_p.md").exists());
    assert_eq!(read(&fx, "inbox/2026-11-01_p.md"), "# p\n\n## Retries\n0\n");
}

#[test]
fn no_dependents_no_also_line() {
    let fx = Fixture::new();
    put(&fx, "review/p.md", "# p\n");
    let (o, out, _) = run(&fx, "p", secs(1));
    assert_eq!(exit_code(&o), 0);
    assert_eq!(
        out,
        format!("Unblocked: p.md\n  review/ → inbox/\n  ## Retries reset: 0 → 0\n{NOTE}")
    );
    assert_eq!(read(&fx, "inbox/p.md"), "# p\n\n## Retries\n0\n");
}

#[test]
fn path_components_stripped() {
    let fx = Fixture::new();
    put(&fx, "review/p.md", "# p\n");
    let (o, _, _) = run(&fx, "../../etc/p.md", secs(1));
    assert!(matches!(o, UnblockOutcome::Unblocked { .. }), "{o:?}");
    assert!(fx.tasks().join("inbox/p.md").exists());
}

#[test]
fn ambiguous_refused() {
    let fx = Fixture::new();
    put(&fx, "review/2026-11-02_p.md", "# b\n");
    put(&fx, "review/2026-11-01_p.md", "# a\n");
    let (o, out, err) = run(&fx, "p", secs(1));
    let root = fx.tasks().join("review");
    assert_eq!(
        o,
        UnblockOutcome::Ambiguous(vec![
            root.join("2026-11-01_p.md"),
            root.join("2026-11-02_p.md")
        ])
    );
    assert_eq!(exit_code(&o), 1);
    assert_eq!(out, "");
    let r = root.display();
    assert_eq!(
        err,
        format!(
            "Ambiguous: 'p' matches 2 files in {r}.\n  - {r}/2026-11-01_p.md\n  - {r}/2026-11-02_p.md\nPass the full basename instead.\n"
        )
    );
    assert!(root.join("2026-11-01_p.md").exists());
    assert!(root.join("2026-11-02_p.md").exists());
}

#[test]
fn lock_busy_resets_retries_anyway() {
    let fx = Fixture::new();
    put(&fx, "review/p.md", "# p\n\n## Retries\n2\n");
    let tree = Tree::new(fx.tasks());
    let _held = lock_exclusive(&tree.inbox_lock(), secs(1)).unwrap();
    let (o, out, err) = run(&fx, "p", secs(1));
    assert_eq!(o, UnblockOutcome::LockBusy);
    assert_eq!(exit_code(&o), 1);
    assert_eq!(out, "");
    assert_eq!(
        err,
        "Could not take the inbox lock (waited 1s). Nothing moved.\n"
    );
    assert_eq!(read(&fx, "review/p.md"), "# p\n\n## Retries\n0\n");
    assert!(!fx.tasks().join("inbox/p.md").exists());
}

#[test]
fn not_in_review_says_where() {
    let fx = Fixture::new();
    put(&fx, "inbox/q.md", "# q\n");
    let (o, out, err) = run(&fx, "q", secs(1));
    assert_eq!(
        o,
        UnblockOutcome::NotInReview {
            location: DepLocation::Inbox
        }
    );
    assert_eq!(exit_code(&o), 1);
    assert_eq!(out, "");
    let r = fx.tasks().join("review");
    assert_eq!(
        err,
        format!(
            "No task matching 'q' in {}.\nIt is currently in: inbox/\n",
            r.display()
        )
    );

    let (o, _, err) = run(&fx, "zzz", secs(1));
    assert_eq!(
        o,
        UnblockOutcome::NotInReview {
            location: DepLocation::Missing
        }
    );
    assert!(
        err.ends_with("That slug is nowhere in the pipeline.\n"),
        "{err}"
    );
}

#[test]
fn empty_slug() {
    let fx = Fixture::new();
    for s in ["", ".md"] {
        let (o, out, err) = run(&fx, s, secs(1));
        assert_eq!(o, UnblockOutcome::NoSlug, "{s:?}");
        assert_eq!(exit_code(&o), 1);
        assert_eq!(out, "");
        assert_eq!(err, "--unblock requires a task slug.\n");
    }
}

// ── differential ──────────────────────────────────────────────────────────

fn compare(name: &str, args: &[&str], slug: &str, setup: impl Fn(&Fixture)) {
    let fx = Fixture::new();
    setup(&fx);
    let copy = fx.clone_tree();
    let bash = fx.mask_run(&fx.bash(args, &[]));
    let (o, out, err) = run(&copy, slug, secs(30));
    let rust = copy.mask_run(&BashRun {
        stdout: out,
        stderr: err,
        status: i32::from(exit_code(&o)),
        tmux_args: None,
        notifications: vec![],
    });
    assert_eq!(rust.stdout, bash.stdout, "{name}: stdout");
    assert_eq!(rust.stderr, bash.stderr, "{name}: stderr");
    assert_eq!(rust.status, bash.status, "{name}: status");
    assert_eq!(copy.snapshot(), fx.snapshot(), "{name}: tree");
    eprintln!("  {name}: exit {}", bash.status);
}

#[test]
fn unblock_matches_bash() {
    bashref_test!();
    let dated = |fx: &Fixture| {
        put(fx, "review/2026-11-01_p.md", "# p\n\n## Retries\n3\n");
        put(fx, "inbox/child.md", "# child\n\n## Depends-on\np\n");
        put(fx, "inbox/other.md", "# o\n\n## Depends-on\nelse\n");
        put(fx, "inbox/grand.md", "# g\n\n## Depends-on\nchild\n");
    };
    compare("dependents", &["--unblock", "p"], "p", dated);
    compare("equals_form", &["--unblock=p"], "p", dated);
    compare(
        "full_basename",
        &["--unblock", "2026-11-01_p.md"],
        "2026-11-01_p.md",
        dated,
    );
    compare("no_retries_section", &["--unblock", "p"], "p", |fx| {
        put(fx, "review/p.md", "# p\n")
    });
    compare(
        "path_components",
        &["--unblock", "../../etc/p.md"],
        "../../etc/p.md",
        |fx| put(fx, "review/p.md", "# p\n\n## Retries\n1\n"),
    );
    compare("ambiguous", &["--unblock", "p"], "p", |fx| {
        put(fx, "review/2026-11-02_p.md", "# b\n");
        put(fx, "review/2026-11-01_p.md", "# a\n");
        put(fx, "review/p.md", "# c\n");
    });
    compare("in_inbox", &["--unblock", "q"], "q", |fx| {
        put(fx, "inbox/q.md", "# q\n")
    });
    compare("in_done", &["--unblock", "q"], "q", |fx| {
        put(fx, "done/2026-11-01_q.task.md", "# q\n")
    });
    compare("nowhere", &["--unblock", "q"], "q", |_| {});
    compare("empty_equals_form", &["--unblock="], "", |_| {});
    compare("only_extension", &["--unblock=.md"], ".md", |_| {});
    compare("glob_slug", &["--unblock", "p*"], "p*", |fx| {
        put(fx, "review/pq.md", "# p\n");
    });
    compare("name_collision_in_inbox", &["--unblock", "p"], "p", |fx| {
        put(fx, "review/p.md", "# new\n");
        put(fx, "inbox/p.md", "# old\n");
    });
}
