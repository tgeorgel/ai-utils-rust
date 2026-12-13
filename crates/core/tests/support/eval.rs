//! Bash `ai-eval` vs Rust `eval::evaluate` on twin fixtures.
//!
//! A case builds one fixture per side from the same config and task
//! template: `@ROOT@` becomes each fixture's own root, so commands that
//! write files write inside their own fixture, and both sides compare equal
//! once roots are masked `<TREE>`.

use super::launcher::Fixture;
use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::eval::{EvalArgs, WorktreeInputs, evaluate};
use ai_core::tree::Tree;
use std::path::{Path, PathBuf};

pub const RESULT: &str = "## Summary\ndone\n";

/// One `ai_run` call of the `script.sh` provider, masked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub prompt: String,
    /// Model, workdir, timeout.
    pub args: Vec<String>,
    /// The provider that made the call.
    pub runner: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub code: i32,
    /// OUTPUT_FILE's content, masked; `None` when it was never written.
    pub report: Option<String>,
    pub stderr: String,
    /// The grader calls the stub recorded: the prompt goldens.
    pub calls: Vec<Call>,
}

/// What a case passes to `ai-eval` besides the two files.
#[derive(Default, Clone, Copy)]
pub struct Inv<'a> {
    /// `--runner`.
    pub runner_flag: Option<&'a str>,
    /// `$AI_RUNNER`.
    pub ai_runner: Option<&'a str>,
    /// `--model`.
    pub model_flag: Option<&'a str>,
    /// `$AI_WORKTREE` / `$AI_MAIN_WORKDIR` (bash side).
    pub worktree: Option<&'a WorktreeInputs>,
}

pub struct Case<'a> {
    pub config: &'a str,
    pub task: &'a str,
    pub result: &'a str,
    pub inv: Inv<'a>,
    /// Runs on each fixture before `ai-eval` (providers, responses, files).
    pub prepare: &'a dyn Fn(&Fixture),
}

impl<'a> Case<'a> {
    pub fn new(config: &'a str, task: &'a str) -> Case<'a> {
        Case {
            config,
            task,
            result: RESULT,
            inv: Inv::default(),
            prepare: &|_| {},
        }
    }
}

pub struct Setup {
    pub fx: Fixture,
    pub cfg: String,
    pub task: PathBuf,
    pub result: PathBuf,
    pub out: PathBuf,
}

pub fn setup(case: &Case) -> Setup {
    let fx = Fixture::new();
    let cfg = fx.config(case.config);
    let body = case.task.replace("@ROOT@", &fx.root().to_string_lossy());
    let task = fx.task("t", &body, 1_000);
    let result = fx.root().join("result.md");
    std::fs::write(&result, case.result).unwrap();
    let out = fx.root().join("out.md");
    (case.prepare)(&fx);
    Setup {
        fx,
        cfg,
        task,
        result,
        out,
    }
}

pub fn read_report(out: &Path, root: &Path) -> Option<String> {
    std::fs::read_to_string(out)
        .ok()
        .map(|s| super::mask(&s, root))
}

pub fn calls(fx: &Fixture) -> Vec<Call> {
    fx.calls()
        .into_iter()
        .map(|c| Call {
            prompt: super::mask(&String::from_utf8_lossy(&c.prompt), fx.root()),
            args: c.args.iter().map(|a| super::mask(a, fx.root())).collect(),
            runner: c.runner,
        })
        .collect()
}

pub fn ctx(fx: &Fixture, cfg: &str) -> Ctx {
    let home = fx.root().to_path_buf();
    Ctx {
        tree: Tree::new(fx.tasks()),
        cfg: Config::parse(cfg, &home),
        providers_dir: Some(fx.root().join("app/providers")),
        cli_path: None,
        home,
    }
}

/// Bash `ai-eval` on `s`, with the invocation's flags and environment.
pub fn bash_on(s: &Setup, inv: &Inv) -> Outcome {
    bash_on_env(s, inv, &[])
}

/// The variables bash's `ai-eval` sees for `inv`'s worktree: what
/// `ai-task`'s `export` would give it (`AI_CONTAINER_PATH` only when set).
pub fn worktree_env(inv: &Inv) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if let Some(w) = inv.worktree {
        env.push((
            "AI_WORKTREE".to_owned(),
            w.worktree.to_string_lossy().into_owned(),
        ));
        env.push((
            "AI_MAIN_WORKDIR".to_owned(),
            w.main_workdir.to_string_lossy().into_owned(),
        ));
        if !w.container_path.is_empty() {
            env.push(("AI_CONTAINER_PATH".to_owned(), w.container_path.clone()));
        }
    }
    env
}

/// [`bash_on`] with `extra` added to bash's environment.
pub fn bash_on_env(s: &Setup, inv: &Inv, extra: &[(&str, &str)]) -> Outcome {
    let mut args: Vec<String> = Vec::new();
    // The `=` form, so an empty value reaches bash (`--runner ""` is a
    // usage error there).
    if let Some(r) = inv.runner_flag {
        args.push(format!("--runner={r}"));
    }
    if let Some(m) = inv.model_flag {
        args.push(format!("--model={m}"));
    }
    for p in [&s.task, &s.result, &s.out] {
        args.push(p.to_string_lossy().into_owned());
    }
    let mut env: Vec<(String, String)> = Vec::new();
    if let Some(r) = inv.ai_runner {
        env.push(("AI_RUNNER".to_owned(), r.into()));
    }
    env.extend(worktree_env(inv));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    env.extend_from_slice(extra);
    let run = s.fx.eval(&args, &env);
    Outcome {
        code: run.status,
        report: read_report(&s.out, s.fx.root()),
        stderr: super::mask(&run.stderr, s.fx.root()),
        calls: calls(&s.fx),
    }
}

/// Rust `evaluate` on `s`. The worktree variables bash's side exports
/// are passed as the caller's `env`, as `ai-task` passes them.
pub fn rust_on(s: &Setup, inv: &Inv) -> Outcome {
    let env = worktree_env(inv);
    let args = EvalArgs {
        task_file: &s.task,
        result_file: &s.result,
        runner_flag: inv.runner_flag,
        ai_runner: inv.ai_runner,
        model_flag: inv.model_flag,
        worktree: inv.worktree,
        env: &env,
        now: &std::time::SystemTime::now,
        local_time: &super::utc_local,
        checkpoint: &|| {},
    };
    let mut err = Vec::new();
    let ev = evaluate(&ctx(&s.fx, &s.cfg), &args, &mut err);
    Outcome {
        code: i32::from(ev.code.code()),
        report: ev.report.map(|r| super::mask(&r, s.fx.root())),
        stderr: super::mask(&String::from_utf8_lossy(&err), s.fx.root()),
        calls: calls(&s.fx),
    }
}

pub fn run_bash(case: &Case) -> (Fixture, Outcome) {
    let s = setup(case);
    let o = bash_on(&s, &case.inv);
    (s.fx, o)
}

pub fn run_rust(case: &Case) -> (Fixture, Outcome) {
    let s = setup(case);
    let o = rust_on(&s, &case.inv);
    (s.fx, o)
}
