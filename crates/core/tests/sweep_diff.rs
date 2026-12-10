//! `sweep` == one bash `ai-task` launcher invocation: stdout, stderr, exit
//! status, the tree afterwards, notifications, and the spawned session.
//!
//! One sequential test over a scenario table: each scenario builds a fixture,
//! clones it, runs bash on the original and `sweep` on the clone.
#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::notify::Notifier;
use ai_core::picker::Sessions;
use ai_core::sweep::*;
use ai_core::tree::Tree;
use ai_core::worktree::prune_isolated_worktrees;
use chrono::{Local, NaiveDateTime};
use pretty_assertions::assert_eq;
use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime};
use support::launcher::{BashRun, Fixture};
use support::mask;

fn now() -> (SystemTime, NaiveDateTime) {
    (SystemTime::now(), Local::now().naive_local())
}

struct ActiveSession(Option<String>);
impl Sessions for ActiveSession {
    fn is_live(&self, s: &str) -> bool {
        self.0.as_deref() == Some(s)
    }
}

/// Records notifications the way the bash stub logs them (`$*`).
#[derive(Default)]
struct LogNotifier(RefCell<Vec<String>>);
impl Notifier for LogNotifier {
    fn critical(&self, title: &str, body: &str) {
        self.0
            .borrow_mut()
            .push(format!("-u critical {title} {body}"));
    }
    fn normal(&self, title: &str, body: &str) {
        self.0.borrow_mut().push(format!("{title} {body}"));
    }
}

#[derive(Default)]
struct RecordingSpawner(RefCell<Vec<Claimed>>);
impl Spawner for RecordingSpawner {
    fn spawn(&self, c: &Claimed) -> io::Result<()> {
        self.0.borrow_mut().push(c.clone());
        Ok(())
    }
}

struct Scenario {
    name: &'static str,
    config: &'static str,
    setup: Box<dyn Fn(&Fixture)>,
    /// `@x` stands for `<tasks>/x` of the fixture the side runs on.
    args: &'static [&'static str],
    active_session: Option<&'static str>,
    /// bash gets `@x` as the relative `tasks/x`, run from the fixture root;
    /// `sweep` gets the absolute path plus that text as `task_display`.
    relative: bool,
}

fn sc(
    name: &'static str,
    config: &'static str,
    args: &'static [&'static str],
    setup: impl Fn(&Fixture) + 'static,
) -> Scenario {
    Scenario {
        name,
        config,
        setup: Box::new(setup),
        args,
        active_session: None,
        relative: false,
    }
}

const ALPHA: &str = "default_runner=alpha\n";

fn task(fx: &Fixture, name: &str, runner: Option<&str>, extra: &str, mtime: i64) {
    let mut body = format!("# {name}\n");
    if let Some(r) = runner {
        body.push_str(&format!("\n## Runner\n{r}\n"));
    }
    body.push_str(extra);
    fx.task(name, &body, mtime);
}

fn precond(fx: &Fixture, name: &str, command: &str, mtime: i64) {
    let extra = format!("\n## Precondition\n{command}\n\n## Tasks\n1. work\n");
    task(fx, name, Some("beta"), &extra, mtime);
}

fn put(fx: &Fixture, rel: &str, body: &str) {
    let p = fx.tasks().join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

fn blocked_tree(fx: &Fixture) {
    put(fx, "review/parent.md", "# parent\n");
    task(fx, "dead", None, "\n## Depends-on\nparent\n", 101);
    task(fx, "lost", None, "\n## Depends-on\nghost.md\n", 102);
    task(fx, "queued", None, "\n## Depends-on\nparent\n", 103);
    task(fx, "waiter", None, "\n## Depends-on\nqueued\n", 104);
    task(fx, "other", Some("beta"), "", 105);
}

fn odd_names(fx: &Fixture, order: [&str; 3]) {
    for (i, n) in order.iter().enumerate() {
        task(fx, n, None, "body\n", 100 + i as i64);
    }
}

fn scenarios() -> Vec<Scenario> {
    vec![
        sc("automatic_dispatch", ALPHA, &[], |fx| {
            task(fx, "first", Some("beta"), "", 101)
        }),
        sc("automatic_dry_run", ALPHA, &["--dry-run"], |fx| {
            task(fx, "first", Some("beta"), "", 101)
        }),
        sc(
            "named_overrides_runner_without_valid_default",
            "default_runner=missing\n",
            &["@inbox/first.md", "--runner", "alpha"],
            |fx| task(fx, "first", Some("beta"), "", 101),
        ),
        sc(
            "named_runs_with_warning",
            ALPHA,
            &["@inbox/first.md"],
            |fx| precond(fx, "first", "false", 101),
        ),
        sc("failing_precondition_next_claimed", ALPHA, &[], |fx| {
            precond(fx, "first", "test -f secret", 101);
            task(fx, "second", Some("beta"), "", 102);
        }),
        sc("precondition_marker_kept", ALPHA, &[], |fx| {
            precond(fx, "first", "exit 7", 101);
            put(fx, ".precondition/first", "since: 2026-01-01 00:00\n");
            put(fx, ".precondition/gone", "since: x\n");
        }),
        sc("precondition_met_again", ALPHA, &[], |fx| {
            precond(fx, "first", "true", 101);
            put(fx, ".precondition/first", "since: 2026-01-01 00:00\n");
        }),
        sc(
            "dry_run_writes_no_status_file",
            ALPHA,
            &["--dry-run"],
            |fx| precond(fx, "first", "false", 101),
        ),
        sc(
            "blocked_dependency_not_checked",
            ALPHA,
            &["--dry-run"],
            |fx| {
                let extra = "\n## Depends-on\nmissing\n\n## Precondition\ntouch tasks/probe\n";
                task(fx, "first", Some("beta"), extra, 101);
            },
        ),
        sc(
            "explicit_runner_in_cooldown",
            ALPHA,
            &["--runner", "alpha"],
            |fx| {
                task(fx, "first", Some("alpha"), "", 101);
                put(fx, ".auth-cooldown-alpha", "");
            },
        ),
        sc("cooldown_skipped_per_candidate", ALPHA, &[], |fx| {
            task(fx, "first", Some("alpha"), "", 101);
            task(fx, "second", Some("beta"), "", 102);
            put(fx, ".auth-cooldown-alpha", "");
        }),
        sc(
            "nothing_eligible_full_report",
            ALPHA,
            &["--runner", "alpha"],
            blocked_tree,
        ),
        sc(
            "dead_only_after_claim",
            ALPHA,
            &["--runner", "alpha"],
            |fx| {
                blocked_tree(fx);
                task(fx, "ready", None, "", 106);
            },
        ),
        sc("cycle_hint", ALPHA, &[], |fx| {
            task(fx, "a", None, "\n## Depends-on\nb\n", 101);
            task(fx, "b", None, "\n## Depends-on\na\n", 102);
        }),
        sc("odd_name_space", ALPHA, &[], |fx| {
            odd_names(fx, ["a b", "-x", "ç"])
        }),
        sc("odd_name_dash", ALPHA, &[], |fx| {
            odd_names(fx, ["-x", "ç", "a b"])
        }),
        sc("odd_name_multibyte", ALPHA, &[], |fx| {
            odd_names(fx, ["ç", "a b", "-x"])
        }),
        sc("named_task_not_found", ALPHA, &["@inbox/gone.md"], |fx| {
            task(fx, "other", None, "", 101)
        }),
        sc(
            "dry_run_with_task_argument",
            ALPHA,
            &["--dry-run", "@inbox/first.md"],
            |fx| task(fx, "first", None, "", 101),
        ),
        sc("empty_inbox", ALPHA, &[], |_| {}),
        sc("invalid_runner_flag", ALPHA, &["--runner", "Bad!"], |fx| {
            task(fx, "first", None, "", 101)
        }),
        sc("unknown_runner_flag", ALPHA, &["--runner", "nope"], |fx| {
            task(fx, "first", None, "", 101)
        }),
        sc("unknown_task_provider_skipped", ALPHA, &[], |fx| {
            task(fx, "first", Some("missing"), "", 101);
            task(fx, "second", Some("beta"), "", 102);
        }),
        sc("named_blocked", ALPHA, &["@inbox/child.md"], |fx| {
            put(fx, "run/parent.md", "# parent\n");
            task(fx, "child", None, "\n## Depends-on\nparent.md\n", 101);
        }),
        sc("named_no_runner", "", &["@inbox/bare.md"], |fx| {
            task(fx, "bare", None, "", 101)
        }),
        Scenario {
            active_session: Some("ai-beta-busy"),
            ..sc("named_live_session", ALPHA, &["@inbox/busy.md"], |fx| {
                task(fx, "busy", Some("beta"), "", 101)
            })
        },
        Scenario {
            active_session: Some("ai-beta-first"),
            ..sc("auto_live_session_skipped", ALPHA, &[], |fx| {
                task(fx, "first", Some("beta"), "", 101);
                task(fx, "second", None, "", 102);
            })
        },
        sc("named_already_in_run", ALPHA, &["@run/again.md"], |fx| {
            put(fx, "run/again.md", "# again\n")
        }),
        Scenario {
            relative: true,
            ..sc("relative_not_found", ALPHA, &["@inbox/gone.md"], |fx| {
                task(fx, "other", None, "", 101)
            })
        },
        Scenario {
            relative: true,
            ..sc("relative_no_runner", "", &["@inbox/bare.md"], |fx| {
                task(fx, "bare", None, "", 101)
            })
        },
        Scenario {
            relative: true,
            ..sc(
                "relative_claim_with_warning",
                ALPHA,
                &["@inbox/first.md"],
                |fx| precond(fx, "first", "false", 101),
            )
        },
    ]
}

fn resolve_arg(fx: &Fixture, a: &str) -> String {
    match a.strip_prefix('@') {
        Some(rel) => fx.tasks().join(rel).to_string_lossy().into_owned(),
        None => a.to_owned(),
    }
}

/// (session, task file, runner) from the bash tmux call, the `bash -lc`
/// string decoded by bash itself.
fn bash_spawn(args: &[String]) -> (String, String, String) {
    let s = args.iter().position(|a| a == "-s").expect("-s");
    let session = args[s + 1].clone();
    let line = args.last().expect("command line");
    let out = Command::new("bash")
        .args(["-c", r#"eval "set -- $1"; printf '%s\0' "$@""#, "_", line])
        .output()
        .expect("decode");
    let words: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .map(str::to_owned)
        .collect();
    let at = |flag: &str| {
        let i = words.iter().position(|w| w == flag).expect(flag);
        words[i + 1].clone()
    };
    (session, at("--run"), at("--runner"))
}

fn run_rust(fx: &Fixture, sc: &Scenario) -> (BashRun, Option<Claimed>) {
    let home = fx.root().to_path_buf();
    let ctx = Ctx {
        tree: Tree::new(fx.tasks()),
        cfg: Config::parse(sc.config, &home),
        providers_dir: Some(fx.root().join("app/providers")),
        cli_path: None,
        home,
    };
    let args: Vec<String> = sc.args.iter().map(|a| resolve_arg(fx, a)).collect();
    let typed = sc
        .args
        .iter()
        .find_map(|a| a.strip_prefix('@'))
        .map(|rel| OsString::from(format!("tasks/{rel}")));
    let (mut runner, mut task, mut dry_run) = (None, None::<PathBuf>, false);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--runner" => {
                runner = Some(args[i + 1].as_str());
                i += 1;
            }
            "--dry-run" => dry_run = true,
            other => task = Some(PathBuf::from(other)),
        }
        i += 1;
    }
    let sessions = ActiveSession(sc.active_session.map(str::to_owned));
    let notifier = LogNotifier::default();
    let spawner = RecordingSpawner::default();
    let deps = SweepDeps {
        sessions: &sessions,
        notifier: &notifier,
        spawner: &spawner,
        prune: &prune_isolated_worktrees,
        now,
        lock_wait: Duration::from_secs(30),
    };
    let sweep_args = SweepArgs {
        runner_flag: runner,
        task: task.as_deref(),
        task_display: typed.as_deref().filter(|_| sc.relative),
        dry_run,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let outcome = sweep(&ctx, &sweep_args, &deps, &mut out, &mut err);
    let run = BashRun {
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
        status: i32::from(exit_code(&outcome)),
        tmux_args: None,
        notifications: notifier.0.into_inner(),
    };
    let claimed = spawner.0.into_inner().pop();
    (fx.mask_run(&run), claimed)
}

fn check(sc: &Scenario) {
    let fx = Fixture::new();
    fx.config(sc.config);
    for r in ["alpha", "beta"] {
        fx.provider(r);
    }
    (sc.setup)(&fx);
    let copy = fx.clone_tree();

    let args: Vec<String> = sc
        .args
        .iter()
        .map(|a| match a.strip_prefix('@') {
            Some(rel) if sc.relative => format!("tasks/{rel}"),
            _ => resolve_arg(&fx, a),
        })
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let env: Vec<(&str, &str)> = sc
        .active_session
        .map(|s| ("ACTIVE_SESSION", s))
        .into_iter()
        .collect();
    let raw = if sc.relative {
        fx.bash_in(fx.root(), &args, &env)
    } else {
        fx.bash(&args, &env)
    };
    let bash = fx.mask_run(&raw);
    let (rust, claimed) = run_rust(&copy, sc);

    let name = sc.name;
    assert_eq!(rust.stdout, bash.stdout, "{name}: stdout");
    assert_eq!(rust.stderr, bash.stderr, "{name}: stderr");
    assert_eq!(rust.status, bash.status, "{name}: status");
    assert_eq!(
        rust.notifications, bash.notifications,
        "{name}: notifications"
    );
    assert_eq!(copy.snapshot(), fx.snapshot(), "{name}: tree");
    let rust_spawn = claimed.map(|c| {
        (
            c.session,
            mask(&c.task_file.to_string_lossy(), copy.root()),
            c.runner,
        )
    });
    // Decoded before masking: `<TREE>` would read as a redirection.
    let bash_spawn = raw.tmux_args.as_deref().map(|a| {
        let (session, file, runner) = bash_spawn(a);
        (session, mask(&file, fx.root()), runner)
    });
    assert_eq!(rust_spawn, bash_spawn, "{name}: spawn");
    eprintln!(
        "  {name}: exit {}, {} stdout line(s), {} notification(s), spawn {:?}",
        bash.status,
        bash.stdout.lines().count(),
        bash.notifications.len(),
        bash_spawn.map(|s| s.0)
    );
}

#[test]
fn sweep_matches_bash() {
    bashref_test!();
    let all = scenarios();
    assert!(all.len() >= 12);
    for sc in &all {
        check(sc);
    }
    eprintln!("sweep_diff: {} scenarios compared with bash", all.len());
}

#[test]
fn scenario_names_are_unique() {
    let all = scenarios();
    let mut names: Vec<_> = all.iter().map(|s| s.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all.len());
}
