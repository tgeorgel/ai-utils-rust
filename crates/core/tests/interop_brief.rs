//! Brief interop: the bash `ai-brief`/`ai-task` and the Rust launcher,
//! decomposition and run share one tree. Briefs are claimed by moving them
//! into `run/`, so each launcher takes a brief at most once, and a batch
//! either side decomposed is claimed and run by the other in chain order.
//! Linux only (`AIU_BASHREF=1`).
#[macro_use]
mod support;

use ai_core::brief::decompose::DecomposeOutcome;
use ai_core::brief::launch::{
    BriefLaunch, BriefSpawner, LaunchDeps, LaunchOutcome, launch, launch_all,
};
use ai_core::picker::Sessions;
use ai_core::sweep::SweepOutcome;
use chrono::{Local, NaiveDateTime};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::SystemTime;
use support::g0::{G0, PASS, WORK, completed};
use support::launcher::{BashRun, Fixture, output_retrying};

/// `find -mmin` ignores the `date` shim: the Rust launcher reads the real
/// clock too.
fn now() -> (SystemTime, NaiveDateTime) {
    (SystemTime::now(), Local::now().naive_local())
}

struct NoSessions;
impl Sessions for NoSessions {
    fn is_live(&self, _: &str) -> bool {
        false
    }
}

#[derive(Default)]
struct Rec(RefCell<Vec<BriefLaunch>>);
impl BriefSpawner for Rec {
    fn spawn(&self, l: &BriefLaunch) -> io::Result<()> {
        self.0.borrow_mut().push(l.clone());
        Ok(())
    }
}

/// bash `app/<script> <args>` in the fixture environment.
fn bash(fx: &Fixture, script: &str, args: &[&str]) -> BashRun {
    let out = output_retrying(&mut fx.command(script, args, &[]));
    BashRun {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        status: out.status.code().unwrap_or(-1),
        tmux_args: None,
        notifications: Vec::new(),
    }
}

/// Entries of `tasks/<dir>`, sorted.
fn ls(g: &G0, dir: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(g.path(dir))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn brief_names(launches: &[BriefLaunch]) -> Vec<String> {
    launches
        .iter()
        .map(|l| {
            l.brief_file
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

/// Three briefs, oldest first: `a`, `b`, `c`.
fn three_briefs() -> G0 {
    let g = G0::new("", &[]);
    for (name, mtime) in [("a", 100), ("b", 200), ("c", 300)] {
        g.brief(name, "## Project\ndemo\n", mtime);
    }
    g
}

/// The Rust launcher with no brief named.
fn rust_launch(g: &G0, sessions: &dyn Sessions, rec: &Rec) -> (LaunchOutcome, String) {
    let deps = LaunchDeps {
        sessions,
        spawner: rec,
        now,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let o = launch(&g.ctx, None, None, &deps, &mut out, &mut err);
    (o, String::from_utf8_lossy(&err).into_owned())
}

/// Calls bash `ai-brief` (no brief named) from inside the Rust launcher,
/// between its listing and its move into `run/`: `launch` asks for the
/// session right after picking the brief and before the claim.
struct BashClaimsFirst<'a> {
    fx: &'a Fixture,
    ran: Cell<bool>,
}
impl Sessions for BashClaimsFirst<'_> {
    fn is_live(&self, _: &str) -> bool {
        if !self.ran.replace(true) {
            let b = bash(self.fx, "ai-brief", &[]);
            assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
        }
        false
    }
}

/// Bash's `ai-brief` and Rust's launchers on one `briefs/`: each brief is
/// claimed once, whoever lists it.
#[test]
fn interop_launchers_share_briefs() {
    bashref_test!();

    // bash claims the oldest of three; Rust's fan-out launches the other two.
    let g = three_briefs();
    let b = bash(&g.fx, "ai-brief", &[]);
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    assert!(b.stdout.starts_with("Decomposing 'a' "), "{}", b.stdout);
    assert_eq!(ls(&g, "run"), ["a.md"]);
    let rec = Rec::default();
    let deps = LaunchDeps {
        sessions: &NoSessions,
        spawner: &rec,
        now,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(launch_all(&g.ctx, None, &deps, &mut out, &mut err), 0);
    assert_eq!(brief_names(&rec.0.borrow()), ["b.md", "c.md"]);
    let out = String::from_utf8_lossy(&out);
    assert!(
        out.contains("\n2 brief(s) launched in parallel.\n"),
        "{out}"
    );
    assert_eq!(String::from_utf8_lossy(&err), "");
    assert!(ls(&g, "briefs").iter().all(|f| f == "done"));
    assert_eq!(ls(&g, "run"), ["a.md", "b.md", "c.md"]);

    // Sequential launches with no brief named, alternating: each takes the
    // next-oldest; once briefs/ is empty both say so.
    let g = three_briefs();
    let rec = Rec::default();
    let (o, _) = rust_launch(&g, &NoSessions, &rec);
    assert!(matches!(o, LaunchOutcome::Started(_)), "{o:?}");
    assert_eq!(brief_names(&rec.0.borrow()), ["a.md"]);
    let b = bash(&g.fx, "ai-brief", &[]);
    assert_eq!(b.status, 0, "{}", b.stderr);
    assert!(b.stdout.starts_with("Decomposing 'b' "), "{}", b.stdout);
    let (o, _) = rust_launch(&g, &NoSessions, &rec);
    assert!(matches!(o, LaunchOutcome::Started(_)), "{o:?}");
    assert_eq!(brief_names(&rec.0.borrow()), ["a.md", "c.md"]);
    let b = bash(&g.fx, "ai-brief", &[]);
    assert_eq!(b.status, 1);
    assert!(
        b.stdout.contains("\nNo .md brief file found in "),
        "{}",
        b.stdout
    );
    assert_eq!(rust_launch(&g, &NoSessions, &rec).0, LaunchOutcome::NoBrief);
    assert_eq!(ls(&g, "run"), ["a.md", "b.md", "c.md"]);

    // A lost race: bash claims the brief Rust has just listed. Rust's move
    // fails (`set -e` stop, status 1) and nothing is spawned.
    let g = three_briefs();
    let rec = Rec::default();
    let race = BashClaimsFirst {
        fx: &g.fx,
        ran: Cell::new(false),
    };
    let (o, err) = rust_launch(&g, &race, &rec);
    assert!(race.ran.get());
    assert!(
        matches!(&o, LaunchOutcome::Aborted { status: 1, message } if message.contains("a.md")),
        "{o:?}"
    );
    assert!(err.starts_with("ai-brief: "), "{err}");
    assert!(rec.0.borrow().is_empty());
    assert_eq!(ls(&g, "run"), ["a.md"]);
    assert_eq!(
        ls(&g, "briefs")
            .into_iter()
            .filter(|f| f != "done")
            .collect::<Vec<_>>(),
        ["b.md", "c.md"]
    );
}

/// A three-task chain: `a-ui` → `b-api` → `c-schema` (the root), written
/// in that order, so only `## Depends-on` makes it run c, b, a.
fn draft(archive: &str) -> String {
    [
        ("2026-12-07_a-ui", Some("b-api")),
        ("2026-12-07_b-api", Some("c-schema")),
        ("2026-12-07_c-schema", None),
    ]
    .iter()
    .map(|(name, dep)| {
        let dep = dep
            .map(|d| format!("\n## Depends-on\n{d}\n"))
            .unwrap_or_default();
        format!(
            "===TASK_FILE_BEGIN: {name}.md===\n## Project\ndemo\n\n## Brief\n{archive}\n{dep}\n## Tasks\n1. Do {name}.\n\n## Acceptance Criteria\n- it works\n===TASK_FILE_END===\n"
        )
    })
    .collect()
}

const RUN_ORDER: [&str; 3] = ["2026-12-07_c-schema", "2026-12-07_b-api", "2026-12-07_a-ui"];

/// A tree whose call 1 returns the chain draft and calls 2–7 work and pass
/// its three tasks; the brief `feature` queued.
fn batch_tree() -> G0 {
    let g = G0::new("", &[]);
    let archive = g.ctx.tree.briefs_done().join("feature.md");
    g.fx.respond(1, 0, None, &draft(&archive.display().to_string()));
    for i in 0..3 {
        g.fx.respond(2 + 2 * i, WORK.0, None, WORK.2);
        g.fx.respond(3 + 2 * i, PASS.0, None, PASS.2);
    }
    g.brief("feature", "## Project\ndemo\n\n## Goal\nShip it.\n", 1_000);
    g
}

/// `backlog-for-review/`, masked against the fixture root.
fn backlog(g: &G0) -> BTreeMap<String, String> {
    ls(g, "backlog-for-review")
        .into_iter()
        .map(|f| {
            let text = g.read(&format!("backlog-for-review/{f}"));
            (f, support::mask(&text, g.fx.root()))
        })
        .collect()
}

fn promote_all(g: &G0) {
    for f in ls(g, "backlog-for-review") {
        g.promote(&f);
    }
}

/// bash sweeps until one claims nothing; each claim is run by bash
/// `ai-task --run`, as its tmux line would. Returns the tasks in run order.
fn bash_drive(g: &G0) -> Vec<String> {
    let mut order = Vec::new();
    for _ in 0..6 {
        // An empty inbox exits 1 with the usage; a claim exits 0.
        let s = bash(&g.fx, "ai-task", &[]);
        let claimed: Vec<String> = ls(g, "run")
            .into_iter()
            .filter(|f| f.ends_with(".md"))
            .collect();
        let [task] = claimed.as_slice() else {
            assert!(claimed.is_empty(), "{claimed:?}");
            assert_eq!(s.status, 1, "{}\n{}", s.stdout, s.stderr);
            return order;
        };
        assert_eq!(s.status, 0, "{}\n{}", s.stdout, s.stderr);
        let path = g.path(&format!("run/{task}"));
        let r = bash(
            &g.fx,
            "ai-task",
            &["--run", &path.to_string_lossy(), "--runner", "alpha"],
        );
        assert_eq!(r.status, 0, "{task}: {}\n{}", r.stdout, r.stderr);
        order.push(task.trim_end_matches(".md").to_owned());
    }
    panic!("bash never went idle: {order:?}");
}

/// A batch Rust decomposed is claimed and run by bash's `ai-task` in chain
/// order; a batch bash decomposed, by the Rust sweeps. Both batches are the
/// same files.
#[test]
fn interop_bash_runs_rust_batch() {
    bashref_test!();

    // Rust decomposes, bash runs.
    let g = batch_tree();
    assert!(matches!(g.decompose_once(), LaunchOutcome::Started(_)));
    assert_eq!(
        g.decompositions(),
        [DecomposeOutcome::Published {
            tasks: 3,
            warned: 0,
            stripped: false
        }]
    );
    let rust_batch = backlog(&g);
    assert_eq!(rust_batch.len(), 3);
    // Nothing for bash to run before the human promotes.
    assert!(bash_drive(&g).is_empty());
    promote_all(&g);
    assert_eq!(bash_drive(&g), RUN_ORDER);
    let mut archived: Vec<String> = g.archived().into_iter().map(|(_, t)| t).collect();
    archived.sort();
    let mut want = RUN_ORDER.map(String::from).to_vec();
    want.sort();
    assert_eq!(archived, want);
    assert_eq!(g.fx.calls().len(), 7);

    // bash decomposes (its launcher claims, then its `--run`), Rust runs.
    let g = batch_tree();
    let b = bash(&g.fx, "ai-brief", &[]);
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    let claimed: PathBuf = g.path("run/feature.md");
    assert!(claimed.is_file());
    let b = bash(
        &g.fx,
        "ai-brief",
        &["--run", &claimed.to_string_lossy(), "--runner", "alpha"],
    );
    assert_eq!(b.status, 0, "{}\n{}", b.stdout, b.stderr);
    assert!(g.path("briefs/done/feature.md").is_file());
    assert_eq!(backlog(&g), rust_batch);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert!(g.events().is_empty());
    promote_all(&g);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(
        g.events(),
        RUN_ORDER
            .iter()
            .map(|t| (t.to_string(), completed()))
            .collect::<Vec<_>>()
    );
    assert_eq!(g.fx.calls().len(), 7);
}
