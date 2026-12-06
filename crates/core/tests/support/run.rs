//! Bash `ai-task --run` vs Rust `run::run` on twin fixtures: what each side
//! printed, its exit status, the tree afterwards, the stub's recorded calls
//! and the notifications, all masked (`<TREE>`, `<TS>`).

use super::eval::{Call, calls, ctx};
use super::launcher::{FIXED_EPOCH, Fixture};
use ai_core::notify::Notifier;
use ai_core::run::{ProposalLauncher, RunArgs, RunDeps, RunOutcome, exit_code, run};
use chrono::{DateTime, NaiveDateTime};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

/// The instant of the bash `date` shim, as the Rust clock.
pub fn fixed_now() -> NaiveDateTime {
    DateTime::from_timestamp(FIXED_EPOCH, 0)
        .expect("fixed epoch")
        .naive_utc()
}

/// Records notifications the way the bash stub logs them (`$*`).
#[derive(Default)]
pub struct LogNotifier(pub RefCell<Vec<String>>);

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

/// Records every proposal launch.
#[derive(Default)]
pub struct Proposals(pub RefCell<Vec<String>>);

impl ProposalLauncher for Proposals {
    fn launch(&self, task_name: &str) {
        self.0.borrow_mut().push(task_name.to_owned());
    }
}

/// One side of a comparison, masked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
    /// Every file under `tasks/`, relative path to (lossy) content, both
    /// masked.
    pub tree: BTreeMap<String, String>,
    pub calls: Vec<Call>,
    pub notifications: Vec<String>,
}

fn tree(fx: &Fixture) -> BTreeMap<String, String> {
    fx.snapshot()
        .into_iter()
        .map(|(k, v)| {
            (
                super::mask(&k, fx.root()),
                String::from_utf8_lossy(&v).into_owned(),
            )
        })
        .collect()
}

/// bash `ai-task --run <task> [--runner <flag>]`.
pub fn bash_side(fx: &Fixture, task: &Path, runner_flag: Option<&str>) -> Side {
    let mut args = vec!["--run".to_owned(), task.to_string_lossy().into_owned()];
    if let Some(r) = runner_flag {
        args.push(format!("--runner={r}"));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = fx.mask_run(&fx.bash(&args, &[]));
    Side {
        stdout: out.stdout,
        stderr: out.stderr,
        status: out.status,
        tree: tree(fx),
        calls: calls(fx),
        notifications: out.notifications,
    }
}

/// `run::run` on the same arguments, at the fixed instant.
pub fn rust_side(
    fx: &Fixture,
    cfg: &str,
    task: &Path,
    runner_flag: Option<&str>,
    project_lock_wait: Option<Duration>,
) -> (Side, RunOutcome, Vec<String>) {
    let ctx = ctx(fx, cfg);
    let notifier = LogNotifier::default();
    let proposals = Proposals::default();
    let deps = RunDeps {
        notifier: &notifier,
        proposals: &proposals,
        now: &fixed_now,
        project_lock_wait,
    };
    let args = RunArgs {
        task_file: task,
        runner_flag,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let outcome = run(&ctx, &args, &deps, &mut out, &mut err);
    let m = |b: &[u8]| super::mask(&String::from_utf8_lossy(b), fx.root());
    let side = Side {
        stdout: m(&out),
        stderr: m(&err),
        status: i32::from(exit_code(&outcome)),
        tree: tree(fx),
        calls: calls(fx),
        notifications: notifier.0.take().iter().map(|n| m(n.as_bytes())).collect(),
    };
    (side, outcome, proposals.0.take())
}
