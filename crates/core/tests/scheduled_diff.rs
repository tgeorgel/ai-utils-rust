//! `scheduled::jobs_run` == bash `ai-scheduled` (the sweep and the template
//! kind).
//!
//! Each case builds twin fixtures from one setup. Bash runs its invocations
//! in order on one, `jobs_run` on the other at the instant of the bash
//! `date` shim. After each invocation stdout, stderr, the exit status, the
//! notifications, the stub's calls, the mails, every file and directory
//! under `tasks/` and the journal directory must be equal.
//!
//! No case uses a monitor or planner job: those kinds arrive in Tasks 4
//! and 5.
#[macro_use]
mod support;

use ai_core::scheduled::JobsOutcome;
use pretty_assertions::assert_eq;
use std::path::PathBuf;
use support::launcher::Fixture;
use support::sched::{
    Inv, Side, assert_inbox_absent, bash_side, fixture, job, rust_side, template,
};

const DAY: &str = "2026-12-06";
const RUNNER: &str = "default_runner=fake\n";

/// Builds twin fixtures (config `BASE` + `extra`, then `prepare`), runs
/// `invs` in order on both, asserts every pair equal, and returns the Rust
/// sides and outcomes.
fn compare(
    name: &str,
    extra: &str,
    prepare: &dyn Fn(&Fixture),
    invs: &[Inv],
) -> Vec<(Side, JobsOutcome)> {
    let (bx, _) = fixture(extra);
    let (rx, cfg) = fixture(extra);
    prepare(&bx);
    prepare(&rx);
    invs.iter()
        .enumerate()
        .map(|(i, inv)| {
            let bash = bash_side(&bx, inv);
            let (rust, outcome) = rust_side(&rx, &cfg, inv);
            assert_eq!(rust, bash, "{name} #{i} {inv:?}");
            assert!(rust.calls.is_empty(), "{name}");
            assert!(rust.mails.is_empty(), "{name}");
            assert!(rust.journal.is_empty(), "{name}");
            // `## Automation: auto` is the one route into the queue.
            if name != "automation" {
                assert_inbox_absent(&rust);
            }
            (rust, outcome)
        })
        .collect()
}

fn one(name: &str, extra: &str, prepare: &dyn Fn(&Fixture), inv: Inv) -> (Side, JobsOutcome) {
    compare(name, extra, prepare, &[inv]).pop().unwrap()
}

fn rendered(slug: &str, file: &str) -> String {
    format!(
        "ai-scheduled: job '{slug}': rendered → backlog-for-review (human review gate): <TREE>/tasks/backlog-for-review/{file}\n"
    )
}

#[test]
fn sweep_matches_bash() {
    bashref_test!();
    let daily = |fx: &Fixture| {
        job(fx, "rep.md", &template("daily", "", "Report.\n"));
    };

    // Absent and empty scheduled/: silent, exit 0.
    let (s, o) = one("absent", RUNNER, &|_| {}, Inv::default());
    assert_eq!(
        (s.stdout.as_str(), s.status, o),
        ("", 0, JobsOutcome::Swept)
    );
    let (s, _) = one(
        "empty",
        RUNNER,
        &|fx| std::fs::create_dir_all(fx.tasks().join("scheduled")).unwrap(),
        Inv::default(),
    );
    assert_eq!(s.stdout, "");

    // The master switch: off only for exactly 0.
    let (s, o) = one(
        "disabled",
        "default_runner=fake\nscheduled_enabled=0\n",
        &daily,
        Inv::force(),
    );
    assert_eq!((s.stdout.as_str(), o), ("", JobsOutcome::Disabled));
    let (s, _) = one(
        "enabled_false",
        "default_runner=fake\nscheduled_enabled=false\n",
        &daily,
        Inv::default(),
    );
    assert_eq!(s.stdout, rendered("rep", &format!("{DAY}_rep.md")));

    // Due, then not due at the same instant (silent), then forced: the
    // minute name. A dry run after that names the next free name, writes
    // nothing and stamps nothing.
    let v = compare(
        "daily",
        RUNNER,
        &daily,
        &[
            Inv::default(),
            Inv::default(),
            Inv::force(),
            Inv {
                force: true,
                dry_run: true,
                ..Inv::default()
            },
        ],
    );
    assert_eq!(v[0].0.stdout, rendered("rep", &format!("{DAY}_rep.md")));
    assert_eq!((v[1].0.stdout.as_str(), v[1].0.stderr.as_str()), ("", ""));
    assert_eq!(
        v[2].0.stdout,
        rendered("rep", &format!("{DAY}_rep-09-41.md"))
    );
    assert!(
        v[3].0.stdout.contains("WOULD render"),
        "{:?}",
        v[3].0.stdout
    );
    assert_eq!(v[3].0.tree, v[2].0.tree);
    assert_inbox_absent(&v[3].0);

    // A dry run on a fresh tree: nothing written, not even the directory.
    let (s, _) = one("dry_run", RUNNER, &daily, Inv::dry_run());
    assert_eq!(
        s.stdout,
        format!(
            "ai-scheduled: job 'rep': WOULD render → backlog-for-review (human review gate): <TREE>/tasks/backlog-for-review/{DAY}_rep.md\n"
        )
    );
    assert!(
        !s.dirs
            .iter()
            .any(|d| d.starts_with("backlog") || d.contains(".state")),
        "{:?}",
        s.dirs
    );

    // --job: matching (case-sensitive) and not matching.
    let two = |fx: &Fixture| {
        job(fx, "a.md", &template("daily", "", "A.\n"));
        job(fx, "b.md", &template("daily", "", "B.\n"));
    };
    let v = compare(
        "job_filter",
        RUNNER,
        &two,
        &[
            Inv {
                job: Some("A"),
                ..Inv::default()
            },
            Inv {
                job: Some("c"),
                ..Inv::default()
            },
            Inv {
                job: Some("a"),
                ..Inv::default()
            },
        ],
    );
    assert_eq!(v[0].0.stdout, "");
    assert_eq!(v[2].0.stdout, rendered("a", &format!("{DAY}_a.md")));

    // --runner: whitespace removed and lowercased, and it wins over the
    // job's ## Runner; one that normalises to nothing gives the no-runner
    // skip for every job.
    let ghost = |fx: &Fixture| {
        job(fx, "g.md", &template("daily", "## Runner: ghost\n", "G.\n"));
    };
    let v = compare(
        "runner_flag",
        "",
        &ghost,
        &[
            Inv {
                runner: Some(" "),
                ..Inv::default()
            },
            Inv {
                runner: Some(" Fake "),
                ..Inv::default()
            },
        ],
    );
    assert!(
        v[0].0.stdout.contains("no ## Runner and no default_runner"),
        "{}",
        v[0].0.stdout
    );
    assert_eq!(
        v[1].0.tree[&format!("backlog-for-review/{DAY}_g.md")],
        "## Runner\nfake\n\nG.\n"
    );

    // A runner with no provider (the job's own ## Runner, and `any`).
    let (s, _) = one("runner_no_provider", RUNNER, &ghost, Inv::default());
    assert!(
        s.stdout
            .contains("unknown runner 'ghost' (no providers/ghost.sh)"),
        "{}",
        s.stdout
    );
    let (s, _) = one(
        "runner_any",
        RUNNER,
        &|fx| {
            job(
                fx,
                "y.md",
                &template("daily", "## Runner: ANY other\n", "Y.\n"),
            );
        },
        Inv::default(),
    );
    assert_eq!(s.stdout, rendered("y", &format!("{DAY}_y.md")));

    // No ## Runner and no default_runner.
    let (s, _) = one("no_runner", "", &daily, Inv::default());
    assert_eq!(
        s.stdout,
        "ai-scheduled: job 'rep': no ## Runner and no default_runner in config — skipping (config error, not a job error)\n"
    );

    // The agent layer: the log line names the agent; an unrecognised
    // ## Permission is a hard skip (before the runner); on a plain job it is
    // ignored.
    let (s, _) = one(
        "agent",
        RUNNER,
        &|fx| {
            job(
                fx,
                "ag.md",
                &template(
                    "daily",
                    "## Agent: Ops Team\n## Permission: act\n## Routes: message\n",
                    "Agent body.\n",
                ),
            );
            job(
                fx,
                "bad.md",
                &template(
                    "daily",
                    "## Agent: ops\n## Permission: maybe\n## Runner: ghost\n",
                    "x\n",
                ),
            );
            job(
                fx,
                "plain.md",
                &template("daily", "## Permission: maybe\n## Agent: !!!\n", "Plain.\n"),
            );
        },
        Inv::default(),
    );
    assert_eq!(
        s.stdout,
        format!(
            "ai-scheduled: job 'ag' (agent 'ops'): rendered → backlog-for-review (human review gate): <TREE>/tasks/backlog-for-review/{DAY}_ag.md\n\
ai-scheduled: job 'bad': unrecognised ## Permission — skipping (fix the routine file)\n{}",
            rendered("plain", &format!("{DAY}_plain.md"))
        )
    );
    assert_eq!(
        s.tree[&format!("backlog-for-review/{DAY}_ag.md")],
        "## Runner\nfake\n\nAgent body.\n"
    );

    // ## Kind: missing, unknown, upper case; ## Schedule: every:0h, absent,
    // and both under --force (due-ness, and so the schedule, not checked).
    let kinds = |fx: &Fixture| {
        job(fx, "k1.md", "## Schedule: daily\n\nNo kind.\n");
        job(
            fx,
            "k2.md",
            &template("daily", "", "").replace("template", "bogus"),
        );
        job(
            fx,
            "k3.md",
            &template("daily", "", "Upper.\n").replace("template", "TEMPLATE"),
        );
        job(fx, "s1.md", &template("every:0h", "", "Zero.\n"));
        job(fx, "s2.md", "## Kind: template\n\nNo schedule.\n");
        job(fx, "s3.md", &template("every:2h", "", "Two.\n"));
        job(fx, "s4.md", &template("weekly-sun", "", "Sunday.\n"));
    };
    let v = compare(
        "kinds_schedules",
        RUNNER,
        &kinds,
        &[Inv::default(), Inv::force()],
    );
    assert_eq!(
        v[0].0.stdout,
        format!(
            "ai-scheduled: job 'k1': missing ## Kind — skipping\n\
ai-scheduled: job 'k2': unknown ## Kind 'bogus' — skipping\n{}\
ai-scheduled: job 's1': invalid or missing ## Schedule ('every:0h') — skipping\n\
ai-scheduled: job 's2': invalid or missing ## Schedule ('') — skipping\n{}{}",
            rendered("k3", &format!("{DAY}_k3.md")),
            rendered("s3", &format!("{DAY}_s3.md")),
            rendered("s4", &format!("{DAY}_s4.md")),
        )
    );
    assert!(
        v[1].0
            .stdout
            .contains(&rendered("s1", &format!("{DAY}_s1.md"))),
        "{}",
        v[1].0.stdout
    );
    assert!(
        v[1].0
            .stdout
            .contains(&rendered("s2", &format!("{DAY}_s2.md"))),
        "{}",
        v[1].0.stdout
    );

    // Automation: AUTO (both header spellings) sends to inbox/; the project
    // is the first token; a project with no file, and one with no
    // Automation, go to review.
    let (s, _) = one(
        "automation",
        RUNNER,
        &|fx| {
            let p = fx.tasks().join("projects");
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("p1.md"), "## Automation: AUTO\n").unwrap();
            std::fs::write(p.join("p2.md"), "# p2\n## Automation\n auto \n").unwrap();
            std::fs::write(p.join("p3.md"), "## Automation: off\n").unwrap();
            job(
                fx,
                "a1.md",
                &template("daily", "## Project: p1 extra\n", "One.\n"),
            );
            job(
                fx,
                "a2.md",
                &template("daily", "## Project\np2\n", "Two.\n"),
            );
            job(
                fx,
                "a3.md",
                &template("daily", "## Project: p3\n", "Three.\n"),
            );
            job(
                fx,
                "a4.md",
                &template("daily", "## Project: p4\n", "Four.\n"),
            );
        },
        Inv::default(),
    );
    assert_eq!(
        s.tree[&format!("inbox/{DAY}_a1.md")],
        "## Project\np1\n\n## Runner\nfake\n\nOne.\n"
    );
    assert!(
        s.tree.contains_key(&format!("inbox/{DAY}_a2.md")),
        "{:?}",
        s.tree.keys()
    );
    assert!(
        s.tree
            .contains_key(&format!("backlog-for-review/{DAY}_a3.md"))
    );
    assert!(
        s.tree
            .contains_key(&format!("backlog-for-review/{DAY}_a4.md"))
    );

    // Bodies: job_body is case-sensitive while field is not, a next-line
    // value stays in the body, CRLF headers, no final newline.
    let (s, _) = one(
        "bodies",
        RUNNER,
        &|fx| {
            job(
                fx,
                "b1.md",
                "## kind: template\n## Schedule: daily\n\nLower.\n",
            );
            job(
                fx,
                "b2.md",
                "## Kind\ntemplate\n## Schedule: daily\n## Project\nnl\n\nNext-line.",
            );
            job(
                fx,
                "b3.md",
                "## Kind: template\r\n## Schedule: daily\r\n\r\nCRLF.\r\n",
            );
        },
        Inv::default(),
    );
    assert_eq!(
        s.tree[&format!("backlog-for-review/{DAY}_b1.md")],
        "## Runner\nfake\n\n## kind: template\n## Schedule: daily\n\nLower.\n"
    );
    assert!(
        s.tree
            .contains_key(&format!("backlog-for-review/{DAY}_b3.md")),
        "{:?}",
        s.tree.keys()
    );

    // A stray file that looks like a job is named before the job list; one
    // that does not, a dotfile and a directory are not.
    let (s, _) = one(
        "stray",
        RUNNER,
        &|fx| {
            job(
                fx,
                "dirty-git-trees",
                "## Kind: template\n## Schedule daily\n",
            );
            job(fx, "notes.txt", "## Kindly\n");
            job(fx, "other", "x\n##\tSchedule:daily\n");
            job(fx, ".dot", "## Kind: template\n");
            std::fs::create_dir_all(fx.tasks().join("scheduled/dir")).unwrap();
            daily(fx);
        },
        Inv::default(),
    );
    assert_eq!(
        s.stdout,
        format!(
            "ai-scheduled: WARNING: 'dirty-git-trees' looks like a job but has no .md extension — IGNORED. Rename it to enable it.\n\
ai-scheduled: WARNING: 'other' looks like a job but has no .md extension — IGNORED. Rename it to enable it.\n{}",
            rendered("rep", &format!("{DAY}_rep.md"))
        )
    );

    // Review Focus slugs (the directory and the unreadable file have their
    // own tests): raw slugs in names and stamps; dotfiles are not globbed.
    let (s, _) = one(
        "slugs",
        RUNNER,
        &|fx| {
            for n in ["Watch.md", "my job.md", "x.y.md", ".hidden.md"] {
                job(fx, n, &template("daily", "", "S.\n"));
            }
        },
        Inv::default(),
    );
    for k in [
        format!("backlog-for-review/{DAY}_Watch.md"),
        format!("backlog-for-review/{DAY}_my job.md"),
        format!("backlog-for-review/{DAY}_x.y.md"),
        "scheduled/.state/Watch.run".into(),
        "scheduled/.state/my job.run".into(),
        "scheduled/.state/x.y.run".into(),
    ] {
        assert!(s.tree.contains_key(&k), "{k}: {:?}", s.tree.keys());
    }
    assert!(!s.stdout.contains("hidden"), "{}", s.stdout);
}

/// A directory named `d.md` is globbed as a job. bash `[ -r ]` passes, so
/// it gets the default runner and is skipped as missing `## Kind`; awk
/// prints a warning for each of the six fields read (five with `--runner`,
/// where `runner_from_job` is not called). Rust prints one line of its own
/// instead (the tool-message departure family); everything else is equal.
#[test]
fn directory_job_matches_bash() {
    bashref_test!();
    let prepare = |fx: &Fixture| {
        std::fs::create_dir_all(fx.tasks().join("scheduled/d.md")).unwrap();
        job(fx, "e.md", &template("daily", "", "E.\n"));
    };
    for (inv, extra, warnings, line) in [
        (
            Inv::default(),
            RUNNER,
            6,
            "ai-scheduled: job 'd': missing ## Kind — skipping\n",
        ),
        (
            Inv {
                runner: Some("fake"),
                ..Inv::default()
            },
            "",
            5,
            "ai-scheduled: job 'd': missing ## Kind — skipping\n",
        ),
        (
            Inv::default(),
            "",
            6,
            "ai-scheduled: job 'd': no ## Runner and no default_runner in config — skipping (config error, not a job error)\n",
        ),
    ] {
        let (bx, _) = fixture(extra);
        let (rx, cfg) = fixture(extra);
        prepare(&bx);
        prepare(&rx);
        let mut bash = bash_side(&bx, &inv);
        let (mut rust, _) = rust_side(&rx, &cfg, &inv);
        let lines: Vec<_> = bash.stderr.lines().collect();
        assert_eq!(lines.len(), warnings, "{}", bash.stderr);
        assert!(
            lines
                .iter()
                .all(|l| l.contains("<TREE>/tasks/scheduled/d.md") && l.contains("is a directory")),
            "{}",
            bash.stderr
        );
        assert_eq!(
            rust.stderr,
            "ai-scheduled: <TREE>/tasks/scheduled/d.md: Is a directory\n"
        );
        assert!(rust.stdout.starts_with(line), "{}", rust.stdout);
        bash.stderr.clear();
        rust.stderr.clear();
        assert_eq!(rust, bash, "{inv:?} {extra:?}");
    }
}

/// Both sides stop where bash's `set -e` stops, with status 1: everything
/// is equal but stderr, which is each side's own diagnostic (Rust's is one
/// `ai-scheduled: ` line); both name `needle`. `guarded` names the paths to
/// restore to 0755 after both sides ran.
fn compare_abort_guarded(
    name: &str,
    prepare: &dyn Fn(&Fixture),
    guarded: &dyn Fn(&Fixture) -> Vec<PathBuf>,
    needle: &str,
) -> Side {
    let (bx, _) = fixture(RUNNER);
    let (rx, cfg) = fixture(RUNNER);
    prepare(&bx);
    prepare(&rx);
    let _g = Restore([guarded(&bx), guarded(&rx)].concat());
    let mut bash = bash_side(&bx, &Inv::default());
    let (mut rust, outcome) = rust_side(&rx, &cfg, &Inv::default());
    assert!(
        bash.stderr.contains(needle),
        "{name}: bash: {}",
        bash.stderr
    );
    assert!(
        rust.stderr.contains(needle),
        "{name}: rust: {}",
        rust.stderr
    );
    assert!(
        rust.stderr.starts_with("ai-scheduled: "),
        "{name}: {}",
        rust.stderr
    );
    assert_eq!(rust.stderr.lines().count(), 1, "{name}: {}", rust.stderr);
    bash.stderr.clear();
    rust.stderr.clear();
    assert_eq!(rust, bash, "{name}");
    assert_eq!(rust.status, 1, "{name}");
    assert!(
        matches!(&outcome, JobsOutcome::Aborted { status: 1, .. }),
        "{name}: {outcome:?}"
    );
    assert_inbox_absent(&rust);
    rust
}

fn compare_abort(name: &str, prepare: &dyn Fn(&Fixture), needle: &str) -> Side {
    compare_abort_guarded(name, prepare, &|_| Vec::new(), needle)
}

/// The template kind's `set -e` stops reachable as root. Job `a` sorts
/// before `b`, which never runs.
#[test]
fn template_aborts_match_bash() {
    bashref_test!();
    let jobs = |fx: &Fixture| {
        job(fx, "a.md", &template("daily", "", "A.\n"));
        job(fx, "b.md", &template("daily", "", "B.\n"));
    };
    // backlog-for-review/ not creatable: the mkdir, before any output.
    let s = compare_abort(
        "target_mkdir",
        &|fx| {
            jobs(fx);
            std::fs::write(fx.tasks().join("backlog-for-review"), "").unwrap();
        },
        "File exists",
    );
    assert_eq!(s.stdout, "");
    // Both names are directories: the render's redirection.
    let s = compare_abort(
        "render",
        &|fx| {
            jobs(fx);
            for n in ["a.md", "a-09-41.md"] {
                std::fs::create_dir_all(fx.tasks().join(format!("backlog-for-review/{DAY}_{n}")))
                    .unwrap();
            }
        },
        "Is a directory",
    );
    assert_eq!(s.stdout, "");
    // The stamp: after the file and its line.
    let s = compare_abort(
        "stamp_mkdir",
        &|fx| {
            jobs(fx);
            std::fs::write(fx.tasks().join("scheduled/.state"), "").unwrap();
        },
        "File exists",
    );
    assert_eq!(s.stdout, rendered("a", &format!("{DAY}_a.md")));
    assert!(
        !s.tree
            .contains_key(&format!("backlog-for-review/{DAY}_b.md"))
    );
    let s = compare_abort(
        "stamp_write",
        &|fx| {
            jobs(fx);
            std::fs::create_dir_all(fx.tasks().join("scheduled/.state/a.run")).unwrap();
        },
        "Is a directory",
    );
    assert_eq!(s.stdout, rendered("a", &format!("{DAY}_a.md")));
}

fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

/// Restores mode 0755 on paths a case made unreadable, so the fixtures can
/// be removed.
struct Restore(Vec<PathBuf>);
impl Drop for Restore {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for p in &self.0 {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
        }
    }
}

fn chmod(p: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// The cases only an ordinary user can reach (root ignores mode bits);
/// `scripts/test-linux` runs this again as nobody.
/// - An unreadable job: `runner_from_job` fails first, so it is skipped as
///   having no runner; with `--runner` it is skipped as missing `## Kind`.
/// - `backlog-for-review/` not writable: the render's redirection stops
///   the sweep; `tasks/` not writable: the mkdir does.
#[test]
fn sweep_nonroot_matches_bash() {
    bashref_test!();
    if is_root() {
        eprintln!("skipped: running as root, modes are ignored");
        return;
    }
    let unreadable = |fx: &Fixture| {
        let p = job(fx, "u.md", &template("daily", "", "U.\n"));
        chmod(&p, 0o000);
        job(fx, "v.md", &template("daily", "", "V.\n"));
    };
    for (inv, line) in [
        (
            Inv::default(),
            "ai-scheduled: job 'u': no ## Runner and no default_runner in config — skipping (config error, not a job error)\n",
        ),
        (
            Inv {
                runner: Some("fake"),
                ..Inv::default()
            },
            "ai-scheduled: job 'u': missing ## Kind — skipping\n",
        ),
    ] {
        let (bx, _) = fixture(RUNNER);
        let (rx, cfg) = fixture(RUNNER);
        unreadable(&bx);
        unreadable(&rx);
        let _g = Restore(vec![
            bx.tasks().join("scheduled/u.md"),
            rx.tasks().join("scheduled/u.md"),
        ]);
        let bash = bash_side(&bx, &inv);
        let (rust, _) = rust_side(&rx, &cfg, &inv);
        assert_eq!(rust, bash, "{inv:?}");
        assert!(rust.stdout.starts_with(line), "{}", rust.stdout);
        assert_eq!(rust.tree["scheduled/u.md"], "<unreadable>");
    }

    let jobs = |fx: &Fixture| {
        job(fx, "a.md", &template("daily", "", "A.\n"));
        job(fx, "b.md", &template("daily", "", "B.\n"));
    };
    let target = |fx: &Fixture| fx.tasks().join("backlog-for-review");
    let s = compare_abort_guarded(
        "render_denied",
        &|fx: &Fixture| {
            jobs(fx);
            std::fs::create_dir_all(target(fx)).unwrap();
            chmod(&target(fx), 0o555);
        },
        &|fx: &Fixture| vec![target(fx)],
        "Permission denied",
    );
    assert_eq!(s.stdout, "");
    let s = compare_abort_guarded(
        "mkdir_denied",
        &|fx: &Fixture| {
            jobs(fx);
            chmod(fx.tasks(), 0o555);
        },
        &|fx: &Fixture| vec![fx.tasks().to_path_buf()],
        "Permission denied",
    );
    assert_eq!(s.stdout, "");
}
