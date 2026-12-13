//! Run interop: bash `ai-task --run` and Rust `run::run` share one tree, so
//! one `.locks/<project>.lock`. While one side runs a task of a project, the
//! other side's run of another task of that project waits its lock wait,
//! then defers: logged, back in `inbox/`, no state file, no provider call,
//! no retry burned.
//!
//! The holder's agent call is gated: the `script.sh` provider touches
//! `$stub_dir/entered` (the holder is inside the lock), then waits while
//! `$stub_dir/hold` exists. The holder then finishes normally (bash's
//! children inherit its lock fd, so killing bash would leave it held).
#[macro_use]
mod support;

use ai_core::notify::Notifier;
use ai_core::run::{Deferral, RunArgs, RunDeps, RunOutcome, run};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use support::launcher::Fixture;
use support::run::{LogNotifier, Proposals, fixed_now, rust_side};

const CONFIG: &str = "default_runner=alpha\nsuggest_enabled=0\nproject_lock_wait_min=0\n";
const WORK: &str = "## Summary\ndone\n";
const PASS: &str = "- [PASS] it works: yes\n\nVERDICT: PASS\n";

/// Wraps the stub's `ai_run` in the gate.
const GATE: &str = r#"
eval "_gated_$(declare -f ai_run)"
ai_run() {
    : > "$stub_dir/entered"
    local i=0
    while [ -e "$stub_dir/hold" ] && [ "$i" -lt 600 ]; do
        sleep 0.1
        i=$((i + 1))
    done
    _gated_ai_run "$@"
}
"#;

fn body(name: &str) -> String {
    format!(
        "# {name}\n\n## Project\ndemo\n\n## Retries\n1\n\nDo {name}.\n\n## Acceptance Criteria\n- it works\n"
    )
}

struct Tree {
    fx: Fixture,
    cfg: String,
    holder: PathBuf,
    other: PathBuf,
}

/// Tasks `holder` and `other` of project `demo`, both claimed (in `run/`);
/// the gate closed; the holder's work and grading calls scripted.
fn setup() -> Tree {
    let fx = Fixture::new();
    let cfg = fx.config(CONFIG);
    fx.script_provider("alpha");
    let provider = fx.root().join("app/providers/alpha.sh");
    let mut text = fs::read_to_string(&provider).unwrap();
    text.push_str(GATE);
    fs::write(&provider, text).unwrap();
    fx.respond(1, 0, None, WORK);
    fx.respond(2, 0, None, PASS);
    let projects = fx.tasks().join("projects");
    fs::create_dir_all(&projects).unwrap();
    fs::write(projects.join("demo.md"), "# demo\n").unwrap();
    let run = fx.tasks().join("run");
    fs::create_dir_all(&run).unwrap();
    let claim = |name: &str, mtime| {
        let src = fx.task(name, &body(name), mtime);
        let dest = run.join(format!("{name}.md"));
        fs::rename(src, &dest).unwrap();
        dest
    };
    let holder = claim("holder", 1_000);
    let other = claim("other", 2_000);
    fs::write(fx.root().join("script/hold"), "").unwrap();
    Tree {
        fx,
        cfg,
        holder,
        other,
    }
}

impl Tree {
    /// Waits until the holder's agent call has started, inside the lock.
    fn wait_entered(&self) {
        let entered = self.fx.root().join("script/entered");
        let t0 = Instant::now();
        while !entered.exists() {
            assert!(
                t0.elapsed() < Duration::from_secs(30),
                "the holder never reached its agent call"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(self.fx.tasks().join(".locks/demo.lock").exists());
    }

    fn release(&self) {
        fs::remove_file(self.fx.root().join("script/hold")).unwrap();
    }

    /// The deferred task's state, as both implementations leave it.
    fn assert_other_deferred(&self) {
        let tasks = self.fx.tasks();
        assert_eq!(
            fs::read_to_string(tasks.join("inbox/other.md")).unwrap(),
            body("other"),
            "back in inbox/, retries untouched"
        );
        assert!(!tasks.join("run/other.md").exists());
        assert!(!tasks.join("run/other.state").exists());
        let log = fs::read_to_string(tasks.join("DONE.md")).unwrap();
        assert!(
            log.contains(
                " - other\n\n**Runner:** alpha\n**Status:** DEFERRED (project 'demo' busy — lock wait timed out, not counted as retry)\n\n"
            ),
            "{log}"
        );
        // The holder's call is still at the gate, so it is not recorded yet;
        // `assert_holder_done` then counts its two calls and nothing else.
        assert!(
            self.fx.calls().is_empty(),
            "the deferred run called the agent"
        );
    }

    /// The holder finished normally once released.
    fn assert_holder_done(&self) {
        let done = self.fx.tasks().join("done");
        let archived: Vec<String> = fs::read_dir(&done)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|f| f.ends_with("_holder.task.md"))
            .collect();
        assert_eq!(archived.len(), 1, "holder archived once: {archived:?}");
        assert!(!self.fx.tasks().join("run/holder.state").exists());
        assert_eq!(self.fx.calls().len(), 2, "holder: work and grading");
    }
}

fn spawn_retrying(cmd: &mut Command) -> Child {
    const ETXTBSY: i32 = 26;
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) && tries < 50 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            r => return r.expect("spawn ai-task"),
        }
    }
}

/// `run::run` on `task` at the fixed instant, with the configured wait.
fn rust_run(fx: &Fixture, cfg: &str, task: &Path) -> RunOutcome {
    let ctx = support::eval::ctx(fx, cfg);
    let notifier = LogNotifier::default();
    let proposals = Proposals::default();
    let deps = RunDeps {
        notifier: &notifier as &dyn Notifier,
        proposals: &proposals,
        grader: &ai_core::run::grader::InProcess,
        now: &fixed_now,
        local_time: &support::utc_local,
        project_lock_wait: None,
        checkpoint: &|| {},
    };
    let args = RunArgs {
        task_file: task,
        runner_flag: None,
    };
    run(&ctx, &args, &deps, &mut Vec::new(), &mut Vec::new())
}

#[test]
fn interop_project_lock_defers() {
    bashref_test!();

    // bash holds the lock; Rust waits 1 s and defers.
    let t = setup();
    let holder = t.holder.to_string_lossy().into_owned();
    let bash = spawn_retrying(
        t.fx.command("ai-task", &["--run", &holder], &[])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    t.wait_entered();
    let t0 = Instant::now();
    let (side, outcome, proposals) =
        rust_side(&t.fx, &t.cfg, &t.other, None, Some(Duration::from_secs(1)));
    let waited = t0.elapsed();
    t.assert_other_deferred();
    t.release();
    let out = bash.wait_with_output().expect("wait for bash");
    assert_eq!(outcome, RunOutcome::Deferred(Deferral::ProjectBusy));
    assert_eq!(side.status, 0);
    assert!(waited >= Duration::from_secs(1), "waited {waited:?}");
    assert!(side.notifications.is_empty());
    assert!(proposals.is_empty());
    assert_eq!(
        out.status.code(),
        Some(0),
        "bash: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    t.assert_holder_done();

    // Rust holds the lock; bash with project_lock_wait_min=0 defers.
    let t = setup();
    std::thread::scope(|s| {
        let rust = s.spawn(|| rust_run(&t.fx, &t.cfg, &t.holder));
        t.wait_entered();
        let other = t.other.to_string_lossy().into_owned();
        let bash = t.fx.bash(&["--run", &other], &[]);
        t.assert_other_deferred();
        t.release();
        let outcome = rust.join().expect("rust run");
        assert_eq!(bash.status, 0, "bash: {}", bash.stderr);
        assert!(bash.notifications.is_empty(), "{:?}", bash.notifications);
        assert_eq!(
            outcome,
            RunOutcome::Completed {
                grade_only: false,
                agent_status: 0
            }
        );
    });
    t.assert_holder_done();
}
