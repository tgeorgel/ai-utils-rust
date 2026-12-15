//! The production run impls: the tmux and setsid spawners, the grader that
//! execs `ai-eval`, the proposal launcher, and the lookups bash does by path.
//!
//! Every test takes [`setup`] first: it puts a stub `tmux` first on this
//! process's `PATH` (once, before any test spawns anything), and runs the
//! tests one at a time, so no script is being written while another thread
//! forks (ETXTBSY on Linux).

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use ai_app::legacy::{LegacyEnv, local_time};
use ai_app::run::{
    ExecGrader, ExecProposalLauncher, NoProposals, NoSessions, SetsidBriefSpawner, SetsidSpawner,
    TmuxBriefSpawner, TmuxSpawner,
};
use ai_core::brief::launch::{BriefLaunch, BriefSpawner};
use ai_core::ctx::Ctx;
use ai_core::eval::{EvalArgs, EvalCode, WorktreeInputs};
use ai_core::picker::Sessions;
use ai_core::run::ProposalLauncher;
use ai_core::run::grader::Grader;
use ai_core::sweep::{Claimed, Spawner};
use ai_core::tree::Tree;

static SERIAL: Mutex<()> = Mutex::new(());
static STUBS: OnceLock<tempfile::TempDir> = OnceLock::new();

/// The directory the stub `tmux` writes one capture per session to.
fn captures() -> PathBuf {
    STUBS
        .get()
        .expect("setup() not called")
        .path()
        .join("captures")
}

fn setup() -> MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    STUBS.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(d.path().join("captures")).unwrap();
        // argv NUL-separated, to captures/<session> ($4 of
        // `new-session -d -s <session> …`); a session `fail-*` fails.
        executable(
            &bin.join("tmux"),
            &format!(
                "#!/bin/sh\ncase \"$4\" in fail-*) exit 1;; esac\nprintf '%s\\0' \"$@\" > '{}/'\"$4\"\n",
                d.path().join("captures").display()
            ),
        );
        let mut path = OsString::from(&bin);
        if let Some(p) = std::env::var_os("PATH") {
            path.push(":");
            path.push(p);
        }
        // SAFETY: under SERIAL and inside the OnceLock initialiser, before
        // any test of this binary goes on: nothing reads the environment
        // concurrently.
        unsafe { std::env::set_var("PATH", &path) };
        d
    });
    let which = Command::new("sh")
        .args(["-c", "command -v tmux"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&which.stdout)
            .starts_with(&*STUBS.get().unwrap().path().to_string_lossy()),
        "the stub tmux is not first on PATH: {which:?}"
    );
    guard
}

fn executable(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn plain(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
}

/// Waits up to 10 s for `path`, which the stubs write by `mv`.
fn wait_for(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    fs::read_to_string(path).unwrap()
}

fn captured(session: &str) -> Vec<Vec<u8>> {
    let bytes = fs::read(captures().join(session)).unwrap();
    let mut args: Vec<Vec<u8>> = bytes.split(|b| *b == 0).map(<[u8]>::to_vec).collect();
    assert_eq!(args.pop(), Some(Vec::new()), "trailing NUL");
    args
}

fn legacy_env(script_dir: &Path, home: &Path, tasks: Option<&Path>) -> LegacyEnv {
    let (s, h) = (script_dir.to_owned(), home.to_owned());
    let t = tasks.map(Path::to_owned);
    LegacyEnv::from_vars(
        &move |k| match k {
            "AI_SCRIPT_DIR" => Some(s.clone().into()),
            "HOME" => Some(h.clone().into()),
            "TASKS_DIR" => t.clone().map(Into::into),
            _ => None,
        },
        "ai-task",
    )
    .unwrap()
}

fn our_pgid() -> String {
    rustix::process::getpgrp().as_raw_nonzero().to_string()
}

fn claimed(file: &Path, runner: &str, session: &str) -> Claimed {
    Claimed {
        task_file: file.to_owned(),
        runner: runner.to_owned(),
        session: session.to_owned(),
    }
}

#[test]
fn tmux_line_is_bashs() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("tree/run/first.md");
    let spawner = TmuxSpawner {
        self_bin: d.path().join("bin/ai-task"),
        tasks_dir: d.path().join("tree").into_os_string(),
    };
    spawner
        .spawn(&claimed(&file, "beta", "ai-beta-first"))
        .unwrap();
    let args = captured("ai-beta-first");
    let head: Vec<&[u8]> = args[..6].iter().map(Vec::as_slice).collect();
    assert_eq!(
        head,
        [
            &b"new-session"[..],
            b"-d",
            b"-s",
            b"ai-beta-first",
            b"bash",
            b"-lc"
        ]
    );
    assert_eq!(args.len(), 7, "{args:?}");
    let line = String::from_utf8(args[6].clone()).unwrap();
    assert_eq!(
        line,
        format!(
            "TASKS_DIR={} {} --run {} --runner beta",
            d.path().join("tree").display(),
            d.path().join("bin/ai-task").display(),
            file.display()
        ),
        "a scratch path of safe characters stays bare"
    );

    spawner
        .spawn(&claimed(&file, "a b", "ai-a-b-first"))
        .unwrap();
    let line = String::from_utf8(captured("ai-a-b-first")[6].clone()).unwrap();
    assert!(line.contains("TASKS_DIR="), "{line}");
    assert!(line.contains("--run "), "{line}");
    assert!(line.ends_with(" --runner 'a b'"), "{line}");
}

#[test]
fn tmux_spawn_fails_on_tmux_status() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    // The stub exits 1 for a `fail-*` session: tmux's non-zero status is
    // the spawn's error.
    let spawner = TmuxSpawner {
        self_bin: d.path().join("ai-task"),
        tasks_dir: d.path().as_os_str().to_owned(),
    };
    let e = spawner
        .spawn(&claimed(&d.path().join("x.md"), "beta", "fail-x"))
        .unwrap_err();
    assert!(e.to_string().contains("tmux"), "{e}");
}

#[test]
fn tmux_line_round_trips_through_bash() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let tree = d.path().join("tree it's $HOME");
    fs::create_dir_all(tree.join("run")).unwrap();
    let file = tree.join("run/my task.md");
    let rec = d.path().join("rec");
    let self_bin = d.path().join("bin dir/ai-task");
    fs::create_dir_all(self_bin.parent().unwrap()).unwrap();
    executable(
        &self_bin,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$TASKS_DIR\" \"$@\" > '{0}.tmp'; mv '{0}.tmp' '{0}'\n",
            rec.display()
        ),
    );
    let spawner = TmuxSpawner {
        self_bin: self_bin.clone(),
        tasks_dir: tree.clone().into_os_string(),
    };
    spawner
        .spawn(&claimed(&file, "beta", "ai-beta-round-trip"))
        .unwrap();
    let line = captured("ai-beta-round-trip").pop().unwrap();
    let scratch_home = d.path().join("home");
    fs::create_dir_all(&scratch_home).unwrap();
    let status = Command::new("bash")
        .arg("-lc")
        .arg(std::ffi::OsStr::from_bytes(&line))
        .env_clear()
        .env("HOME", &scratch_home)
        .env("PATH", "/usr/bin:/bin")
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        wait_for(&rec),
        format!(
            "{}\n--run\n{}\n--runner\nbeta\n",
            tree.display(),
            file.display()
        )
    );
}

#[test]
fn self_bin_prefers_home_bin() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let (script, home) = (d.path().join("s"), d.path().join("h"));
    fs::create_dir_all(&script).unwrap();
    fs::create_dir_all(home.join("bin")).unwrap();
    let env = legacy_env(&script, &home, None);

    // Neither exists: the script directory's, as bash falls back.
    assert_eq!(env.self_bin("ai-task"), script.join("ai-task"));
    assert_eq!(env.eval_bin(), script.join("ai-eval"));

    plain(&home.join("bin/ai-task"), "#!/bin/sh\n");
    plain(&home.join("bin/ai-eval"), "#!/bin/sh\n");
    assert_eq!(
        env.self_bin("ai-task"),
        script.join("ai-task"),
        "not executable"
    );
    assert_eq!(env.eval_bin(), script.join("ai-eval"), "not executable");

    executable(&home.join("bin/ai-task"), "#!/bin/sh\n");
    executable(&home.join("bin/ai-eval"), "#!/bin/sh\n");
    executable(&home.join("bin/ai-propose"), "#!/bin/sh\n");
    assert_eq!(env.self_bin("ai-task"), home.join("bin/ai-task"));
    assert_eq!(env.eval_bin(), home.join("bin/ai-eval"));
    // ai-propose: the script directory's only, as bash.
    assert_eq!(env.propose_bin(), script.join("ai-propose"));
}

#[test]
fn tasks_dir_as_typed() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let (script, home) = (d.path().join("s"), d.path().join("h"));
    fs::create_dir_all(&script).unwrap();
    // Verbatim when set: a relative path stays relative.
    let typed = legacy_env(&script, &home, Some(Path::new("rel/../tree")));
    assert_eq!(
        typed.tasks_dir_as_typed(&typed.ctx().cfg),
        OsString::from("rel/../tree")
    );
    // Empty is unset: the config's, else <home>/tasks.
    let empty = legacy_env(&script, &home, Some(Path::new("")));
    assert_eq!(
        empty.tasks_dir_as_typed(&empty.ctx().cfg),
        home.join("tasks").into_os_string()
    );
    fs::write(script.join("config"), "tasks_dir=/elsewhere/t\n").unwrap();
    let unset = legacy_env(&script, &home, None);
    assert_eq!(
        unset.tasks_dir_as_typed(&unset.ctx().cfg),
        OsString::from("/elsewhere/t")
    );
}

struct GradeFx {
    _d: tempfile::TempDir,
    ctx: Ctx,
    task: PathBuf,
    result: PathBuf,
    dir: PathBuf,
}

fn grade_fx() -> GradeFx {
    let d = tempfile::tempdir().unwrap();
    let (script, home) = (d.path().join("s"), d.path().join("h"));
    fs::create_dir_all(&script).unwrap();
    fs::create_dir_all(&home).unwrap();
    let ctx = legacy_env(&script, &home, Some(&d.path().join("tree"))).ctx();
    let task = d.path().join("t.md");
    let result = d.path().join("r.md");
    fs::write(&task, "# t\n").unwrap();
    fs::write(&result, "R\n").unwrap();
    fs::create_dir_all(d.path().join("tmp")).unwrap();
    let dir = d.path().to_owned();
    GradeFx {
        _d: d,
        ctx,
        task,
        result,
        dir,
    }
}

/// The evaluation, and how many times the grader called the checkpoint.
fn grade(fx: &GradeFx, bin: &Path, err: &mut Vec<u8>) -> (ai_core::eval::Evaluation, u32) {
    let wt = WorktreeInputs {
        worktree: fx.dir.join("wt"),
        main_workdir: fx.dir.join("main"),
        container_path: String::new(),
    };
    let env = vec![("AI_EXTRA".to_owned(), "x y".to_owned())];
    let checkpoints = std::cell::Cell::new(0);
    let ev = ExecGrader {
        bin: bin.to_owned(),
        tmp_dir: fx.dir.join("tmp"),
    }
    .grade(
        &fx.ctx,
        &EvalArgs {
            task_file: &fx.task,
            result_file: &fx.result,
            runner_flag: Some("gamma"),
            ai_runner: Some("beta"),
            model_flag: None,
            worktree: Some(&wt),
            env: &env,
            now: &SystemTime::now,
            local_time: &local_time,
            checkpoint: &|| checkpoints.set(checkpoints.get() + 1),
        },
        err,
    );
    (ev, checkpoints.get())
}

#[test]
fn exec_grader_status_table() {
    let _g = setup();
    let fx = grade_fx();
    let table = [
        ("exit 0", EvalCode::Pass),
        ("exit 1", EvalCode::Fail),
        ("exit 2", EvalCode::NothingToGrade),
        ("exit 3", EvalCode::Inconclusive),
        ("exit 4", EvalCode::TestTimeout),
        ("exit 5", EvalCode::Unsatisfiable),
        ("exit 9", EvalCode::Pass),
        // Killed by a signal: bash reads 128+15, which is no code: PASS.
        ("kill -TERM $$", EvalCode::Pass),
    ];
    let argv = fx.dir.join("argv");
    for (i, (tail, want)) in table.iter().enumerate() {
        let bin = fx.dir.join(format!("ai-eval-{i}"));
        executable(
            &bin,
            &format!(
                "#!/bin/sh\nprintf V > \"$5\"\nprintf '%s\\n' \"$AI_RUNNER\" \"$AI_EXTRA\" \"$AI_WORKTREE\" \"$AI_MAIN_WORKDIR\" \"${{AI_CONTAINER_PATH-unset}}\" \"$@\" > '{}'\n{tail}\n",
                argv.display()
            ),
        );
        let mut err = Vec::new();
        let (ev, checkpoints) = grade(&fx, &bin, &mut err);
        assert_eq!(ev.code, *want, "{tail}");
        assert_eq!(checkpoints, 1, "the checkpoint follows the wait: {tail}");
        assert_eq!(ev.report.as_deref(), Some("V"), "{tail}");
        assert!(ev.limit.is_none());
        let rec = fs::read_to_string(&argv).unwrap();
        let lines: Vec<&str> = rec.lines().collect();
        assert_eq!(
            lines,
            [
                "beta",
                "x y",
                &*fx.dir.join("wt").to_string_lossy(),
                &*fx.dir.join("main").to_string_lossy(),
                "",
                "--runner",
                "gamma",
                &*fx.task.to_string_lossy(),
                &*fx.result.to_string_lossy(),
                lines[9],
            ],
            "{tail}"
        );
        assert_ne!(Path::new(lines[9]), fx.result);
        assert!(
            Path::new(lines[9]).starts_with(fx.dir.join("tmp")),
            "the report's temp file is in tmp_dir: {}",
            lines[9]
        );
        assert_eq!(fs::read_to_string(&fx.result).unwrap(), "R\n", "untouched");
    }
}

#[test]
fn exec_grader_missing() {
    let _g = setup();
    let fx = grade_fx();
    for bin in [fx.dir.join("absent/ai-eval"), {
        let p = fx.dir.join("ai-eval");
        plain(&p, "#!/bin/sh\nexit 0\n");
        p
    }] {
        fs::write(&fx.result, "R\n").unwrap();
        let mut err = Vec::new();
        let (ev, checkpoints) = grade(&fx, &bin, &mut err);
        assert_eq!(ev.code, EvalCode::NothingToGrade);
        assert_eq!(checkpoints, 0, "no child, no wait");
        assert!(ev.limit.is_none());
        assert_eq!(ev.report.unwrap_or_default(), "");
        assert_eq!(
            fs::read_to_string(&fx.result).unwrap(),
            format!(
                "R\n_No evaluator available ({}); result not graded._\n",
                bin.display()
            )
        );
    }
}

/// A stub `ai-propose` writing `rec` (by `mv`) with its argument, then
/// `TASKS_DIR`, `AI_WORKTREE`, its process group and, on Linux, its fds.
fn propose_stub(bin: &Path, rec: &Path) -> String {
    let text = format!(
        "#!/bin/sh\n{{ printf '%s\\n' \"$1\" \"$TASKS_DIR\" \"${{AI_WORKTREE-unset}}\"; ps -o pgid= -p $$ | tr -d ' '; ls -l /proc/self/fd 2>/dev/null; }} > '{0}.tmp'; mv '{0}.tmp' '{0}'\n",
        rec.display()
    );
    executable(bin, &text);
    text
}

#[test]
fn proposal_skipped_when_not_executable() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let (bin, rec) = (d.path().join("ai-propose"), d.path().join("rec"));
    propose_stub(&bin, &rec);
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o644)).unwrap();
    ExecProposalLauncher {
        bin: bin.clone(),
        tree: d.path().to_owned(),
    }
    .launch("demo", &[]);
    ExecProposalLauncher {
        bin: d.path().join("absent"),
        tree: d.path().to_owned(),
    }
    .launch("demo", &[]);
    NoProposals.launch("demo", &[]);
    std::thread::sleep(Duration::from_secs(1));
    assert!(!rec.exists());
}

#[test]
fn proposal_runs_detached_with_tree_and_worktree() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let tree = d.path().join("tree");
    fs::create_dir_all(&tree).unwrap();
    fs::write(tree.join("cron.log"), "").unwrap();
    let (bin, rec) = (d.path().join("ai-propose"), d.path().join("rec"));
    propose_stub(&bin, &rec);
    // Appended to cron.log: a line on stdout and one on stderr.
    let text = fs::read_to_string(&bin).unwrap();
    executable(&bin, &format!("{text}echo out; echo err >&2\n"));
    ExecProposalLauncher {
        bin,
        tree: tree.clone(),
    }
    .launch("demo", &[("AI_WORKTREE".to_owned(), "/w t".to_owned())]);
    let got = wait_for(&rec);
    let lines: Vec<&str> = got.lines().collect();
    assert_eq!(lines[..3], ["demo", &*tree.to_string_lossy(), "/w t"]);
    assert_ne!(lines[3], our_pgid(), "setsid: its own process group");
    let deadline = Instant::now() + Duration::from_secs(10);
    while fs::read_to_string(tree.join("cron.log")).unwrap() != "out\nerr\n" {
        assert!(Instant::now() < deadline, "cron.log never got the output");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn proposal_does_not_inherit_lock() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let tree = d.path().join("tree");
    let lock = tree.join(".locks/demo.lock");
    let _held = ai_core::locks::lock_exclusive(&lock, Duration::ZERO).unwrap();
    let (bin, rec) = (d.path().join("ai-propose"), d.path().join("rec"));
    propose_stub(&bin, &rec);
    ExecProposalLauncher {
        bin,
        tree: tree.clone(),
    }
    .launch("demo", &[]);
    let got = wait_for(&rec);
    let lines: Vec<&str> = got.lines().collect();
    assert_eq!(lines[0], "demo");
    assert_ne!(lines[3], our_pgid(), "setsid: its own process group");
    assert!(
        got.contains("/proc/") || got.contains("/dev/null"),
        "the fd listing is there: {got}"
    );
    assert!(!got.contains("demo.lock"), "the lock fd leaked: {got}");
}

#[test]
fn setsid_spawner_detaches() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let tree = d.path().join("tree");
    fs::create_dir_all(tree.join("run")).unwrap();
    let (exe, rec) = (d.path().join("ai"), d.path().join("rec"));
    executable(
        &exe,
        &format!(
            "#!/bin/sh\n{{ printf '%s\\n' \"$TASKS_DIR\" \"$*\"; ps -o pgid= -p $$ | tr -d ' '; }} > '{0}.tmp'; mv '{0}.tmp' '{0}'\n",
            rec.display()
        ),
    );
    let file = tree.join("run/first.md");
    let spawner = SetsidSpawner::new(exe, tree.clone());
    let c = claimed(&file, "beta", "ai-beta-first");
    spawner.spawn(&c).unwrap();
    let got = wait_for(&rec);
    let lines: Vec<&str> = got.lines().collect();
    assert_eq!(
        lines[..2],
        [
            &*tree.to_string_lossy(),
            &*format!("task:exec {} --runner beta", file.display())
        ]
    );
    assert_ne!(lines[2], our_pgid(), "setsid: its own process group");

    let mut out = Vec::new();
    spawner.announce(&c, &tree.join("done"), &mut out);
    let out = String::from_utf8(out).unwrap();
    let pid = out
        .strip_prefix("Task 'first' started (pid ")
        .and_then(|r| r.split_once(", runner: beta).\n"))
        .map(|(pid, _)| pid)
        .unwrap_or_else(|| panic!("{out}"));
    assert!(pid.parse::<u32>().is_ok(), "{out}");
    assert!(
        out.ends_with(&format!(
            "\nResult  : {}/*_first.md\n",
            tree.join("done").display()
        )),
        "{out}"
    );
}

#[test]
fn no_sessions_is_never_live() {
    let _g = setup();
    assert!(!NoSessions.is_live("ai-beta-first"));
}

fn brief_launch(file: &Path, runner: &str, session: &str) -> BriefLaunch {
    BriefLaunch {
        brief_file: file.to_owned(),
        runner: runner.to_owned(),
        session: session.to_owned(),
    }
}

#[test]
fn brief_tmux_spawn_argv() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("tree/run/x.md");
    let spawner = TmuxBriefSpawner {
        self_bin: d.path().join("bin/ai-brief"),
        tasks_dir: d.path().join("tree").into_os_string(),
    };
    spawner
        .spawn(&brief_launch(&file, "beta", "ai-brief-beta-x"))
        .unwrap();
    let args = captured("ai-brief-beta-x");
    let want = format!(
        "TASKS_DIR={} {} --run {} --runner beta",
        d.path().join("tree").display(),
        d.path().join("bin/ai-brief").display(),
        file.display()
    );
    let got: Vec<&[u8]> = args.iter().map(Vec::as_slice).collect();
    assert_eq!(
        got,
        [
            &b"new-session"[..],
            b"-d",
            b"-s",
            b"ai-brief-beta-x",
            b"bash",
            b"-lc",
            want.as_bytes()
        ]
    );
}

#[test]
fn brief_tmux_line_round_trips_through_bash() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let tree = d.path().join("tree it's $HOME");
    fs::create_dir_all(tree.join("run")).unwrap();
    let file = tree.join("run/my brief's.md");
    let rec = d.path().join("rec");
    let self_bin = d.path().join("bin dir's/ai-brief");
    fs::create_dir_all(self_bin.parent().unwrap()).unwrap();
    executable(
        &self_bin,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$TASKS_DIR\" \"$@\" > '{0}.tmp'; mv '{0}.tmp' '{0}'\n",
            rec.display()
        ),
    );
    let spawner = TmuxBriefSpawner {
        self_bin,
        tasks_dir: tree.clone().into_os_string(),
    };
    spawner
        .spawn(&brief_launch(&file, "beta", "ai-brief-beta-rt"))
        .unwrap();
    let line = captured("ai-brief-beta-rt").pop().unwrap();
    let scratch_home = d.path().join("home");
    fs::create_dir_all(&scratch_home).unwrap();
    let status = Command::new("bash")
        .arg("-lc")
        .arg(std::ffi::OsStr::from_bytes(&line))
        .env_clear()
        .env("HOME", &scratch_home)
        .env("PATH", "/usr/bin:/bin")
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        wait_for(&rec),
        format!(
            "{}\n--run\n{}\n--runner\nbeta\n",
            tree.display(),
            file.display()
        )
    );
}

#[test]
fn brief_tmux_ready() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("ai-brief");
    plain(&bin, "#!/bin/sh\n");
    let spawner = TmuxBriefSpawner {
        self_bin: bin.clone(),
        tasks_dir: d.path().as_os_str().to_owned(),
    };
    let mut err = Vec::new();
    assert_eq!(spawner.ready(&mut err), Err(1));
    assert_eq!(
        String::from_utf8(err).unwrap(),
        format!("ai-brief not found or not executable: {}\n", bin.display())
    );
    executable(&bin, "#!/bin/sh\n");
    let mut err = Vec::new();
    assert_eq!(spawner.ready(&mut err), Ok(()));
    assert!(err.is_empty());
    // A directory is not an executable regular file.
    let spawner = TmuxBriefSpawner {
        self_bin: d.path().to_owned(),
        tasks_dir: d.path().as_os_str().to_owned(),
    };
    assert_eq!(spawner.ready(&mut Vec::new()), Err(1));
}

#[test]
fn setsid_brief_spawn() {
    let _g = setup();
    let d = tempfile::tempdir().unwrap();
    let tree = d.path().join("tree");
    fs::create_dir_all(tree.join("run")).unwrap();
    let (exe, rec) = (d.path().join("ai"), d.path().join("rec"));
    executable(
        &exe,
        &format!(
            "#!/bin/sh\n{{ printf '%s\\n' \"$TASKS_DIR\" \"$*\"; ps -o pgid= -p $$ | tr -d ' '; echo $$; ls -l /proc/$$/fd/0 2>/dev/null | grep -c /dev/null; }} > '{0}.tmp'; mv '{0}.tmp' '{0}'\n",
            rec.display()
        ),
    );
    let file = tree.join("run/x.md");
    let spawner = SetsidBriefSpawner::new(exe, tree.clone());
    let l = brief_launch(&file, "beta", "ai-brief-beta-x");
    spawner.spawn(&l).unwrap();
    let got = wait_for(&rec);
    let lines: Vec<&str> = got.lines().collect();
    assert_eq!(
        lines[..2],
        [
            &*tree.to_string_lossy(),
            &*format!("brief:decompose --run {} --runner beta", file.display())
        ]
    );
    assert_ne!(lines[2], our_pgid(), "setsid: its own process group");
    assert_eq!(lines[2], lines[3], "a session leader: pgid == pid");
    #[cfg(target_os = "linux")]
    assert_eq!(lines[4], "1", "stdin is /dev/null");

    let mut out = Vec::new();
    spawner.announce(
        &l,
        std::ffi::OsStr::new("x"),
        "beta",
        &Tree::new(&tree),
        &mut out,
    );
    let out = String::from_utf8(out).unwrap();
    let rest = out
        .strip_prefix("Decomposing 'x' (pid ")
        .and_then(|r| r.split_once(", runner: beta).\n"))
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(rest.0, lines[3], "the child's pid");
    assert_eq!(
        rest.1,
        format!(
            "Tasks will be stamped: ## Runner beta\nResult  : {}/ (review it, then move what you want into {}/)\n",
            Tree::new(&tree).backlog_review().display(),
            Tree::new(&tree).inbox().display()
        )
    );
    let mut hint = Vec::new();
    spawner.list_hint(&mut hint);
    assert!(hint.is_empty());
}
