//! Bash `ai-brief --run` vs Rust `brief::decompose::decompose` on twin
//! fixtures: stdout, stderr, exit status, notifications, the stub's calls
//! (prompt, args, runner, env), every file under `tasks/` and every
//! directory, all masked (`<TREE>`, `<TS>`).

use super::launcher::{FIXED_EPOCH, Fixture, output_retrying};
use super::run::{LogNotifier, fixed_now};
use ai_core::brief::decompose::{BriefDeps, DecomposeArgs, DecomposeOutcome, decompose, exit_code};
use chrono::NaiveDateTime;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The decomposing runner of every case: the `script.sh` provider.
pub const RUNNER: &str = "fake";
/// `test_brief_criteria.py`'s config.
pub const CONFIG: &str = "default_runner=fake\nbrief_timeout_min=1\n";
/// `test_brief_criteria.py`'s brief.
pub const BRIEF: &str = "## Project\ndemo\n## Tasks\nWrite a report.\n";
/// `test_brief_criteria.py`'s task name.
pub const NAME: &str = "2026-09-20_report.md";

/// `test_brief_criteria.py`'s `draft`: one task block named `name`.
pub fn draft_named(criterion: &str, name: &str) -> String {
    format!(
        "===TASK_FILE_BEGIN: {name}===\n## Project\ndemo\n## Tasks\n1. Write report.md.\n## Acceptance Criteria\n{criterion}\n===TASK_FILE_END===\n"
    )
}

pub fn draft(criterion: &str) -> String {
    draft_named(criterion, NAME)
}

/// A criterion the validator rejects.
pub const BAD: &str = "- `git diff | wc -l` returns 0";

pub type Response = (i32, Option<&'static str>, String);

/// One case: the same setup builds the bash and the Rust fixture.
pub struct Case {
    /// Config lines (after `stub_dir`).
    pub config: &'static str,
    pub brief: &'static str,
    /// Where the brief is, under `tasks/`.
    pub brief_at: &'static str,
    /// Run on this path under `tasks/` instead of the brief.
    pub path: Option<&'static str>,
    pub runner_flag: Option<&'static str>,
    /// Responses `(rc, stderr, text)` for calls 1, 2, …
    pub responses: Vec<Response>,
    /// Other runners installed as do-nothing providers.
    pub providers: &'static [&'static str],
    pub prepare: fn(&Fixture),
}

pub fn case(responses: Vec<Response>) -> Case {
    Case {
        config: CONFIG,
        brief: BRIEF,
        brief_at: "run/example.md",
        path: None,
        runner_flag: None,
        responses,
        providers: &[],
        prepare: |_| {},
    }
}

pub fn ok(text: String) -> Response {
    (0, None, text)
}

/// A fixture for `c`, with `tasks/inbox` removed (so "inbox does not exist"
/// means something). Returns the fixture, the config text and the path to
/// run on.
pub fn setup(c: &Case) -> (Fixture, String, PathBuf) {
    let fx = Fixture::new();
    std::fs::remove_dir(fx.tasks().join("inbox")).expect("remove inbox");
    let cfg = fx.config(c.config);
    fx.script_provider(RUNNER);
    for p in c.providers {
        fx.provider(p);
    }
    for (n, (rc, err, text)) in c.responses.iter().enumerate() {
        fx.respond(n + 1, *rc, *err, text);
    }
    let brief = fx.tasks().join(c.brief_at);
    std::fs::create_dir_all(brief.parent().unwrap()).unwrap();
    std::fs::write(&brief, c.brief).unwrap();
    (c.prepare)(&fx);
    let path = match c.path {
        Some(p) => fx.tasks().join(p),
        None => brief,
    };
    (fx, cfg, path)
}

/// One `ai_run` call, masked, with the environment it saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub prompt: String,
    /// Model, workdir, timeout.
    pub args: Vec<String>,
    pub runner: String,
    /// `calls/N.env`.
    pub env: String,
}

/// One side of a comparison, masked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
    pub notifications: Vec<String>,
    pub calls: Vec<Call>,
    /// Every file under `tasks/`: relative path to (lossy) content.
    pub tree: BTreeMap<String, String>,
    /// Every directory under `tasks/`, relative.
    pub dirs: Vec<String>,
}

/// Masks the slug of `dependency cycle involving '<slug>'`: bash walks its
/// hash order, Rust the manifest order (a recorded departure).
pub fn mask_cycle(s: &str) -> String {
    const HEAD: &str = "dependency cycle involving '";
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(HEAD) {
        out.push_str(&rest[..i + HEAD.len()]);
        rest = &rest[i + HEAD.len()..];
        match rest.find('\'') {
            Some(j) => {
                out.push_str("<SLUG>");
                rest = &rest[j..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

fn m(fx: &Fixture, s: &str) -> String {
    mask_cycle(&super::mask(s, fx.root()))
}

pub fn calls(fx: &Fixture) -> Vec<Call> {
    let dir = fx.root().join("script/calls");
    fx.calls()
        .into_iter()
        .enumerate()
        .map(|(i, c)| Call {
            prompt: m(fx, &String::from_utf8_lossy(&c.prompt)),
            args: c.args.iter().map(|a| m(fx, a)).collect(),
            runner: c.runner,
            env: std::fs::read_to_string(dir.join(format!("{}.env", i + 1))).unwrap_or_default(),
        })
        .collect()
}

/// A relative path as a key: the text when it is UTF-8, else its bytes
/// escaped (`caf\xe9`), so a raw name and its lossy rendering differ.
fn key(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    match p.to_str() {
        Some(s) => s.to_owned(),
        None => p.as_os_str().as_bytes().escape_ascii().to_string(),
    }
}

fn dirs(fx: &Fixture) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).expect("read dir").flatten() {
            let p = e.path();
            if e.file_type().expect("file type").is_dir() {
                out.push(key(p.strip_prefix(base).unwrap()));
                walk(base, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(fx.tasks(), fx.tasks(), &mut out);
    out.sort();
    out
}

/// Every file under `tasks/`, masked: like `Fixture::snapshot`, but a file
/// the test made unreadable reads as `<unreadable>` instead of panicking.
fn tree(fx: &Fixture) -> BTreeMap<String, String> {
    fn walk(fx: &Fixture, dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).expect("read dir").flatten() {
            let p = e.path();
            let kind = e.file_type().expect("file type");
            if kind.is_dir() {
                walk(fx, &p, out);
            } else if kind.is_file() {
                let rel = key(p.strip_prefix(fx.tasks()).unwrap());
                let key = super::mask(&rel, fx.root());
                let value = match std::fs::read(&p) {
                    Ok(b) => mask_cycle(&super::mask(&String::from_utf8_lossy(&b), fx.root())),
                    Err(_) => "<unreadable>".to_owned(),
                };
                assert!(
                    out.insert(key.clone(), value).is_none(),
                    "key collision {key}"
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(fx, fx.tasks(), &mut out);
    out
}

/// bash `ai-brief --run <path> [--runner <flag>]`.
pub fn bash_side(fx: &Fixture, path: &Path, runner_flag: Option<&str>) -> Side {
    bash_side_env(fx, path, runner_flag, &[])
}

/// [`bash_side`] with `env` added to the fixture environment.
pub fn bash_side_env(
    fx: &Fixture,
    path: &Path,
    runner_flag: Option<&str>,
    env: &[(&str, &str)],
) -> Side {
    // The path as its bytes: a name that is not UTF-8 reaches bash intact.
    let mut cmd = fx.command("ai-brief", &["--run"], env);
    cmd.arg(path);
    if let Some(r) = runner_flag {
        cmd.args(["--runner", r]);
    }
    let log = fx.root().join("notify.txt");
    let _ = std::fs::remove_file(&log);
    let out = output_retrying(&mut cmd);
    Side {
        stdout: m(fx, &String::from_utf8_lossy(&out.stdout)),
        stderr: m(fx, &String::from_utf8_lossy(&out.stderr)),
        status: out.status.code().unwrap_or(-1),
        notifications: std::fs::read(&log)
            .map(|b| {
                String::from_utf8_lossy(&b)
                    .lines()
                    .map(|l| m(fx, l))
                    .collect()
            })
            .unwrap_or_default(),
        calls: calls(fx),
        tree: tree(fx),
        dirs: dirs(fx),
    }
}

/// The instant of the bash `date` shim, as the Rust clock.
pub fn fixed_clock() -> (SystemTime, NaiveDateTime) {
    (
        UNIX_EPOCH + Duration::from_secs(FIXED_EPOCH as u64),
        fixed_now(),
    )
}

/// `decompose` on the same arguments, with clock `now`.
pub fn rust_side_at(
    fx: &Fixture,
    cfg: &str,
    path: &Path,
    runner_flag: Option<&str>,
    now: &dyn Fn() -> (SystemTime, NaiveDateTime),
) -> (Side, DecomposeOutcome) {
    let ctx = super::eval::ctx(fx, cfg);
    let notifier = LogNotifier::default();
    let deps = BriefDeps {
        notifier: &notifier,
        now,
        local_time: &super::utc_local,
    };
    let args = DecomposeArgs {
        brief_file: path,
        brief_display: None,
        runner_flag,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let outcome = decompose(&ctx, &args, &deps, &mut out, &mut err);
    let side = Side {
        stdout: m(fx, &String::from_utf8_lossy(&out)),
        stderr: m(fx, &String::from_utf8_lossy(&err)),
        status: i32::from(exit_code(&outcome)),
        notifications: notifier.0.take().iter().map(|n| m(fx, n)).collect(),
        calls: calls(fx),
        tree: tree(fx),
        dirs: dirs(fx),
    };
    (side, outcome)
}

pub fn rust_side(
    fx: &Fixture,
    cfg: &str,
    path: &Path,
    runner_flag: Option<&str>,
) -> (Side, DecomposeOutcome) {
    rust_side_at(fx, cfg, path, runner_flag, &fixed_clock)
}

/// `assert_rejected` of `test_brief_criteria.py`, on a side.
pub fn assert_rejected(side: &Side) {
    assert_ne!(side.status, 0, "{side:#?}");
    assert!(side.tree.contains_key("briefs/example.md"), "{side:#?}");
    assert!(
        !side
            .tree
            .keys()
            .any(|k| k.starts_with("backlog-for-review/") && k.ends_with(".md")),
        "{side:#?}"
    );
    assert!(
        side.tree
            .keys()
            .any(|k| k.starts_with("run/") && k.ends_with(".raw")),
        "{side:#?}"
    );
    assert_inbox_absent(side);
}

pub fn assert_inbox_absent(side: &Side) {
    assert!(!side.dirs.iter().any(|d| d == "inbox"), "{:?}", side.dirs);
    assert!(!side.tree.keys().any(|k| k.starts_with("inbox")));
}

/// The `.raw` file's content (the single one under `run/`).
pub fn raw(side: &Side) -> &str {
    let mut raws = side
        .tree
        .iter()
        .filter(|(k, _)| k.starts_with("run/") && k.ends_with(".raw"));
    let (_, v) = raws.next().expect("a .raw file");
    assert!(raws.next().is_none());
    v
}
