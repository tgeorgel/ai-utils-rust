//! `run::run` == bash `ai-task --run`, from the task-file check to the end
//! of the work phase. Every case here ends before grading: a refusal, an
//! abort or a deferral.
//!
//! Each case builds twin fixtures. bash runs on one, `run::run` on the
//! other; stdout, stderr, exit status, the tree, the stub calls and the
//! notifications must be equal once masked. The task is in `run/`, as the
//! launcher leaves it, unless the case says otherwise.
//!
//! Provider stderr: the shell provider's own functions write to the process
//! stderr, not to the run's `err`. bash captures them in its stderr, so a
//! case where bash's stderr equals the Rust `err` exactly shows the stub
//! printed nothing there; the Rust side runs the same functions on the same
//! inputs.
#[macro_use]
mod support;

use ai_core::locks::lock_exclusive;
use ai_core::run::{Deferral, RunOutcome};
use ai_core::taskfile::{retries_from_task, section};
use pretty_assertions::assert_eq;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use support::launcher::Fixture;
use support::run::{Side, bash_side, rust_side};

const RUNNER: &str = "alpha";
const CONFIG: &str = "default_runner=alpha\nsuggest_enabled=0\n";
const TASK: &str = "# t\n\n## Retries\n1\n\nDo it.\n";
const PROJECT_TASK: &str = "# t\n\n## Project\ndemo\n\n## Retries\n1\n\nDo it.\n";

struct Case {
    config: &'static str,
    task: &'static str,
    /// Leave the task in `inbox/` (a direct `--run`).
    in_inbox: bool,
    /// Run on this path under `tasks/` instead of the task file.
    path: Option<&'static str>,
    /// Responses `(rc, stderr, text)` for calls 1, 2, …
    responses: Vec<(i32, Option<&'static str>, &'static str)>,
    /// Project files `(name, body)`.
    projects: &'static [(&'static str, &'static str)],
    /// Appended to `script.sh`.
    provider: &'static str,
    prepare: fn(&Fixture),
}

fn case(task: &'static str, responses: Vec<(i32, Option<&'static str>, &'static str)>) -> Case {
    Case {
        config: CONFIG,
        task,
        in_inbox: false,
        path: None,
        responses,
        projects: &[],
        provider: "",
        prepare: |_| {},
    }
}

/// An agent killed with no output: the interrupted deferral.
fn killed() -> Vec<(i32, Option<&'static str>, &'static str)> {
    vec![(137, None, "")]
}

fn setup(c: &Case) -> (Fixture, String, PathBuf) {
    let fx = Fixture::new();
    let cfg = fx.config(c.config);
    fx.script_provider(RUNNER);
    let provider_file = fx.root().join(format!("app/providers/{RUNNER}.sh"));
    let mut text = std::fs::read_to_string(&provider_file).unwrap();
    text.push_str(c.provider);
    std::fs::write(&provider_file, text).unwrap();
    for (n, (rc, err, text)) in c.responses.iter().enumerate() {
        fx.respond(n + 1, *rc, *err, text);
    }
    let projects = fx.tasks().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    for (name, body) in c.projects {
        std::fs::write(projects.join(format!("{name}.md")), body).unwrap();
    }
    let mut task = fx.task("t", c.task, 1_000);
    if !c.in_inbox {
        let run = fx.tasks().join("run");
        std::fs::create_dir_all(&run).unwrap();
        let dest = run.join("t.md");
        std::fs::rename(&task, &dest).unwrap();
        task = dest;
    }
    if let Some(p) = c.path {
        task = fx.tasks().join(p);
    }
    (c.prepare)(&fx);
    (fx, cfg, task)
}

/// Runs both sides and asserts they agree on everything.
fn compare(name: &str, c: &Case) -> (Side, RunOutcome, Fixture) {
    let (bash, rust, outcome, rx) = sides(c, None);
    assert_eq!(rust, bash, "{name}");
    (rust, outcome, rx)
}

/// Both sides stop where bash's `set -e` stops: everything is equal but
/// stderr, which is each side's own diagnostic (bash's names its line);
/// both name `needle`.
fn compare_abort(name: &str, c: &Case, needle: &str) -> (Side, Fixture) {
    let (mut bash, mut rust, outcome, rx) = sides(c, None);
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
        rust.stderr.starts_with("ai-task: "),
        "{name}: {}",
        rust.stderr
    );
    bash.stderr.clear();
    rust.stderr.clear();
    assert_eq!(rust, bash, "{name}");
    assert!(
        matches!(outcome, RunOutcome::Aborted { .. }),
        "{name}: {outcome:?}"
    );
    assert_eq!(rust.status, 1, "{name}");
    assert!(rust.calls.len() <= 1, "{name}");
    assert!(rust.notifications.is_empty(), "{name}");
    (rust, rx)
}

fn sides(c: &Case, hold: Option<&str>) -> (Side, Side, RunOutcome, Fixture) {
    let (bx, _, btask) = setup(c);
    let holder = hold.map(|p| Holder::new(&bx, p));
    let bash = bash_side(&bx, &btask, None);
    drop(holder);

    let (rx, cfg, rtask) = setup(c);
    let holder = hold.map(|p| Holder::new(&rx, p));
    let (rust, outcome, proposals) = rust_side(&rx, &cfg, &rtask, None, None);
    drop(holder);
    assert!(proposals.is_empty());
    if matches!(
        outcome,
        RunOutcome::Deferred(_) | RunOutcome::NeedsReview(_)
    ) {
        assert_retries_unchanged(&rust, c);
    }
    (bash, rust, outcome, rx)
}

/// `## Retries` of the task file wherever it now is, as it was written.
fn assert_retries_unchanged(side: &Side, c: &Case) {
    let file = ["inbox", "run", "review"]
        .iter()
        .flat_map(|d| [format!("{d}/t.md"), format!("{d}/t.md/t.md")])
        .find_map(|p| side.tree.get(&p))
        .expect("task file somewhere");
    assert_eq!(section(file, "Retries"), section(c.task, "Retries"));
    assert_eq!(retries_from_task(file), Some(1));
}

/// A `flock` process holding `.locks/<project>.lock`. Its `sleep` child
/// inherits the lock, so the whole process group is killed on drop.
struct Holder(Child);

impl Holder {
    fn new(fx: &Fixture, project: &str) -> Holder {
        let locks = fx.tasks().join(".locks");
        std::fs::create_dir_all(&locks).unwrap();
        let mut child = Command::new("flock")
            .arg(locks.join(format!("{project}.lock")))
            .args(["-c", "echo locked; exec sleep 300"])
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn flock");
        let mut line = String::new();
        BufReader::new(child.stdout.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line, "locked\n");
        Holder(child)
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let pid = rustix::process::Pid::from_child(&self.0);
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        let _ = self.0.wait();
    }
}

#[test]
fn missing_task_file() {
    bashref_test!();
    let c = Case {
        path: Some("run/nope.md"),
        ..case(TASK, vec![])
    };
    let (rust, outcome, _) = compare("missing_task_file", &c);
    assert_eq!(outcome, RunOutcome::NotFound);
    assert_eq!(
        rust.stderr,
        "Task file not found: <TREE>/tasks/run/nope.md\n"
    );
    assert_eq!(rust.status, 1);
}

#[test]
fn no_runner() {
    bashref_test!();
    let c = Case {
        config: "suggest_enabled=0\n",
        ..case(TASK, vec![])
    };
    let (rust, outcome, _) = compare("no_runner", &c);
    assert_eq!(outcome, RunOutcome::NoRunner);
    assert_eq!(
        rust.stderr,
        "No runner: task has no ## Runner section and config sets no default_runner.\n"
    );
}

#[test]
fn unknown_provider() {
    bashref_test!();
    let c = Case {
        config: "default_runner=zeta\n",
        ..case(TASK, vec![])
    };
    let (rust, outcome, _) = compare("unknown_provider", &c);
    let msg = "load_provider: unknown runner 'zeta' (no providers/zeta.sh under <TREE>/app)";
    assert!(
        matches!(outcome, RunOutcome::ProviderLoad(_)),
        "{outcome:?}"
    );
    assert_eq!(rust.stderr, format!("{msg}\n"));
    // Nothing was created: the provider loads before the mkdir list.
    assert!(!rust.tree.keys().any(|k| k.starts_with("done/")));
}

/// `ai_run` copies the state file before playing its response.
const SEE_STATE: &str = r#"
eval "script_$(declare -f ai_run)"
ai_run() { cp "$stub_dir/../tasks/run/t.state" "$stub_dir/state.seen"; script_ai_run "$@"; }
"#;

#[test]
fn state_file_written_then_removed() {
    bashref_test!();
    let c = Case {
        provider: SEE_STATE,
        ..case(TASK, killed())
    };
    let (bx, _, btask) = setup(&c);
    let bash = bash_side(&bx, &btask, None);
    let (rx, cfg, rtask) = setup(&c);
    let (rust, _, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert_eq!(rust, bash);
    let seen = |fx: &Fixture| {
        support::mask(
            &std::fs::read_to_string(fx.root().join("script/state.seen")).unwrap(),
            fx.root(),
        )
    };
    assert_eq!(seen(&rx), seen(&bx));
    assert_retries_unchanged(&rust, &c);
    assert_eq!(
        seen(&rx),
        "task=t\nrunner=alpha\nsession=ai-alpha-t\nstarted=<TS>\n"
    );
    assert!(!rust.tree.contains_key("run/t.state"));
}

#[test]
fn project_alias_line_printed() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", "# demo\n\n## Aliases\n- demoproj\n")],
        ..case(
            "# t\n\n## Project\ndemoproj\n\n## Retries\n1\n\nDo it.\n",
            killed(),
        )
    };
    let (rust, _, _) = compare("project_alias_line_printed", &c);
    assert_eq!(
        rust.stdout,
        "ai-task: project 'demoproj' locks as 'demo' (declared alias of the same repository)\n"
    );
    assert!(rust.tree.contains_key(".locks/demo.lock"));
}

#[test]
fn project_lock_busy_defers() {
    bashref_test!();
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=0\nproject_lock_wait_min=0\n",
        projects: &[("demo", "# demo\n")],
        ..case(PROJECT_TASK, killed())
    };
    let (bash, rust, outcome, _) = sides(&c, Some("demo"));
    assert_eq!(rust, bash);
    assert_eq!(outcome, RunOutcome::Deferred(Deferral::ProjectBusy));
    assert_eq!(rust.status, 0);
    assert!(rust.calls.is_empty());
    assert!(rust.notifications.is_empty());
    assert!(rust.tree.contains_key("inbox/t.md"));
    assert!(!rust.tree.contains_key("run/t.state"));
    assert_eq!(
        rust.tree["DONE.md"],
        "## <TS> - t\n\n**Runner:** alpha\n**Status:** DEFERRED (project 'demo' busy — lock wait timed out, not counted as retry)\n\n"
    );
    assert_retries_unchanged(&rust, &c);
}

#[test]
fn unknown_isolation_to_review() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", "# demo\n\n## Isolation\nbogus\n")],
        ..case(PROJECT_TASK, killed())
    };
    let (rust, outcome, _) = compare("unknown_isolation_to_review", &c);
    assert!(matches!(outcome, RunOutcome::NeedsReview(_)), "{outcome:?}");
    assert_eq!(rust.status, 1);
    assert!(rust.calls.is_empty());
    assert!(rust.tree.contains_key("review/t.md"));
    assert_eq!(rust.notifications.len(), 1);
    assert_retries_unchanged(&rust, &c);
}

/// Rust only: worktree isolation takes the refuse path until 1b-3.
#[test]
fn worktree_isolation_refused_not_ported() {
    let c = Case {
        projects: &[("demo", "# demo\n\n## Isolation\nworktree\n")],
        ..case(PROJECT_TASK, killed())
    };
    let (rx, cfg, rtask) = setup(&c);
    let (rust, outcome, proposals) = rust_side(&rx, &cfg, &rtask, None, None);
    let reason = "worktree isolation is not ported yet (phase 1b-3)";
    assert_eq!(
        outcome,
        RunOutcome::NeedsReview(ai_core::run::Review::IsolationRefused(reason.into()))
    );
    assert_eq!(rust.status, 1);
    assert!(rust.calls.is_empty(), "the provider is never called");
    assert!(proposals.is_empty());
    assert!(rust.tree.contains_key("review/t.md"));
    assert!(!rust.tree.contains_key("run/t.md"));
    assert!(!rust.tree.contains_key("run/t.state"));
    assert_eq!(
        rust.tree["DONE.md"],
        format!(
            "## <TS> - t\n\n**Runner:** alpha\n**Status:** NEEDS REVIEW (worktree isolation: {reason} — no retry burned)\n\n"
        )
    );
    assert_eq!(
        rust.notifications,
        [format!(
            "-u critical ai-task [alpha]: Worktree Misconfigured t not run: {reason}. Fix projects/demo.md, then ai-task --unblock."
        )]
    );
    assert_retries_unchanged(&rust, &c);
}

#[test]
fn auth_failure_defers_and_touches_runner_cooldown() {
    bashref_test!();
    // No final newline on the response text: bash prints `ai_json_text`
    // as it is, so the next `echo ""` ends that line.
    let c = case(TASK, vec![(1, None, "STUB-AUTH-FAIL: token expired")]);
    let (rust, outcome, _) = compare("auth_failure", &c);
    assert_eq!(outcome, RunOutcome::Deferred(Deferral::AuthFailure));
    assert_eq!(rust.status, 0);
    assert_eq!(rust.tree[".auth-cooldown-alpha"], "");
    assert!(rust.tree.contains_key("inbox/t.md"));
    assert!(!rust.tree.contains_key("run/t.md"));
    assert_eq!(
        rust.tree["done/<TS>_t.md"],
        "# t\n\n**Runner:** alpha\n**Started:** <TS>\n\n---\n\nDeferred: authentication failure (no work performed, retry not counted).\nSTUB-AUTH-FAIL: token expired\n---\n\n**Deferred:** <TS> — requeued to inbox pending re-authentication.\n"
    );
    assert_retries_unchanged(&rust, &c);
}

/// Quirk: the auth block prints `ai_json_text` raw, trailing newlines and
/// all; here the failure is in the stderr capture.
#[test]
fn auth_failure_report_keeps_raw_response_text() {
    bashref_test!();
    let c = case(TASK, vec![(1, Some("STUB-AUTH-FAIL"), "partial\n\n")]);
    let (rust, outcome, _) = compare("auth_failure_raw", &c);
    assert_eq!(outcome, RunOutcome::Deferred(Deferral::AuthFailure));
    assert!(
        rust.tree["done/<TS>_t.md"].contains("retry not counted).\npartial\n\n\n---\n"),
        "{}",
        rust.tree["done/<TS>_t.md"]
    );
}

#[test]
fn timeout_124_no_output_defers() {
    bashref_test!();
    let c = Case {
        // A stale marker: any non-auth result removes it.
        prepare: |fx| std::fs::write(fx.tasks().join(".auth-cooldown-alpha"), "").unwrap(),
        ..case(TASK, vec![(124, None, "")])
    };
    let (rust, outcome, _) = compare("timeout_124", &c);
    assert_eq!(
        outcome,
        RunOutcome::Deferred(Deferral::Interrupted { status: 124 })
    );
    assert!(!rust.tree.contains_key(".auth-cooldown-alpha"));
    assert!(
        rust.tree["DONE.md"].contains("DEFERRED (run timed out after 45m — not counted as retry)")
    );
    assert!(!rust.tree["done/<TS>_t.md"].contains("_stderr:_"));
    assert_eq!(rust.notifications.len(), 1);
    assert_retries_unchanged(&rust, &c);
}

#[test]
fn interrupted_137_with_stderr_defers() {
    bashref_test!();
    let c = case(TASK, vec![(137, Some("killed by signal"), "")]);
    let (rust, outcome, _) = compare("interrupted_137", &c);
    assert_eq!(
        outcome,
        RunOutcome::Deferred(Deferral::Interrupted { status: 137 })
    );
    assert!(rust.tree["done/<TS>_t.md"].contains("_stderr:_\n```\nkilled by signal\n```\n\n---"));
    assert!(rust.tree.contains_key("inbox/t.md"));
    assert_retries_unchanged(&rust, &c);
}

#[test]
fn dangling_awaiting_eval_stripped_and_runs() {
    bashref_test!();
    let c = case(
        "# t\n\n## Retries\n1\n\n## Awaiting-Eval\n2026-01-01_00-00_t.md\n\n## Notes\nDo it.\n",
        killed(),
    );
    let (rust, _, _) = compare("dangling_awaiting_eval", &c);
    assert_eq!(
        rust.stderr,
        "## Awaiting-Eval named '<TS>_t.md' but <TREE>/tasks/done/<TS>_t.md is gone — running the task normally.\n"
    );
    assert_eq!(rust.calls.len(), 1);
    assert!(!rust.tree["inbox/t.md"].contains("Awaiting-Eval"));
    assert_retries_unchanged(&rust, &c);
}

#[test]
fn direct_run_in_inbox_defers_cleanly() {
    bashref_test!();
    let c = Case {
        in_inbox: true,
        ..case(TASK, killed())
    };
    let (rust, outcome, _) = compare("direct_run_in_inbox", &c);
    assert_eq!(
        outcome,
        RunOutcome::Deferred(Deferral::Interrupted { status: 137 })
    );
    assert_eq!(rust.stderr, "");
    assert!(rust.tree.contains_key("inbox/t.md"));
    assert!(rust.tree["DONE.md"].contains("DEFERRED (run interrupted (exit code 137)"));
    assert_eq!(rust.notifications.len(), 1);
    assert_retries_unchanged(&rust, &c);
}

/// `DONE.md` is a directory: the log append of the auth deferral fails and
/// bash's `set -e` stops there. The result file has its Deferred block; no
/// cooldown marker, no requeue, no notification; the state file is gone.
/// stderr is each side's own diagnostic (bash's names its line number).
#[test]
fn log_append_failure_aborts_like_bash() {
    bashref_test!();
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join("DONE.md")).unwrap(),
        ..case(TASK, vec![(1, None, "STUB-AUTH-FAIL")])
    };
    let (mut bash, mut rust, outcome, _) = sides(&c, None);
    assert!(
        bash.stderr.contains("DONE.md: Is a directory"),
        "{}",
        bash.stderr
    );
    assert!(
        rust.stderr.contains("DONE.md: Is a directory"),
        "{}",
        rust.stderr
    );
    bash.stderr.clear();
    rust.stderr.clear();
    assert_eq!(rust, bash);
    assert!(matches!(outcome, RunOutcome::Aborted { .. }), "{outcome:?}");
    assert_eq!(rust.status, 1);
    assert!(rust.tree.contains_key("run/t.md"));
    assert!(!rust.tree.contains_key("run/t.state"));
    assert!(!rust.tree.contains_key(".auth-cooldown-alpha"));
    assert!(rust.notifications.is_empty());
    assert!(rust.tree["done/<TS>_t.md"].contains("**Deferred:** <TS>"));
}

/// `mkdir -p` fails on `done` (a file) and bash stops before setting its
/// EXIT trap: a state file already there survives on both sides.
#[test]
fn mkdir_failure_aborts_before_the_trap() {
    bashref_test!();
    let c = Case {
        prepare: |fx| {
            std::fs::write(fx.tasks().join("done"), "").unwrap();
            std::fs::write(fx.tasks().join("run/t.state"), "stale\n").unwrap();
        },
        ..case(TASK, killed())
    };
    let (rust, _) = compare_abort("mkdir_failure", &c, "File exists");
    assert_eq!(rust.tree["run/t.state"], "stale\n");
    assert!(rust.calls.is_empty());
}

/// The report header cannot be written (`done/<ts>_t.md` is a directory).
#[test]
fn header_write_failure_aborts() {
    bashref_test!();
    let c = Case {
        prepare: |fx| {
            std::fs::create_dir_all(fx.tasks().join("done/2026-12-06_09-41_t.md")).unwrap()
        },
        ..case(TASK, killed())
    };
    let (rust, _) = compare_abort("header_write", &c, "Is a directory");
    assert!(rust.calls.is_empty());
    assert!(rust.tree.contains_key("run/t.md"));
    assert!(!rust.tree.contains_key("run/t.state"));
}

/// The cooldown marker is a directory: `rm -f` on it fails after a
/// non-auth result.
#[test]
fn cooldown_removal_failure_aborts() {
    bashref_test!();
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join(".auth-cooldown-alpha")).unwrap(),
        ..case(TASK, killed())
    };
    let (rust, _) = compare_abort("cooldown_removal", &c, ".auth-cooldown-alpha");
    assert_eq!(rust.calls.len(), 1);
    assert!(rust.tree.contains_key("run/t.md"));
    assert!(!rust.tree.contains_key("DONE.md"));
}

/// The same marker directory on an auth failure: `touch` succeeds on a
/// directory, so the deferral completes.
#[test]
fn cooldown_directory_touched_on_auth_failure() {
    bashref_test!();
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join(".auth-cooldown-alpha")).unwrap(),
        ..case(TASK, vec![(1, None, "STUB-AUTH-FAIL")])
    };
    let (_, outcome, _) = compare("cooldown_directory_auth", &c);
    assert_eq!(outcome, RunOutcome::Deferred(Deferral::AuthFailure));
}

/// `inbox/t.md` is a directory: bash's `mv` moves the task into it.
#[test]
fn requeue_into_a_directory_moves_inside() {
    bashref_test!();
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join("inbox/t.md")).unwrap(),
        ..case(TASK, killed())
    };
    let (rust, outcome, _) = compare("requeue_into_directory", &c);
    assert_eq!(
        outcome,
        RunOutcome::Deferred(Deferral::Interrupted { status: 137 })
    );
    assert!(rust.tree.contains_key("inbox/t.md/t.md"));
}

/// `review/t.md` is a directory: the refusal's `mv` moves the task into it.
#[test]
fn refuse_into_a_directory_moves_inside() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", "# demo\n\n## Isolation\nbogus\n")],
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join("review/t.md")).unwrap(),
        ..case(PROJECT_TASK, killed())
    };
    let (rust, _, _) = compare("refuse_into_directory", &c);
    assert!(rust.tree.contains_key("review/t.md/t.md"));
}

/// The project lock file is a directory: bash's `exec 9>` fails and the
/// shell exits.
#[test]
fn lock_open_failure_aborts() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", "# demo\n")],
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join(".locks/demo.lock")).unwrap(),
        ..case(PROJECT_TASK, killed())
    };
    let (rust, _) = compare_abort("lock_open", &c, "demo.lock");
    assert!(rust.calls.is_empty());
    assert!(!rust.tree.contains_key("run/t.state"));
}

#[test]
fn lock_holder_is_a_separate_process() {
    // The holder in `project_lock_busy_defers` is seen by Rust locks too.
    bashref_test!();
    let fx = Fixture::new();
    let h = Holder::new(&fx, "demo");
    let p = fx.tasks().join(".locks/demo.lock");
    assert!(lock_exclusive(&p, Duration::ZERO).is_err());
    drop(h);
    assert!(lock_exclusive(&p, Duration::ZERO).is_ok());
}
