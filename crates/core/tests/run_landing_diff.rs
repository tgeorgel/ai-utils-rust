//! `run::run` == bash `ai-task --run` when an isolated task PASSES: the
//! landing (l.1197–1250). Its work is committed on `ai/<key>` with the
//! report's suggested message (or `ai-task: <task>`) and the `AI-Task:`
//! trailer, then the worktree is removed, kept for a sibling of the brief,
//! or kept because git refused; a commit a hook refuses keeps the PASS.
//! The note lands in the result file and on the `DONE.md` entry's
//! `**Branch:**` line.
//!
//! On top of what `run_worktree_diff` compares (output, status, tree, stub
//! calls, notifications, git state, each call's environment), each case
//! compares the branch's commits (`git log --format=%T%n%B`, the tip's
//! files) and what the hooks and the stub recorded: `script/seen` (the
//! state at each agent call, which pins the order), `commit.env` (the
//! `pre-commit` hook) and `teardown.env` (`## Worktree Teardown`).
#[macro_use]
mod support;

use ai_core::run::RunOutcome;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::path::PathBuf;
use support::launcher::{Fixture, GIT_ENV};
use support::run::{Case, Side, bash_side_env, case, rust_side, setup};
use support::wtrun::{PROJECT, branch_commits, call_envs, git_state};

type Response = (i32, Option<&'static str>, &'static str);

/// A report with a suggested commit message, fenced, between two sections.
const WORK: Response = (
    0,
    None,
    "## Summary\nworked\n\n## Suggested Commit Message\n\n```\nfeat: write done.txt\n\nThe task asked for it.\n```\n\n## Notes\nnone\n",
);
/// A report with none.
const WORK_PLAIN: Response = (0, None, "## Summary\nworked\n");
const PASS: Response = (0, None, "- [PASS] done.txt exists: yes\n\nVERDICT: PASS\n");
const NONE: Response = (0, None, "NONE");

const TASK: &str = "# t\n\n## Project\ndemo\n\n## Retries\n1\n\nWrite done.txt.\n\n## Acceptance Criteria\n- done.txt exists\n";
const BRIEF_TASK: &str = "# t\n\n## Project\ndemo\n\n## Brief\n~/briefs/b.md\n\n## Retries\n1\n\nWrite done.txt.\n\n## Acceptance Criteria\n- done.txt exists\n";

const SUGGEST: &str = "default_runner=alpha\nsuggest_enabled=1\n";

/// The stub's hook: call 1 (the work) writes `done.txt` in its working
/// directory, then runs `landing_work` (a case may redefine it after this
/// text). Every call appends to `script/seen` the tip of each `ai/`
/// branch, whether the worktree exists, the `DONE.md` entries and
/// `**Branch:**` lines so far, and what is in `run/`.
macro_rules! hook {
    () => {
        r#"
landing_work() { :; }
landing_graded() { :; }
stub_hook() {
    local root="$stub_dir/.." n
    n=$(ls "$stub_dir/calls" | grep -c '\.prompt$')
    if [ "$n" -eq 1 ]; then
        echo work > "$3/done.txt"
        landing_work "$3"
    fi
    if [ "$n" -eq 2 ]; then landing_graded "$root/tasks/done"/*_t.md; fi
    {
        echo "call $n"
        git -C "$root/repo" for-each-ref --format='  tip: %(refname:short) %(contents:subject)' refs/heads/ai/
        echo "  worktrees: $(ls "$root/repo/.ai-worktrees" 2>/dev/null | tr '\n' ' ')"
        echo "  entries: $(cat "$root/tasks/DONE.md" 2>/dev/null | grep -c '^## ' || true)"
        echo "  branch lines: $(cat "$root/tasks/DONE.md" 2>/dev/null | grep -c '^\*\*Branch:\*\*' || true)"
        echo "  run: $(ls "$root/tasks/run" 2>/dev/null | tr '\n' ' ')"
    } >> "$stub_dir/seen"
}
"#
    };
}

const HOOK: &str = hook!();

/// `$HOME/repo`, base `main`.
fn repo(fx: &Fixture) {
    fx.git_repo("repo");
}

/// Installs `body` as the repository's `name` hook (`core.hooksPath` is
/// the main `.git/hooks`, so it fires in the linked worktrees too).
fn git_hook(fx: &Fixture, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = fx.root().join("repo/.git/hooks").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The files the hooks and the stub write, relative to the fixture root.
const RECORDS: [&str; 3] = ["script/seen", "commit.env", "teardown.env"];

/// Everything one side left behind.
#[derive(Debug, PartialEq, Eq)]
struct All {
    side: Side,
    git: String,
    envs: Vec<String>,
    commits: String,
    records: BTreeMap<String, String>,
}

fn all(fx: &Fixture, side: Side, branch: &str) -> All {
    let records = RECORDS
        .iter()
        .filter_map(|f| {
            std::fs::read_to_string(fx.root().join(f))
                .ok()
                .map(|c| ((*f).to_owned(), support::mask(&c, fx.root())))
        })
        .collect();
    All {
        side,
        git: git_state(fx),
        envs: call_envs(fx),
        commits: branch_commits(fx, branch),
        records,
    }
}

struct Both {
    bash: All,
    rust: All,
    outcome: RunOutcome,
    rx: Fixture,
    bx: Fixture,
}

/// Runs `c` once on each side; `branch` is the one whose commits are
/// compared.
fn sides(c: &Case, branch: &str) -> Both {
    let env = GIT_ENV.to_vec();
    let (bx, _, btask) = setup(c);
    let bash = bash_side_env(&bx, &btask, None, &env);
    let bash = all(&bx, bash, branch);
    let (rx, cfg, rtask) = setup(c);
    let (rust, outcome, proposals) = rust_side(&rx, &cfg, &rtask, None, None);
    assert!(proposals.is_empty());
    let rust = all(&rx, rust, branch);
    Both {
        bash,
        rust,
        outcome,
        rx,
        bx,
    }
}

fn compare(name: &str, c: &Case, branch: &str) -> Both {
    let b = sides(c, branch);
    assert_eq!(b.rust, b.bash, "{name}");
    b
}

/// The result file of the run (`done/<TS>_t.md`), masked.
fn result(side: &Side) -> &str {
    &side.tree["done/<TS>_t.md"]
}

/// The `DONE.md` entry bash writes for a first-run PASS with `note`.
fn done_entry(note: &str) -> String {
    format!(
        "## <TS> - t\n\n**Runner:** alpha\n**Branch:** {note}\n**Status:** completed\n**Result:** `<TREE>/tasks/done/<TS>_t.md`\n\n"
    )
}

/// A completed first run whose note is `note`: in the result file, last,
/// and on the `DONE.md` entry; the task archived.
fn assert_landed(name: &str, b: &Both, note: &str) {
    assert_eq!(
        b.outcome,
        RunOutcome::Completed {
            grade_only: false,
            agent_status: 0
        },
        "{name}"
    );
    let r = &b.rust.side;
    assert_eq!(r.status, 0, "{name}");
    assert!(
        result(r).ends_with(&format!("\n\n**Branch:** {note}\n")),
        "{name}: {}",
        result(r)
    );
    assert_eq!(r.tree["DONE.md"], done_entry(note), "{name}");
    assert!(r.tree.contains_key("done/<TS>_t.task.md"), "{name}");
    assert!(!r.tree.contains_key("run/t.md"), "{name}");
}

const WT: &str = "<TREE>/repo/.ai-worktrees/t";

/// The commit's message comes from the report's
/// `## Suggested Commit Message`, with the trailer; the worktree is
/// removed. Landing runs after the grading and before the `DONE.md` entry,
/// the suggester (whose call gets the exported variables, as bash's does)
/// and the archive.
#[test]
fn landing_removes_worktree() {
    bashref_test!();
    let c = Case {
        config: SUGGEST,
        projects: &[("demo", PROJECT)],
        prepare: repo,
        provider: HOOK,
        ..case(TASK, vec![WORK, PASS, NONE])
    };
    let b = compare("removes", &c, "ai/t");
    assert_landed("removes", &b, "ai/t at <SHA> (worktree removed)");
    let r = &b.rust;
    assert!(
        r.commits
            .contains("\nfeat: write done.txt\n\nThe task asked for it.\n\nAI-Task: t\n\n"),
        "{}",
        r.commits
    );
    assert!(
        r.commits
            .ends_with("# files\ndone.txt\nfile.txt\nsub/inner.txt\n")
    );
    assert_eq!(r.commits.matches("AI-Task:").count(), 1);
    assert!(!b.rx.root().join("repo/.ai-worktrees/t").exists());
    assert!(!r.git.contains("# .ai-worktrees/t"), "{}", r.git);
    assert_eq!(
        r.side.stdout,
        format!(
            "ai-task: worktree {WT} on branch ai/t (from main)\nai-task: suggester proposed no follow-ups for 't'\n"
        )
    );
    assert_eq!(r.side.stderr, "");
    assert_eq!(
        r.side.notifications,
        ["ai-task [alpha]: Task Done t completed successfully."]
    );

    // The order: the grader (call 2) sees nothing landed; the suggester
    // (call 3) sees the commit, the removed worktree, the entry with its
    // note, and the task not yet archived.
    assert_eq!(
        r.records["script/seen"],
        "call 1\n  tip: ai/t init\n  worktrees: t \n  entries: 0\n  branch lines: 0\n  run: t.md t.state \n\
         call 2\n  tip: ai/t init\n  worktrees: t \n  entries: 0\n  branch lines: 0\n  run: t.md t.state \n\
         call 3\n  tip: ai/t feat: write done.txt\n  worktrees: \n  entries: 1\n  branch lines: 1\n  run: t.md t.state \n"
    );
    // The suggester's call: the three variables, as bash exported them;
    // its prompt quotes the result file, note included.
    assert_eq!(r.envs.len(), 3);
    assert_eq!(
        r.envs[2],
        format!(
            "AI_WORKTREE={WT}\nAI_MAIN_WORKDIR=<TREE>/repo\nAI_CONTAINER_PATH=\nAI_RUNNER<unset>\n"
        )
    );
    assert!(
        r.side.calls[2]
            .prompt
            .contains("**Branch:** ai/t at <SHA> (worktree removed)")
    );
}

/// No suggested message: `ai-task: <task>`, then the trailer.
#[test]
fn landing_fallback_message() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: repo,
        provider: HOOK,
        ..case(TASK, vec![WORK_PLAIN, PASS])
    };
    let b = compare("fallback", &c, "ai/t");
    assert_landed("fallback", &b, "ai/t at <SHA> (worktree removed)");
    let commits = &b.rust.commits;
    let tip = commits.split_once('\n').unwrap().1;
    assert!(tip.starts_with("ai-task: t\n\nAI-Task: t\n\n"), "{commits}");
}

/// Another task of the brief is still queued: the worktree stays for it,
/// clean and with no owner, so that task can claim it.
fn sibling_queued(fx: &Fixture) {
    repo(fx);
    std::fs::write(
        fx.tasks().join("inbox/s.md"),
        "# s\n\n## Project\ndemo\n\n## Brief\n~/briefs/b.md\n\nNext step.\n",
    )
    .unwrap();
}

#[test]
fn landing_keeps_worktree_for_siblings() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: sibling_queued,
        provider: HOOK,
        ..case(BRIEF_TASK, vec![WORK, PASS])
    };
    let b = compare("siblings", &c, "ai/b");
    assert_landed(
        "siblings",
        &b,
        "ai/b at <SHA> (worktree kept for 1 more task(s) of the brief)",
    );
    let r = &b.rust;
    assert!(r.commits.contains("\nAI-Task: t\n"), "{}", r.commits);
    assert!(b.rx.root().join("repo/.ai-worktrees/b/done.txt").is_file());
    assert!(
        r.git.contains("# .ai-worktrees/b\nai-owner: none\n"),
        "{}",
        r.git
    );
}

/// The owner is cleared once the work is committed: the shared worktree is
/// clean and free for the brief's next task.
#[test]
fn owner_cleared_after_landing() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            sibling_queued(fx);
            // A stale owner from an earlier attempt of this task.
            let repo = fx.root().join("repo");
            support::gitrepo::add_ai_worktree(&repo, "b");
            std::fs::write(repo.join(".git/worktrees/b/ai-owner"), "t\n").unwrap();
        },
        provider: HOOK,
        ..case(BRIEF_TASK, vec![WORK, PASS])
    };
    let b = compare("owner_cleared", &c, "ai/b");
    let r = &b.rust;
    assert!(
        r.git
            .contains("# .ai-worktrees/b\nai-owner: none\nai-setup-done: \"\"\n"),
        "{}",
        r.git
    );
    let ctx = support::eval::ctx(&b.rx, "default_runner=alpha\n");
    assert_eq!(
        ai_core::worktree::worktree_blocker(&ctx.tree, &b.rx.tasks().join("inbox/s.md"), &ctx.home),
        None
    );
}

/// A failing `## Worktree Teardown` is a warning, prefixed `ai-task: ` on
/// stderr, and the worktree is removed anyway.
#[test]
fn landing_teardown_warning() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Worktree Teardown\n```\necho tearing down\nexit 4\n```\n",
        )],
        prepare: repo,
        provider: HOOK,
        ..case(TASK, vec![WORK, PASS])
    };
    let b = compare("teardown_warning", &c, "ai/t");
    assert_landed("teardown_warning", &b, "ai/t at <SHA> (worktree removed)");
    assert_eq!(
        b.rust.side.stderr,
        format!(
            "ai-task: tearing down\nai-task: warning: ## Worktree Teardown of project 'demo' failed (exit 4) in {WT}; removing it anyway\n"
        )
    );
    assert!(!b.rx.root().join("repo/.ai-worktrees/t").exists());
}

/// The `pre-commit` hook (through `worktree_commit`) and the
/// `## Worktree Teardown` (through `worktree_remove`) see the three
/// variables bash exported. The hook also records that the `DONE.md`
/// entry is not written yet and the task is still in `run/`.
#[test]
fn landing_env_reaches_hooks() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Container Path\n`/srv/app/`\n\n## Worktree Teardown\nprintf '%s\\n' \"AI_WORKTREE=${AI_WORKTREE-<unset>}\" \"AI_MAIN_WORKDIR=${AI_MAIN_WORKDIR-<unset>}\" \"AI_CONTAINER_PATH=${AI_CONTAINER_PATH-<unset>}\" \"AI_CONTAINER_WORKTREE=${AI_CONTAINER_WORKTREE-<unset>}\" > \"$AI_MAIN_WORKDIR/../teardown.env\"\n",
        )],
        prepare: |fx| {
            repo(fx);
            git_hook(
                fx,
                "pre-commit",
                r#"#!/bin/bash
root="${AI_MAIN_WORKDIR:?}/.."
{
    printf '%s\n' "AI_WORKTREE=${AI_WORKTREE-<unset>}" "AI_MAIN_WORKDIR=${AI_MAIN_WORKDIR-<unset>}" "AI_CONTAINER_PATH=${AI_CONTAINER_PATH-<unset>}"
    echo "entries: $(cat "$root/tasks/DONE.md" 2>/dev/null | grep -c '^## ' || true)"
    echo "run: $(ls "$root/tasks/run" | tr '\n' ' ')"
} > "$root/commit.env"
"#,
            );
        },
        provider: HOOK,
        ..case(TASK, vec![WORK, PASS])
    };
    let b = compare("env_hooks", &c, "ai/t");
    assert_landed("env_hooks", &b, "ai/t at <SHA> (worktree removed)");
    let r = &b.rust.records;
    assert_eq!(
        r["commit.env"],
        format!(
            "AI_WORKTREE={WT}\nAI_MAIN_WORKDIR=<TREE>/repo\nAI_CONTAINER_PATH=/srv/app/\nentries: 0\nrun: t.md t.state \n"
        )
    );
    assert_eq!(
        r["teardown.env"],
        format!(
            "AI_WORKTREE={WT}\nAI_MAIN_WORKDIR=<TREE>/repo\nAI_CONTAINER_PATH=/srv/app/\nAI_CONTAINER_WORKTREE=/srv/app/.ai-worktrees/t\n"
        )
    );
}

/// A `pre-commit` hook says no: the task stays PASSED and is archived, the
/// worktree is kept dirty with its owner, and a critical notification
/// says where the work is.
#[test]
fn commit_refused_keeps_pass() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            git_hook(fx, "pre-commit", "#!/bin/bash\necho no >&2\nexit 1\n");
        },
        provider: HOOK,
        ..case(TASK, vec![WORK, PASS])
    };
    let b = compare("commit_refused", &c, "ai/t");
    let note = format!("ai/t NOT COMMITTED (commit refused); the work is uncommitted in {WT}");
    assert_landed("commit_refused", &b, &note);
    let r = &b.rust;
    assert_eq!(r.side.stderr, "");
    assert_eq!(
        r.side.notifications,
        [
            format!(
                "-u critical ai-task [alpha]: Commit Refused t passed, but its commit on ai/t was refused. The work is in {WT}."
            ),
            "ai-task [alpha]: Task Done t completed successfully.".to_owned(),
        ]
    );
    assert!(
        r.git
            .contains("# .ai-worktrees/t\nA  done.txt\nai-owner: \"t\\n\"\n"),
        "{}",
        r.git
    );
    assert!(!r.commits.contains("AI-Task:"), "{}", r.commits);
}

/// What `## Worktree Setup` left untracked is not committed, and does not
/// keep the worktree from being removed.
#[test]
fn setup_artefact_not_committed() {
    bashref_test!();
    let c = Case {
        projects: &[(
            "demo",
            "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Worktree Setup\nmkdir -p vendor/lib\necho dep > vendor/lib/dep.txt\n",
        )],
        prepare: repo,
        provider: HOOK,
        ..case(TASK, vec![WORK, PASS])
    };
    let b = compare("setup_artefact", &c, "ai/t");
    assert_landed("setup_artefact", &b, "ai/t at <SHA> (worktree removed)");
    let commits = &b.rust.commits;
    assert!(
        commits.ends_with("# files\ndone.txt\nfile.txt\nsub/inner.txt\n"),
        "{commits}"
    );
    assert!(!b.rx.root().join("repo/.ai-worktrees/t").exists());
}

/// Makes the directories under `<root>/repo` writable again when dropped,
/// so the temporary fixture can be deleted.
struct Unlock(PathBuf);

impl Drop for Unlock {
    fn drop(&mut self) {
        let _ = std::process::Command::new("chmod")
            .args(["-R", "u+w"])
            .arg(&self.0)
            .status();
    }
}

fn unlock(fx: &Fixture) -> Unlock {
    Unlock(fx.root().join("repo"))
}

/// The work leaves a committed file in a directory nobody may write to:
/// git refuses the removal, so the worktree is kept and git's refusal is
/// printed. Non-root only: root deletes it anyway.
const LOCKED: &str = concat!(
    hook!(),
    r#"
landing_work() {
    mkdir "$1/locked"
    echo x > "$1/locked/f.txt"
    chmod 555 "$1/locked"
}
"#
);

fn remove_refused_case() -> Case {
    Case {
        projects: &[("demo", PROJECT)],
        prepare: repo,
        provider: LOCKED,
        ..case(TASK, vec![WORK, PASS])
    }
}

fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

#[test]
fn landing_remove_refused() {
    bashref_test!();
    if is_root() {
        eprintln!("skipped: running as root, the file can be deleted");
        return;
    }
    let b = sides(&remove_refused_case(), "ai/t");
    let (_ub, _ur) = (unlock(&b.bx), unlock(&b.rx));
    assert_eq!(b.rust, b.bash, "remove_refused");
    assert_landed(
        "remove_refused",
        &b,
        &format!("ai/t at <SHA> (worktree kept: {WT})"),
    );
}

/// The same, on the Rust side only, so it runs wherever the tests do.
#[test]
fn landing_remove_refused_rust() {
    if is_root() {
        eprintln!("skipped: running as root, the file can be deleted");
        return;
    }
    let (rx, cfg, rtask) = setup(&remove_refused_case());
    let _u = unlock(&rx);
    let (mut side, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    // macOS: the temporary directory is reached through `/var`, the
    // worktree path git reports through `/private/var`.
    let unprivate = |s: &str| s.replace("/private<TREE>", "<TREE>");
    side.stderr = unprivate(&side.stderr);
    for v in side.tree.values_mut() {
        *v = unprivate(v);
    }
    let note = format!("ai/t at <SHA> (worktree kept: {WT})");
    assert!(
        result(&side).ends_with(&format!("\n\n**Branch:** {note}\n")),
        "{}",
        result(&side)
    );
    assert_eq!(side.tree["DONE.md"], done_entry(&note));
    assert!(
        side.stderr.starts_with(&format!(
            "ai-task: could not remove worktree {WT} (git exit "
        )),
        "{}",
        side.stderr
    );
    assert!(side.stderr.lines().all(|l| l.starts_with("ai-task: ")));
    assert!(rx.root().join("repo/.ai-worktrees/t/locked/f.txt").exists());
}

/// A `post-commit` hook deletes the branch: the commit succeeded, but
/// `git rev-parse --short HEAD` then fails, and bash's `set -e` stops
/// there (a plain assignment): no note, no `DONE.md` entry, the task left
/// in `run/`.
#[test]
fn head_unreadable_after_commit_aborts() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            git_hook(
                fx,
                "post-commit",
                "#!/bin/bash\ngit update-ref -d \"$(git symbolic-ref HEAD)\"\n",
            );
        },
        provider: HOOK,
        ..case(TASK, vec![WORK, PASS])
    };
    let b = compare_abort(
        "head_unreadable",
        &c,
        &["fatal: Needed a single revision"],
        128,
    );
    let r = &b.rust.side;
    assert!(r.tree.contains_key("run/t.md"));
    assert!(!r.tree.contains_key("DONE.md"));
    assert!(!result(r).contains("**Branch:**"));
    assert!(r.notifications.is_empty());
}

/// Both sides stop where bash's `set -e` stops, exiting with the failing
/// command's `status`: equal but for stderr, which holds each of `needles`
/// on both, the Rust side's ending in its `ai-task: ` line. Nothing is
/// archived or notified.
fn compare_abort(name: &str, c: &Case, needles: &[&str], status: i32) -> Both {
    let mut b = sides(c, "ai/t");
    for s in [&b.bash.side.stderr, &b.rust.side.stderr] {
        for n in needles {
            assert!(s.contains(n), "{name}: {s}");
        }
    }
    let last = b.rust.side.stderr.lines().last().unwrap_or_default();
    assert!(last.starts_with("ai-task: "), "{name}: {last}");
    b.bash.side.stderr.clear();
    b.rust.side.stderr.clear();
    assert_eq!(b.rust, b.bash, "{name}");
    assert!(
        matches!(b.outcome, RunOutcome::Aborted { .. }),
        "{name}: {:?}",
        b.outcome
    );
    let r = &b.rust.side;
    assert_eq!(r.status, status, "{name}");
    assert!(r.tree.contains_key("run/t.md"), "{name}");
    assert!(!r.tree.contains_key("done/<TS>_t.task.md"), "{name}");
    assert!(r.notifications.is_empty(), "{name}");
    b
}

/// The result file is gone when the landing reads its suggested message:
/// awk cannot open it, which stops bash before the commit.
#[test]
fn report_gone_aborts() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: repo,
        provider: concat!(hook!(), "\nlanding_graded() { mv \"$1\" \"$1.gone\"; }\n"),
        ..case(TASK, vec![WORK, PASS])
    };
    let b = compare_abort("report_gone", &c, &["cannot open file", "_t.md"], 2);
    let r = &b.rust;
    assert!(r.side.tree.contains_key("done/<TS>_t.md.gone"));
    assert!(!r.side.tree.contains_key("DONE.md"));
    assert!(!r.commits.contains("AI-Task:"), "{}", r.commits);
    assert!(
        r.git
            .contains("# .ai-worktrees/t\n?? done.txt\nai-owner: \"t\\n\"\n"),
        "{}",
        r.git
    );
}

/// The result file is a directory: gawk skips it with a warning, so the
/// commit takes the fallback message and the worktree is removed; then the
/// note cannot be appended, which stops bash.
#[test]
fn report_a_directory_aborts_after_landing() {
    bashref_test!();
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: repo,
        provider: concat!(hook!(), "\nlanding_graded() { rm \"$1\"; mkdir \"$1\"; }\n"),
        ..case(TASK, vec![WORK, PASS])
    };
    let b = compare_abort(
        "report_a_directory",
        &c,
        &["is a directory: skipped", "Is a directory"],
        1,
    );
    let r = &b.rust;
    assert!(!r.side.tree.contains_key("DONE.md"));
    let tip = r.commits.split_once('\n').unwrap().1;
    assert!(
        tip.starts_with("ai-task: t\n\nAI-Task: t\n\n"),
        "{}",
        r.commits
    );
    assert!(!b.rx.root().join("repo/.ai-worktrees/t").exists());
}

/// The isolation gate's checkpoints for a first run (the worktree key,
/// whose slug git checks; one base ref, the ensure, the base record, the
/// claim, the setup).
const ISOLATE: usize = 6;
/// Load, isolate, alias, the work phase (prompt, call, auth, limit, empty
/// check, body), the grader's call and the grading's return.
const UNTIL_GRADED: usize = 1 + ISOLATE + 1 + 6 + 2;

/// An isolated PASS checkpoints after every child of the gate and of the
/// landing (the commit, `rev-parse`, the sibling keys, whose slugs git
/// checks, the removal), all before `DONE.md`,
/// then after the closing notification.
#[test]
fn checkpoint_pins_isolate_and_land() {
    use support::run::{before_then, checkpoints};
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: repo,
        provider: HOOK,
        ..case(TASK, vec![WORK, PASS])
    };
    let (o, seen) = checkpoints(&c);
    assert_eq!(
        o,
        RunOutcome::Completed {
            grade_only: false,
            agent_status: 0
        }
    );
    assert_eq!(seen, before_then(UNTIL_GRADED + 4, &[(true, false)]));
}

/// A refused commit: the commit's checkpoint, then the Commit Refused
/// notification's, both before `DONE.md`; then the closing notification's.
#[test]
fn checkpoint_pins_commit_refused() {
    use support::run::{before_then, checkpoints};
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: |fx| {
            repo(fx);
            git_hook(fx, "pre-commit", "#!/bin/bash\necho no >&2\nexit 1\n");
        },
        provider: HOOK,
        ..case(TASK, vec![WORK, PASS])
    };
    let (o, seen) = checkpoints(&c);
    assert_eq!(
        o,
        RunOutcome::Completed {
            grade_only: false,
            agent_status: 0
        }
    );
    assert_eq!(seen, before_then(UNTIL_GRADED + 2, &[(true, false)]));
}
