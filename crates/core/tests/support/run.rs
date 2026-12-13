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
    fn launch(&self, task_name: &str, _env: &[(String, String)]) {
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

/// Masks commit hashes: on every line holding `**Branch:**` or `ai-task:`,
/// each `\b[0-9a-f]{7,40}\b` becomes `<SHA>`. Other lines are untouched, so
/// an epoch or a long number elsewhere survives.
pub fn mask_sha(s: &str) -> String {
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let hex = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
    let mut out = String::with_capacity(s.len());
    for line in s.split_inclusive('\n') {
        if !line.contains("**Branch:**") && !line.contains("ai-task:") {
            out.push_str(line);
            continue;
        }
        let b = line.as_bytes();
        let (mut i, mut copied) = (0, 0);
        while i < b.len() {
            let at_start = i == 0 || !word(b[i - 1]);
            let n = b[i..].iter().take_while(|&&c| hex(c)).count();
            let at_end = b.get(i + n).is_none_or(|&c| !word(c));
            if at_start && (7..=40).contains(&n) && at_end {
                out.push_str(&line[copied..i]);
                out.push_str("<SHA>");
                copied = i + n;
            }
            i += n.max(1);
        }
        out.push_str(&line[copied..]);
    }
    out
}

/// The tree with masked keys. Two files whose paths mask to the same key
/// (two timestamps in one name) would hide one of them: that panics.
pub fn masked_tree(fx: &Fixture) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in fx.snapshot() {
        let key = super::mask(&k, fx.root());
        let value = mask_sha(&String::from_utf8_lossy(&v));
        if out.insert(key.clone(), value).is_some() {
            panic!("masked tree key collision: {key} (from {k})");
        }
    }
    out
}

/// The stub's recorded calls, their prompts `mask_sha`-ed too: the
/// suggester's prompt quotes the result file, `**Branch:**` line included.
pub fn masked_calls(fx: &Fixture) -> Vec<Call> {
    calls(fx)
        .into_iter()
        .map(|c| Call {
            prompt: mask_sha(&c.prompt),
            ..c
        })
        .collect()
}

/// bash `ai-task --run <task> [--runner <flag>]`, once every process it
/// started has exited.
pub fn bash_side(fx: &Fixture, task: &Path, runner_flag: Option<&str>) -> Side {
    bash_side_env(fx, task, runner_flag, &[])
}

/// [`bash_side`] with `env` added to the fixture environment.
pub fn bash_side_env(
    fx: &Fixture,
    task: &Path,
    runner_flag: Option<&str>,
    env: &[(&str, &str)],
) -> Side {
    let mut args = vec!["--run".to_owned(), task.to_string_lossy().into_owned()];
    if let Some(r) = runner_flag {
        args.push(format!("--runner={r}"));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // Waits for detached children too (the `ai-propose` launch).
    let out = fx.mask_run(&fx.bash_waiting(&args, env));
    Side {
        stdout: mask_sha(&out.stdout),
        stderr: mask_sha(&out.stderr),
        status: out.status,
        tree: masked_tree(fx),
        calls: masked_calls(fx),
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
        grader: &ai_core::run::grader::InProcess,
        now: &fixed_now,
        local_time: &super::utc_local,
        project_lock_wait,
        checkpoint: &|| {},
    };
    let args = RunArgs {
        task_file: task,
        runner_flag,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let outcome = run(&ctx, &args, &deps, &mut out, &mut err);
    let m = |b: &[u8]| mask_sha(&super::mask(&String::from_utf8_lossy(b), fx.root()));
    let side = Side {
        stdout: m(&out),
        stderr: m(&err),
        status: i32::from(exit_code(&outcome)),
        tree: masked_tree(fx),
        calls: masked_calls(fx),
        notifications: notifier.0.take().iter().map(|n| m(n.as_bytes())).collect(),
    };
    (side, outcome, proposals.0.take())
}

/// The executor every run case uses.
pub const RUNNER: &str = "alpha";
pub const CONFIG: &str = "default_runner=alpha\nsuggest_enabled=0\n";

/// One run case: the same setup builds the bash and the Rust fixture.
pub struct Case {
    pub config: &'static str,
    pub task: &'static str,
    /// Leave the task in `inbox/` (a direct `--run`).
    pub in_inbox: bool,
    /// Run on this path under `tasks/` instead of the task file.
    pub path: Option<&'static str>,
    /// Responses `(rc, stderr, text)` for calls 1, 2, …
    pub responses: Vec<(i32, Option<&'static str>, &'static str)>,
    /// Project files `(name, body)`.
    pub projects: &'static [(&'static str, &'static str)],
    /// Appended to `script.sh`.
    pub provider: &'static str,
    pub prepare: fn(&Fixture),
}

pub fn case(task: &'static str, responses: Vec<(i32, Option<&'static str>, &'static str)>) -> Case {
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

/// A fixture for `c`: the `script.sh` provider as `RUNNER`, the scripted
/// responses, the project files, and the task in `run/` unless the case
/// says otherwise. Returns the fixture, the config text and the task path.
pub fn setup(c: &Case) -> (Fixture, String, std::path::PathBuf) {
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

/// `## Retries` of the task file wherever it now is, as `c` wrote it.
pub fn assert_retries_unchanged(side: &Side, c: &Case) {
    use ai_core::taskfile::{retries_from_task, section};
    let file = ["inbox", "run", "review"]
        .iter()
        .flat_map(|d| [format!("{d}/t.md"), format!("{d}/t.md/t.md")])
        .find_map(|p| side.tree.get(&p))
        .expect("task file somewhere");
    assert_eq!(section(file, "Retries"), section(c.task, "Retries"));
    assert_eq!(retries_from_task(file), retries_from_task(c.task));
}

/// `c` run with a checkpoint that records, at each call, whether `DONE.md`
/// exists and whether the task is still where the run started: the outcome
/// and those snapshots. Pins where the run checkpoints, call for call.
#[allow(dead_code)]
pub fn checkpoints(c: &Case) -> (RunOutcome, Vec<(bool, bool)>) {
    let (fx, cfg, task) = setup(c);
    let ctx = ctx(&fx, &cfg);
    let notifier = LogNotifier::default();
    let proposals = Proposals::default();
    let seen = RefCell::new(Vec::new());
    let checkpoint = || {
        seen.borrow_mut()
            .push((fx.tasks().join("DONE.md").exists(), task.exists()));
    };
    let deps = RunDeps {
        notifier: &notifier,
        proposals: &proposals,
        grader: &ai_core::run::grader::InProcess,
        now: &fixed_now,
        local_time: &super::utc_local,
        project_lock_wait: None,
        checkpoint: &checkpoint,
    };
    let args = RunArgs {
        task_file: &task,
        runner_flag: None,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let o = run(&ctx, &args, &deps, &mut out, &mut err);
    (o, seen.take())
}

/// `n` snapshots taken before the run wrote anything, then `rest`.
#[allow(dead_code)]
pub fn before_then(n: usize, rest: &[(bool, bool)]) -> Vec<(bool, bool)> {
    let mut v = vec![(false, true); n];
    v.extend_from_slice(rest);
    v
}
