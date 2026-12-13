//! Worktree interop: bash `ai-task` and the Rust sweep and run share one
//! tree and one repository, so one `.locks/<project>.lock`, one set of
//! worktrees and one `ai/<key>` branch per brief. Linux only
//! (`AIU_BASHREF=1`).
//!
//! The holder's agent call is gated as in `interop_run`: the `script.sh`
//! provider touches `$stub_dir/entered` (the holder is inside the project
//! lock), then waits while `$stub_dir/hold` exists.
#[macro_use]
mod support;

use ai_core::ctx::Ctx;
use ai_core::notify::Notifier;
use ai_core::picker::Sessions;
use ai_core::run::{Deferral, RunArgs, RunDeps, RunOutcome, run};
use ai_core::sweep::{Claimed, Spawner, SweepArgs, SweepDeps, SweepOutcome, sweep};
use ai_core::worktree::{prune_command, prune_isolated_worktrees, worktree_owner};
use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use support::g0::WORK_HOOK;
use support::gitrepo::add_ai_worktree;
use support::launcher::{Fixture, GIT_ENV, git_in};
use support::run::{LogNotifier, Proposals, fixed_now};
use support::wtrun::PROJECT;

const CONFIG: &str =
    "default_runner=alpha\nsuggest_enabled=0\nproject_lock_wait_min=0\nmax_retries=1\n";
const WORK: &str = "## Summary\ndone\n";
const PASS: &str = "- [PASS] it works: yes\n\nVERDICT: PASS\n";
const FAIL: &str = "- [FAIL] it works: no\n## Issues\n- x\nVERDICT: FAIL\n";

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

const PRUNED_OLD: &str = "ai-task: pruned worktree demo/old (branch ai/old kept)\n";

fn body(name: &str, extra: &str) -> String {
    format!(
        "# {name}\n\n## Project\ndemo\n{extra}\nDo {name}.\n\n## Acceptance Criteria\n- it works\n"
    )
}

struct NoSessions;
impl Sessions for NoSessions {
    fn is_live(&self, _: &str) -> bool {
        false
    }
}

/// Queues each claim; the test runs it.
#[derive(Default)]
struct Queue(RefCell<Vec<Claimed>>);
impl Spawner for Queue {
    fn spawn(&self, c: &Claimed) -> io::Result<()> {
        self.0.borrow_mut().push(c.clone());
        Ok(())
    }
}

struct Tree {
    fx: Fixture,
    cfg: String,
    repo: PathBuf,
}

/// The isolated project `demo` on `~/repo`, the `script.sh` provider as
/// `alpha` with `extra` appended, and the scripted `responses`.
fn tree(extra: &str, responses: &[&str]) -> Tree {
    let fx = Fixture::new();
    let cfg = fx.config(CONFIG);
    fx.script_provider("alpha");
    let provider = fx.root().join("app/providers/alpha.sh");
    let mut text = fs::read_to_string(&provider).unwrap();
    text.push_str(extra);
    fs::write(&provider, text).unwrap();
    for (n, r) in responses.iter().enumerate() {
        fx.respond(n + 1, 0, None, r);
    }
    let repo = fx.git_repo("repo");
    let projects = fx.tasks().join("projects");
    fs::create_dir_all(&projects).unwrap();
    fs::write(projects.join("demo.md"), PROJECT).unwrap();
    for d in ["run", "review", "done"] {
        fs::create_dir_all(fx.tasks().join(d)).unwrap();
    }
    Tree { fx, cfg, repo }
}

impl Tree {
    fn ctx(&self) -> Ctx {
        support::eval::ctx(&self.fx, &self.cfg)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.fx.tasks().join(rel)
    }

    /// Moves `inbox/<name>.md` to `run/`, as a claim does.
    fn claim(&self, name: &str) -> PathBuf {
        let dest = self.path(&format!("run/{name}.md"));
        fs::rename(self.path(&format!("inbox/{name}.md")), &dest).unwrap();
        dest
    }

    fn worktree(&self, key: &str) -> PathBuf {
        self.repo.join(".ai-worktrees").join(key)
    }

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
        assert!(self.path(".locks/demo.lock").exists());
    }

    fn release(&self) {
        fs::remove_file(self.fx.root().join("script/hold")).unwrap();
    }

    /// One Rust sweep with the real prune: its outcome, stdout and stderr,
    /// and what it claimed.
    fn rust_sweep(&self) -> (SweepOutcome, String, String, Vec<Claimed>) {
        let ctx = self.ctx();
        let spawner = Queue::default();
        let notifier = LogNotifier::default();
        let deps = SweepDeps {
            sessions: &NoSessions,
            notifier: &notifier as &dyn Notifier,
            spawner: &spawner,
            prune: &prune_isolated_worktrees,
            now: || (std::time::SystemTime::now(), fixed_now()),
            lock_wait: Duration::from_secs(5),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let o = sweep(&ctx, &SweepArgs::default(), &deps, &mut out, &mut err);
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
        (o, text(out), text(err), spawner.0.take())
    }

    /// `run::run` on `task`.
    fn rust_run(&self, task: &Path) -> RunOutcome {
        let ctx = self.ctx();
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

    /// `prune_command`: stdout and stderr.
    fn rust_prune(&self) -> (String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(prune_command(&self.ctx(), &mut out, &mut err), 0);
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
        (text(out), text(err))
    }

    /// bash `ai-task <args>` in the git environment of `test_worktree.sh`.
    fn bash(&self, args: &[&str]) -> support::launcher::BashRun {
        self.fx.bash(args, &GIT_ENV)
    }

    /// Subjects of `branch`'s commits on top of `main`, oldest first.
    fn commits(&self, branch: &str) -> Vec<String> {
        let range = format!("main..{branch}");
        git_in(&self.repo, &["log", "--reverse", "--format=%s", &range])
            .lines()
            .map(str::to_owned)
            .collect()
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

/// A finished, clean worktree `old` and the task `holder` claimed, both in
/// project `demo`; the gate closed.
fn busy_tree() -> (Tree, PathBuf) {
    let t = tree(&format!("{WORK_HOOK}{GATE}"), &[WORK, PASS]);
    add_ai_worktree(&t.repo, "old");
    t.fx.task("holder", &body("holder", ""), 1_000);
    let holder = t.claim("holder");
    fs::write(t.fx.root().join("script/hold"), "").unwrap();
    (t, holder)
}

/// While one implementation runs a task of `demo` (holding its project
/// lock), the other's prune leaves `demo` alone and says nothing about it;
/// once the lock is free, the same worktree is pruned.
#[test]
fn interop_prune_skips_busy_project() {
    bashref_test!();

    // bash holds the lock: the Rust sweep and `--prune-worktrees` skip it.
    let (t, holder) = busy_tree();
    let holder = holder.to_string_lossy().into_owned();
    let bash = spawn_retrying(
        t.fx.command("ai-task", &["--run", &holder], &GIT_ENV)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    t.wait_entered();
    let (outcome, out, err, claimed) = t.rust_sweep();
    assert_eq!(outcome, SweepOutcome::EmptyInbox);
    assert!(claimed.is_empty());
    assert!(!out.contains("pruned worktree"), "{out}");
    assert!(!err.contains("worktree prune"), "{err}");
    assert_eq!(err, "");
    assert_eq!(
        t.rust_prune(),
        ("No finished worktree to prune.\n".into(), String::new())
    );
    assert!(t.worktree("old").is_dir(), "busy project untouched");
    t.release();
    let done = bash.wait_with_output().expect("wait for bash");
    assert_eq!(
        done.status.code(),
        Some(0),
        "bash: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert_eq!(t.commits("ai/holder"), ["ai-task: holder"]);
    assert_eq!(t.rust_prune(), (PRUNED_OLD.into(), String::new()));
    assert!(!t.worktree("old").exists());
    git_in(&t.repo, &["rev-parse", "--verify", "-q", "ai/old"]);

    // Rust holds the lock: bash's `--prune-worktrees` skips it.
    let (t, holder) = busy_tree();
    std::thread::scope(|s| {
        let rust = s.spawn(|| t.rust_run(&holder));
        t.wait_entered();
        let b = t.bash(&["--prune-worktrees"]);
        assert_eq!(b.status, 0);
        assert_eq!(b.stdout, "No finished worktree to prune.\n");
        assert_eq!(b.stderr, "");
        assert!(t.worktree("old").is_dir(), "busy project untouched");
        t.release();
        let outcome = rust.join().expect("rust run");
        assert_eq!(
            outcome,
            RunOutcome::Completed {
                grade_only: false,
                agent_status: 0
            }
        );
    });
    assert_eq!(t.commits("ai/holder"), ["ai-task: holder"]);
    let b = t.bash(&["--prune-worktrees"]);
    assert_eq!(
        (b.status, b.stdout.as_str(), b.stderr.as_str()),
        (0, PRUNED_OLD, "")
    );
    assert!(!t.worktree("old").exists());
}

/// bash runs task 1 of brief `k` and Rust task 2: the claim and blocker
/// rules read each other's worktree state, and the two commits stack on
/// `ai/k`.
#[test]
fn interop_bash_then_rust_same_brief() {
    bashref_test!();
    let t = tree(WORK_HOOK, &[WORK, FAIL, WORK, PASS, WORK, PASS]);
    let brief = "\n## Brief\n~/briefs/k.md\n";
    t.fx.task(
        "t1",
        &body("t1", &format!("{brief}\n## Retries\n1\n")),
        1_000,
    );
    let t2 = body("t2", brief);
    t.fx.task("t2", &t2, 2_000);

    // bash: task 1 fails with its retries spent, its work left uncommitted
    // in the brief's worktree, which it owns.
    let t1 = t.claim("t1");
    let b = t.bash(&["--run", &t1.to_string_lossy()]);
    // Retries spent: bash exits 1 after the move to review/.
    assert_eq!(b.status, 1, "{}\n{}", b.stdout, b.stderr);
    assert!(t.path("review/t1.md").is_file());
    let wt = t.worktree("k");
    assert_eq!(worktree_owner(&wt), "t1");
    assert_eq!(git_in(&wt, &["status", "--porcelain"]), "?? work-1.txt");

    // Rust: the picker skips task 2 (the sibling's dirty worktree), and a
    // direct run of it defers with no retry burned and no agent call.
    let (outcome, _, _, claimed) = t.rust_sweep();
    assert_eq!(outcome, SweepOutcome::NothingEligible);
    assert!(claimed.is_empty());
    let run2 = t.claim("t2");
    assert_eq!(
        t.rust_run(&run2),
        RunOutcome::Deferred(Deferral::WorktreeHeld { owner: "t1".into() })
    );
    assert_eq!(fs::read_to_string(t.path("inbox/t2.md")).unwrap(), t2);
    assert_eq!(t.fx.calls().len(), 2);
    // bash's picker agrees.
    let dry = t.bash(&["--dry-run"]);
    assert!(
        dry.stdout.ends_with("would claim: (nothing eligible)\n"),
        "{}",
        dry.stdout
    );

    // bash: task 1 is unblocked and passes; its commit lands on `ai/k`, and
    // the worktree stays for task 2.
    let u = t.bash(&["--unblock", "t1"]);
    assert_eq!(u.status, 0, "{}", u.stderr);
    let t1 = t.claim("t1");
    let b = t.bash(&["--run", &t1.to_string_lossy()]);
    assert_eq!(b.status, 0, "{}", b.stderr);
    assert_eq!(t.commits("ai/k"), ["ai-task: t1"]);
    assert!(wt.is_dir());
    assert_eq!(worktree_owner(&wt), "");

    // Rust: the sweep claims task 2, whose commit stacks on task 1's; the
    // worktree goes with the brief's last task.
    let (outcome, _, err, claimed) = t.rust_sweep();
    assert!(
        matches!(outcome, SweepOutcome::Claimed(_)),
        "{outcome:?}: {err}"
    );
    assert_eq!(claimed.len(), 1);
    assert_eq!(
        t.rust_run(&claimed[0].task_file),
        RunOutcome::Completed {
            grade_only: false,
            agent_status: 0
        }
    );
    assert_eq!(t.commits("ai/k"), ["ai-task: t1", "ai-task: t2"]);
    let files = git_in(&t.repo, &["ls-tree", "-r", "--name-only", "ai/k"]);
    assert_eq!(
        files,
        "file.txt\nsub/inner.txt\nwork-1.txt\nwork-3.txt\nwork-5.txt"
    );
    assert!(!wt.exists());
}
