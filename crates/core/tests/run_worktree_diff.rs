//! `run::run` == bash `ai-task --run` for a `## Isolation: worktree`
//! project: the isolation gate (l.606–733), the rewritten work prompt with
//! its ISOLATED WORKTREE paragraph (l.815–845) and the exported
//! `AI_WORKTREE` / `AI_MAIN_WORKDIR` / `AI_CONTAINER_PATH`.
//!
//! Each case builds twin fixtures with a git repository at `$HOME/repo`;
//! stdout, stderr, exit status, the tree, the stub calls, the notifications,
//! the git state and the environment each call saw must be equal once
//! masked. The one case that passes (`grade_only_resume_grades_the_worktree`)
//! also lands its work; `run_landing_diff` covers the landing itself.
#[macro_use]
mod support;

use ai_core::run::{Deferral, Review, RunOutcome};
use pretty_assertions::assert_eq;
use std::path::PathBuf;
use support::launcher::{Fixture, GIT_ENV};
use support::run::{Case, Side, bash_side_env, case, rust_side, setup};
use support::wtrun::{PROJECT, branch_commits, call_envs, git_state};

const TASK: &str = "# t\n\n## Project\ndemo\n\n## Retries\n1\n\nEdit ~/repo/file.txt.\n";

/// An agent killed with no output: the interrupted deferral, before any
/// grading.
fn killed() -> Vec<(i32, Option<&'static str>, &'static str)> {
    vec![(137, None, "")]
}

fn repo(fx: &Fixture) {
    fx.git_repo("repo");
}

/// Everything one side left behind.
#[derive(Debug, PartialEq, Eq)]
struct All {
    side: Side,
    git: String,
    envs: Vec<String>,
}

struct Both {
    bash: All,
    rust: All,
    outcome: RunOutcome,
    rx: Fixture,
}

fn bash_env() -> Vec<(&'static str, &'static str)> {
    GIT_ENV.to_vec()
}

/// Runs `c` on both sides, `runs` times each (the task wherever the
/// previous run left it: `run/`, then `inbox/`).
fn sides_n(c: &Case, runs: usize) -> Both {
    let env = bash_env();
    let (bx, _, btask) = setup(c);
    let mut bash = bash_side_env(&bx, &btask, None, &env);
    for _ in 1..runs {
        bash = bash_side_env(&bx, &requeued(&bx, &btask), None, &env);
    }
    let bash = All {
        side: bash,
        git: git_state(&bx),
        envs: call_envs(&bx),
    };

    let (rx, cfg, rtask) = setup(c);
    let (mut rust, mut outcome, proposals) = rust_side(&rx, &cfg, &rtask, None, None);
    for _ in 1..runs {
        (rust, outcome, _) = rust_side(&rx, &cfg, &requeued(&rx, &rtask), None, None);
    }
    assert!(proposals.is_empty());
    let rust = All {
        side: rust,
        git: git_state(&rx),
        envs: call_envs(&rx),
    };
    Both {
        bash,
        rust,
        outcome,
        rx,
    }
}

/// The task in `inbox/` when a deferral moved it there, else where it was.
fn requeued(fx: &Fixture, task: &std::path::Path) -> PathBuf {
    let inbox = fx.tasks().join("inbox").join(task.file_name().unwrap());
    if inbox.is_file() {
        inbox
    } else {
        task.to_path_buf()
    }
}

fn compare(name: &str, c: &Case) -> Both {
    let b = sides_n(c, 1);
    assert_eq!(b.rust, b.bash, "{name}");
    b
}

/// Both sides stop where bash's `set -e` stops: equal but for stderr, which
/// names `needle` on both.
fn compare_abort(name: &str, c: &Case, needle: &str) -> Both {
    let mut b = sides_n(c, 1);
    for s in [&b.bash.side.stderr, &b.rust.side.stderr] {
        assert!(s.contains(needle), "{name}: {s}");
    }
    let last = b.rust.side.stderr.lines().last().unwrap_or_default();
    assert!(last.starts_with("ai-task: "), "{name}");
    b.bash.side.stderr.clear();
    b.rust.side.stderr.clear();
    assert_eq!(b.rust, b.bash, "{name}");
    assert!(
        matches!(b.outcome, RunOutcome::Aborted { .. }),
        "{name}: {:?}",
        b.outcome
    );
    assert_eq!(b.rust.side.status, 1);
    assert!(b.rust.side.calls.is_empty(), "{name}");
    assert!(b.rust.side.notifications.is_empty(), "{name}");
    b
}

/// `## Retries` of the task file `name` wherever it now is, as `c` wrote it.
fn retries_unchanged(side: &Side, c: &Case, name: &str) {
    use ai_core::taskfile::section;
    let file = ["inbox", "run", "review"]
        .iter()
        .find_map(|d| side.tree.get(&format!("{d}/{name}.md")))
        .expect("task file somewhere");
    assert_eq!(section(file, "Retries"), section(c.task, "Retries"));
}

/// A refusal: to `review/` with bash's reason, no call, one notification,
/// retries untouched.
fn assert_refused(name: &str, c: &Case, reason: &str) -> Both {
    let b = compare(name, c);
    assert_eq!(
        b.outcome,
        RunOutcome::NeedsReview(Review::IsolationRefused(
            reason.replace("<TREE>", &b.rx.root().to_string_lossy())
        ))
    );
    let r = &b.rust.side;
    assert_eq!(r.status, 1);
    assert!(r.calls.is_empty());
    assert!(r.tree.contains_key("review/t.md"));
    assert!(r.tree["DONE.md"].contains(&format!(
        "**Status:** NEEDS REVIEW (worktree isolation: {reason} — no retry burned)"
    )));
    assert_eq!(r.notifications.len(), 1);
    retries_unchanged(r, c, "t");
    b
}

#[test]
fn refuse_no_working_directory() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", "# demo\n\n## Isolation\nworktree\n")],
        prepare: repo,
        ..case(TASK, killed())
    };
    assert_refused(
        "no_working_directory",
        &c,
        "project 'demo' has no ## Working Directory",
    );
}

#[test]
fn refuse_working_directory_missing() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/nope/\n\n## Isolation\nworktree\n",
        )],
        prepare: repo,
        ..case(TASK, killed())
    };
    assert_refused(
        "working_directory_missing",
        &c,
        "working directory <TREE>/nope does not exist",
    );
}

#[test]
fn refuse_no_usable_key() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        path: Some("run/x.lock.md"),
        prepare: |fx| {
            repo(fx);
            let run = fx.tasks().join("run");
            std::fs::rename(run.join("t.md"), run.join("x.lock.md")).unwrap();
        },
        ..case(TASK, killed())
    };
    let b = compare("no_usable_key", &c);
    let reason = "no usable worktree name for 'x.lock'";
    assert_eq!(
        b.outcome,
        RunOutcome::NeedsReview(Review::IsolationRefused(reason.into()))
    );
    let r = &b.rust.side;
    assert!(r.calls.is_empty());
    assert!(r.tree.contains_key("review/x.lock.md"));
    retries_unchanged(r, &c, "x.lock");
}

#[test]
fn refuse_base_unresolvable() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Base Branch\n`nope`\n",
        )],
        prepare: repo,
        ..case(TASK, killed())
    };
    let b = assert_refused(
        "base_unresolvable",
        &c,
        "base branch 'nope' does not resolve in <TREE>/repo",
    );
    assert!(!b.rx.root().join("repo/.ai-worktrees").exists());
}

#[test]
fn refuse_ensure_failed() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            let squat = fx.root().join("repo/.ai-worktrees/t");
            std::fs::create_dir_all(&squat).unwrap();
            std::fs::write(squat.join("mine.txt"), "x\n").unwrap();
        },
        ..case(TASK, killed())
    };
    let b = assert_refused(
        "ensure_failed",
        &c,
        "refusing: <TREE>/repo/.ai-worktrees/t exists but is not a registered worktree",
    );
    assert_eq!(
        std::fs::read_to_string(b.rx.root().join("repo/.ai-worktrees/t/mine.txt")).unwrap(),
        "x\n"
    );
}

#[test]
fn refuse_unknown_isolation() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nsometimes\n",
        )],
        prepare: repo,
        ..case(TASK, killed())
    };
    assert_refused(
        "unknown_isolation",
        &c,
        "unrecognised ## Isolation in project 'demo'",
    );
}

/// The brief's shared worktree `ai/b`, owned by `sibling` and dirty.
fn sibling_holds(fx: &Fixture) {
    repo(fx);
    let repo = fx.root().join("repo");
    let wt = support::gitrepo::add_ai_worktree(&repo, "b");
    std::fs::write(wt.join("half-done.txt"), "wip\n").unwrap();
    std::fs::write(repo.join(".git/worktrees/b/ai-owner"), "sibling\n").unwrap();
}

const BRIEF_TASK: &str = "# t\n\n## Project\ndemo\n\n## Brief\n~/briefs/b.md\n\n## Retries\n1\n\nEdit ~/repo/file.txt.\n";

#[test]
fn held_by_sibling_defers() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: sibling_holds,
        ..case(BRIEF_TASK, killed())
    };
    let b = compare("held_by_sibling", &c);
    assert_eq!(
        b.outcome,
        RunOutcome::Deferred(Deferral::WorktreeHeld {
            owner: "sibling".into()
        })
    );
    let r = &b.rust.side;
    assert_eq!(r.status, 0);
    assert_eq!(
        r.stdout,
        "ai-task: t deferred: ai/b holds uncommitted work of sibling\n"
    );
    assert!(r.tree["DONE.md"].contains(
        "**Status:** DEFERRED (<TREE>/repo/.ai-worktrees/b holds uncommitted work of sibling, not counted as retry)"
    ));
    assert!(r.tree.contains_key("inbox/t.md"));
    assert!(r.calls.is_empty());
    assert!(r.notifications.is_empty());
    assert!(b.rust.git.contains("ai-owner: \"sibling\\n\""));
    retries_unchanged(r, &c, "t");
}

#[test]
fn setup_failure_defers() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Worktree Setup\n```\necho setting up\nexit 3\n```\n",
        )],
        prepare: repo,
        ..case(TASK, killed())
    };
    let b = compare("setup_failure", &c);
    assert_eq!(
        b.outcome,
        RunOutcome::Deferred(Deferral::WorktreeSetupFailed)
    );
    let r = &b.rust.side;
    assert_eq!(r.status, 0);
    assert_eq!(
        r.stderr,
        "setting up\nworktree setup failed (exit 3) in <TREE>/repo/.ai-worktrees/t\n"
    );
    assert!(r.tree["DONE.md"].contains(
        "**Status:** DEFERRED (## Worktree Setup failed in <TREE>/repo/.ai-worktrees/t — not counted as retry)"
    ));
    assert!(r.tree.contains_key("inbox/t.md"));
    assert!(r.calls.is_empty());
    assert_eq!(
        r.notifications,
        [
            "-u critical ai-task [alpha]: Worktree Setup Failed t deferred: ## Worktree Setup of project 'demo' failed. Requeued, no retry burned."
        ]
    );
    assert!(b.rust.git.contains("ai-setup-done: none"));
    retries_unchanged(r, &c, "t");
}

#[test]
fn first_run_creates_worktree_and_prompt() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: repo,
        ..case(TASK, killed())
    };
    let b = compare("first_run", &c);
    let r = &b.rust.side;
    let wt = "<TREE>/repo/.ai-worktrees/t";
    assert_eq!(
        r.stdout,
        format!("ai-task: worktree {wt} on branch ai/t (from main)\n")
    );
    assert_eq!(r.calls.len(), 1);
    let prompt = &r.calls[0].prompt;
    assert!(
        prompt.ends_with(&format!(
            "\n\n# t\n\n## Project\ndemo\n\n## Retries\n1\n\nEdit {wt}/file.txt."
        )),
        "{prompt}"
    );
    assert!(prompt.contains(&format!(
        "\n\nISOLATED WORKTREE: this task runs in its own git worktree, {wt}, on branch ai/t. "
    )));
    assert!(!prompt.contains("Inside a container"));
    assert_eq!(r.calls[0].args[1], wt);
    assert!(
        b.rust.git.contains("branch.ai/t.aibase main\n"),
        "{}",
        b.rust.git
    );
    assert!(b.rust.git.contains("ai-owner: \"t\\n\""));
    assert!(b.rust.git.contains("ai-setup-done: \"\""));
    assert_eq!(
        b.rust.envs,
        [format!(
            "AI_WORKTREE={wt}\nAI_MAIN_WORKDIR=<TREE>/repo\nAI_CONTAINER_PATH=\nAI_RUNNER<unset>\n"
        )]
    );
}

#[test]
fn container_note_in_prompt() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Container Path\n`/srv/app/`\n",
        )],
        prepare: repo,
        ..case(
            "# t\n\n## Project\ndemo\n\n## Retries\n1\n\nRun /srv/app/bin/check in the container.\n",
            killed(),
        )
    };
    let b = compare("container_note", &c);
    let prompt = &b.rust.side.calls[0].prompt;
    assert!(
        prompt.contains(" Inside a container that mounts the repository at /srv/app/, the same working copy is /srv/app/.ai-worktrees/t"),
        "{prompt}"
    );
    assert!(prompt.ends_with("Run /srv/app/.ai-worktrees/t/bin/check in the container."));
}

#[test]
fn base_from_unmerged_parent() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            let repo = fx.root().join("repo");
            support::gitrepo::branch_with_commit(
                &repo,
                fx.root(),
                "ai/parent-brief",
                "main",
                "p.txt",
                "parent\n",
            );
            let done = fx.tasks().join("done");
            std::fs::create_dir_all(&done).unwrap();
            std::fs::write(
                done.join("2026-01-01_09-00_parent.task.md"),
                "# parent\n\n## Brief\n~/briefs/parent-brief.md\n",
            )
            .unwrap();
        },
        ..case(
            "# t\n\n## Project\ndemo\n\n## Brief\n~/briefs/child-brief.md\n\n## Depends-on\n`parent.md`\n\n## Retries\n1\n\nGo.\n",
            killed(),
        )
    };
    let b = compare("unmerged_parent", &c);
    assert_eq!(
        b.rust.side.stdout,
        "ai-task: worktree <TREE>/repo/.ai-worktrees/child-brief on branch ai/child-brief (from ai/parent-brief)\n"
    );
    assert!(b.rust.git.contains("ai/child-brief:\n") && b.rust.git.contains(" task commit\n"));
}

#[test]
fn base_from_parent_slug() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            let repo = fx.root().join("repo");
            support::gitrepo::branch_with_commit(
                &repo,
                fx.root(),
                "ai/parent",
                "main",
                "p.txt",
                "parent\n",
            );
            let done = fx.tasks().join("done");
            std::fs::create_dir_all(&done).unwrap();
            std::fs::write(
                done.join("2026-01-01_09-00_parent.task.md"),
                "# parent, no brief\n",
            )
            .unwrap();
        },
        ..case(
            "# t\n\n## Project\ndemo\n\n## Depends-on\nparent.md\n\n## Retries\n1\n\nGo.\n",
            killed(),
        )
    };
    let b = compare("parent_slug", &c);
    assert_eq!(
        b.rust.side.stdout,
        "ai-task: worktree <TREE>/repo/.ai-worktrees/t on branch ai/t (from ai/parent)\n"
    );
}

/// A parent named by `## Depends-on` that is merged into the base: the
/// task starts from the base.
#[test]
fn base_from_merged_parent_is_the_base() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            support::launcher::git_in(&fx.root().join("repo"), &["branch", "ai/parent"]);
        },
        ..case(
            "# t\n\n## Project\ndemo\n\n## Depends-on\nparent.md\n\n## Retries\n1\n\nGo.\n",
            killed(),
        )
    };
    let b = compare("merged_parent", &c);
    assert!(b.rust.side.stdout.ends_with("(from main)\n"));
}

#[test]
fn retry_reuses_worktree() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: repo,
        provider: r#"
stub_hook() {
    { printf 'before: '; cat "$3/attempt.txt" 2>/dev/null || echo none; } >> "$stub_dir/seen"
    echo attempt >> "$3/attempt.txt"
}
"#,
        ..case(TASK, vec![(137, None, ""), (137, None, "")])
    };
    let b = sides_n(&c, 2);
    assert_eq!(b.rust, b.bash, "retry_reuses_worktree");
    let seen = std::fs::read_to_string(b.rx.root().join("script/seen")).unwrap();
    assert_eq!(seen, "before: none\nbefore: attempt\n");
    assert_eq!(b.rust.side.calls.len(), 2);
    assert_eq!(b.rust.side.calls[0].prompt, b.rust.side.calls[1].prompt);
}

#[test]
fn alias_project_is_isolated() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Aliases\n- demoproj\n",
        )],
        prepare: repo,
        ..case(
            "# t\n\n## Project\ndemoproj\n\n## Retries\n1\n\nEdit ~/repo/file.txt.\n",
            killed(),
        )
    };
    let b = compare("alias", &c);
    let r = &b.rust.side;
    assert_eq!(
        r.stdout,
        "ai-task: project 'demoproj' locks as 'demo' (declared alias of the same repository)\nai-task: worktree <TREE>/repo/.ai-worktrees/t on branch ai/t (from HEAD)\n"
    );
    let prompt = &r.calls[0].prompt;
    assert!(!prompt.contains("PROJECT CONTEXT"));
    assert!(prompt.contains("ISOLATED WORKTREE"));
    assert_eq!(r.calls[0].args[1], "<TREE>/repo/.ai-worktrees/t");
}

/// The agent call, the test commands and the strategy pass all see the
/// three exported variables; the test command writes them where it does
/// not depend on its working directory.
#[test]
fn env_reaches_agent_and_tests() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Container Path\n/srv/app\n",
        )],
        prepare: repo,
        provider: r#"
stub_hook() {
    [ -n "${AI_MAIN_WORKDIR:-}" ] || return 0
    printf '%s\n' "${AI_WORKTREE-<unset>}" "${AI_MAIN_WORKDIR-<unset>}" "${AI_CONTAINER_PATH-<unset>}" > "$AI_MAIN_WORKDIR/../agent.env"
}
"#,
        ..case(
            "# t\n\n## Project\ndemo\n\n## Retries\n1\n\nGo.\n\n## Test Command\nprintf '%s\\n' \"${AI_WORKTREE-<unset>}\" \"${AI_MAIN_WORKDIR-<unset>}\" \"${AI_CONTAINER_PATH-<unset>}\" > \"${AI_MAIN_WORKDIR:?}/../tests.env\"; exit 1\n",
            vec![(0, None, "## Summary\nworked")],
        )
    };
    let b = compare("env_reaches", &c);
    assert_eq!(b.outcome, RunOutcome::Requeued { retry: 2 });
    let root = b.rx.root();
    let agent = std::fs::read_to_string(root.join("agent.env")).unwrap();
    let tests = std::fs::read_to_string(root.join("tests.env")).unwrap();
    assert_eq!(agent, tests);
    let wt = std::fs::canonicalize(root.join("repo"))
        .unwrap()
        .join(".ai-worktrees/t");
    assert_eq!(
        agent,
        format!(
            "{}\n{}\n/srv/app\n",
            wt.display(),
            root.join("repo").display()
        )
    );
    // Call 2 is the strategy pass of the second failure: it sees them too.
    assert_eq!(b.rust.envs.len(), 2);
    assert_eq!(b.rust.envs[0], b.rust.envs[1]);
    assert!(b.rust.envs[0].contains("AI_CONTAINER_PATH=/srv/app\n"));
}

/// Shared project: the grader's call sees `AI_RUNNER` (ai-eval runs with
/// it), the agent's does not.
#[test]
fn grader_call_sees_ai_runner() {
    bashref_test!();
    let c = case(
        "# t\n\n## Retries\n0\n\nGo.\n\n## Acceptance Criteria\n- it works\n",
        vec![
            (0, None, "## Summary\nworked"),
            (0, None, "nope\nVERDICT: FAIL"),
        ],
    );
    let b = compare("grader_ai_runner", &c);
    assert_eq!(b.rust.envs.len(), 2);
    assert!(b.rust.envs[0].ends_with("AI_RUNNER<unset>\n"));
    assert!(b.rust.envs[1].ends_with("AI_RUNNER=alpha\n"));
}

#[test]
fn held_requeue_move_failure_aborts() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            sibling_holds(fx);
            blocked_dest(fx, "inbox");
        },
        ..case(BRIEF_TASK, killed())
    };
    let b = compare_abort("held_requeue", &c, "t.md");
    assert_eq!(b.rust.side.stdout, "");
    assert!(b.rust.side.tree.contains_key("run/t.md"));
    assert!(b.rust.side.tree["DONE.md"].contains("holds uncommitted work of sibling"));
}

#[test]
fn setup_requeue_move_failure_aborts() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Worktree Setup\nexit 3\n",
        )],
        prepare: |fx| {
            repo(fx);
            blocked_dest(fx, "inbox");
        },
        ..case(TASK, killed())
    };
    let b = compare_abort("setup_requeue", &c, "t.md");
    assert!(b.rust.side.tree.contains_key("run/t.md"));
    assert!(b.rust.side.tree["DONE.md"].contains("## Worktree Setup failed"));
}

#[test]
fn refuse_review_move_failure_aborts() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", "# demo\n\n## Isolation\nworktree\n")],
        prepare: |fx| {
            repo(fx);
            blocked_dest(fx, "review");
        },
        ..case(TASK, killed())
    };
    let b = compare_abort("refuse_review_move", &c, "t.md");
    assert!(b.rust.side.tree.contains_key("run/t.md"));
    assert!(b.rust.side.tree["DONE.md"].contains("has no ## Working Directory"));
}

/// `<dir>/t.md/t.md` is a non-empty directory: `mv` into `<dir>/` fails.
fn blocked_dest(fx: &Fixture, dir: &str) {
    let d = fx.tasks().join(dir).join("t.md/t.md");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("x"), "").unwrap();
}

/// `DONE.md` is a directory: the held deferral's log append stops bash
/// before the requeue.
#[test]
fn held_log_failure_aborts() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            sibling_holds(fx);
            std::fs::create_dir_all(fx.tasks().join("DONE.md")).unwrap();
        },
        ..case(BRIEF_TASK, killed())
    };
    let b = compare_abort("held_log", &c, "DONE.md: Is a directory");
    assert_eq!(b.rust.side.stdout, "");
    assert!(b.rust.side.tree.contains_key("run/t.md"));
}

/// The same for the setup failure's log append.
#[test]
fn setup_log_failure_aborts() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Worktree Setup\nexit 3\n",
        )],
        prepare: |fx| {
            repo(fx);
            std::fs::create_dir_all(fx.tasks().join("DONE.md")).unwrap();
        },
        ..case(TASK, killed())
    };
    let b = compare_abort("setup_log", &c, "DONE.md: Is a directory");
    assert!(b.rust.side.tree.contains_key("run/t.md"));
}

/// Two archived parents matching `*_parent.task.md` (prefixes that do not
/// mask alike): `sort | tail -n 1` takes the last, whose brief key names
/// the branch.
#[test]
fn base_from_the_last_archived_parent() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            let repo = fx.root().join("repo");
            for key in ["early-brief", "late-brief"] {
                support::gitrepo::branch_with_commit(
                    &repo,
                    fx.root(),
                    &format!("ai/{key}"),
                    "main",
                    &format!("{key}.txt"),
                    "parent\n",
                );
            }
            let done = fx.tasks().join("done");
            std::fs::create_dir_all(&done).unwrap();
            for (ts, key) in [("b-second", "late-brief"), ("a-first", "early-brief")] {
                std::fs::write(
                    done.join(format!("{ts}_parent.task.md")),
                    format!("# parent\n\n## Brief\n~/briefs/{key}.md\n"),
                )
                .unwrap();
            }
        },
        ..case(
            "# t\n\n## Project\ndemo\n\n## Depends-on\nparent.md\n\n## Retries\n1\n\nGo.\n",
            killed(),
        )
    };
    let b = compare("last_archived_parent", &c);
    assert!(
        b.rust.side.stdout.ends_with("(from ai/late-brief)\n"),
        "{}",
        b.rust.side.stdout
    );
}

/// The gate runs before the grade-only check: a refused task with a
/// pending report is not graded, and its report is left alone.
#[test]
fn gate_before_grade_only_resume() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            let squat = fx.root().join("repo/.ai-worktrees/t");
            std::fs::create_dir_all(&squat).unwrap();
            let done = fx.tasks().join("done");
            std::fs::create_dir_all(&done).unwrap();
            std::fs::write(done.join("2026-01-01_09-00_t.md"), "# t\n\nreport\n").unwrap();
        },
        ..case(
            "# t\n\n## Project\ndemo\n\n## Retries\n1\n\n## Awaiting-Eval\n2026-01-01_09-00_t.md\n\nGo.\n",
            killed(),
        )
    };
    let b = compare("gate_before_grade_only", &c);
    assert!(matches!(b.outcome, RunOutcome::NeedsReview(_)));
    let r = &b.rust.side;
    assert!(!r.stdout.contains("Grade-only resume"));
    assert_eq!(r.tree["done/<TS>_t.md"], "# t\n\nreport\n");
    assert!(r.tree["review/t.md"].contains("## Awaiting-Eval"));
}

/// The grader is down for an isolated task, then the grade-only resume
/// grades the worktree: its `## Test Command` (relative, so it depends on
/// the working directory) finds the file the work call left uncommitted
/// there, and neither the main tree nor a fresh worktree is used.
#[test]
fn grade_only_resume_grades_the_worktree() {
    bashref_test!();
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=0\neval_runner=beta\n",
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            fx.script_provider("beta");
        },
        // Only the executor's provider gets the hook: the work lands in
        // the worktree it was started in.
        provider: r#"
stub_hook() { echo work > "$3/done.txt"; }
"#,
        ..case(
            "# t\n\n## Project\ndemo\n\n## Retries\n1\n\nWrite done.txt.\n\n## Test Command\ntest -f done.txt\n\n## Acceptance Criteria\n- done.txt exists\n",
            vec![
                (0, None, "## Summary\nworked"),
                (0, None, "STUB-AUTH-FAIL"),
                (0, None, "- [PASS] done.txt exists: yes\n\nVERDICT: PASS\n"),
            ],
        )
    };

    // Run 1: the work call, then the grader cannot authenticate.
    let env = bash_env();
    let (bx, _, btask) = setup(&c);
    let bash1 = All {
        side: bash_side_env(&bx, &btask, None, &env),
        git: git_state(&bx),
        envs: call_envs(&bx),
    };
    let (rx, cfg, rtask) = setup(&c);
    let (rust1, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
    let rust1 = All {
        side: rust1,
        git: git_state(&rx),
        envs: call_envs(&rx),
    };
    assert_eq!(rust1, bash1, "grader_down");
    assert_eq!(outcome, RunOutcome::Deferred(Deferral::GraderAuth));
    assert!(rust1.side.tree["inbox/t.md"].contains("\n## Awaiting-Eval\n<TS>_t.md\n"));
    assert_eq!(rust1.side.calls.len(), 2);
    assert!(
        rust1.git.contains("# .ai-worktrees/t\n?? done.txt\n"),
        "{}",
        rust1.git
    );

    // Run 2: the grade-only resume, on both fixtures as run 1 left them,
    // then the landing: everything compared, the branch's commits too.
    let bash = bash_side_env(&bx, &requeued(&bx, &btask), None, &env);
    let (rust, outcome, _) = rust_side(&rx, &cfg, &requeued(&rx, &rtask), None, None);
    let bash = (
        All {
            side: bash,
            git: git_state(&bx),
            envs: call_envs(&bx),
        },
        branch_commits(&bx, "ai/t"),
    );
    let rust = (
        All {
            side: rust,
            git: git_state(&rx),
            envs: call_envs(&rx),
        },
        branch_commits(&rx, "ai/t"),
    );
    assert_eq!(rust, bash, "grade_only_resume");
    let (rust, commits) = rust;
    let rust = rust.side;
    assert_eq!(
        outcome,
        RunOutcome::Completed {
            grade_only: true,
            agent_status: 0
        }
    );
    assert_eq!(rust.calls.len(), 3, "one work call in total");
    assert_eq!(
        rust.calls
            .iter()
            .map(|c| c.runner.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "beta", "beta"]
    );
    let wt = "<TREE>/repo/.ai-worktrees/t";
    assert_eq!(rust.calls[2].args[1], wt);
    assert!(
        rust.calls[2]
            .prompt
            .contains("\nISOLATED WORKTREE: this task ran in its own git worktree, ")
    );
    // The worktree is reused (the gate runs before the grade-only check).
    assert!(
        rust.stdout.starts_with(&format!(
            "ai-task: worktree {wt} on branch ai/t (from main)\nGrade-only resume: "
        )),
        "{}",
        rust.stdout
    );
    // The landing: the work the first run left in the worktree is
    // committed on ai/t with the fallback message and its trailer (the
    // report suggests none), the note is in the report and on the entry,
    // and the worktree is removed.
    let note = "**Branch:** ai/t at <SHA> (worktree removed)";
    assert!(
        rust.tree["DONE.md"].ends_with(&format!(
            "**Runner:** alpha\n**Graded by:** beta\n{note}\n**Status:** completed (graded on a later pass; execution not repeated)\n**Result:** `<TREE>/tasks/done/<TS>_t.md`\n\n"
        )),
        "{}",
        rust.tree["DONE.md"]
    );
    assert!(rust.tree["done/<TS>_t.md"].ends_with(&format!("\n\n{note}\n")));
    assert!(rust.tree.contains_key("done/<TS>_t.task.md"));
    let tip = commits.split_once('\n').unwrap().1;
    assert!(tip.starts_with("ai-task: t\n\nAI-Task: t\n\n"), "{commits}");
    assert!(
        commits.ends_with("# files\ndone.txt\nfile.txt\nsub/inner.txt\n"),
        "{commits}"
    );
    // The main tree never had the work, and the worktree is gone.
    assert!(!rx.root().join("repo/done.txt").exists());
    assert!(!rx.root().join("repo/.ai-worktrees/t").exists());
}

/// A proposal launch: the task and the variables it was given.
type Launch = (String, Vec<(String, String)>);

/// Records each proposal launch.
#[derive(Default)]
struct EnvProposals(std::cell::RefCell<Vec<Launch>>);

impl ai_core::run::ProposalLauncher for EnvProposals {
    fn launch(&self, task_name: &str, env: &[(String, String)]) {
        self.0
            .borrow_mut()
            .push((task_name.to_owned(), env.to_vec()));
    }
}

/// An isolated task graded UNSATISFIABLE: its proposal is launched with the
/// run's three exported variables, as bash's `launch_proposal` inherits
/// them.
#[test]
fn proposal_gets_the_worktree_env() {
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Container Path\n/srv/app\n",
        )],
        prepare: repo,
        ..case(
            "# t\n\n## Project\ndemo\n\nGo.\n\n## Acceptance Criteria\n- it works\n",
            vec![
                (0, None, "## Summary\nworked"),
                (
                    0,
                    None,
                    "## Unsatisfiable Criteria\n- x\n\nVERDICT: UNSATISFIABLE",
                ),
            ],
        )
    };
    let (fx, cfg, task) = setup(&c);
    let ctx = support::eval::ctx(&fx, &cfg);
    let notifier = support::run::LogNotifier::default();
    let proposals = EnvProposals::default();
    let deps = ai_core::run::RunDeps {
        notifier: &notifier,
        proposals: &proposals,
        grader: &ai_core::run::grader::InProcess,
        now: &support::run::fixed_now,
        local_time: &support::utc_local,
        project_lock_wait: None,
        checkpoint: &|| {},
    };
    let args = ai_core::run::RunArgs {
        task_file: &task,
        runner_flag: None,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let o = ai_core::run::run(&ctx, &args, &deps, &mut out, &mut err);
    assert_eq!(o, RunOutcome::NeedsReview(Review::Unsatisfiable));
    let repo = std::fs::canonicalize(fx.root().join("repo")).unwrap();
    let want = vec![(
        "t".to_owned(),
        vec![
            (
                "AI_WORKTREE".to_owned(),
                repo.join(".ai-worktrees/t").display().to_string(),
            ),
            (
                "AI_MAIN_WORKDIR".to_owned(),
                fx.root().join("repo").display().to_string(),
            ),
            ("AI_CONTAINER_PATH".to_owned(), "/srv/app".to_owned()),
        ],
    )];
    assert_eq!(proposals.0.take(), want);
}
