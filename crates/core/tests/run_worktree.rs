//! The run's isolation gate, rewritten prompt and exported environment,
//! Rust side only (macOS and Linux): the shared-project prompt is
//! unchanged, the isolated prompt is the reference text, and each new
//! `set -e` stop is an `Aborted` outcome. `run_worktree_diff.rs` proves the
//! same cases against bash.
#[macro_use]
mod support;

use ai_core::ctx::Ctx;
use ai_core::prompt::work_prompt;
use ai_core::providers::load_provider;
use ai_core::run::{Deferral, Isolated, Review, RunOutcome};
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};
use support::eval::ctx;
use support::launcher::Fixture;
use support::run::{CONFIG, Case, RUNNER, case, rust_side, setup};
use support::wtrun::{PROJECT, call_envs, git_state};

const TASK: &str = "# t\n\n## Project\ndemo\n\n## Retries\n1\n\nEdit ~/repo/file.txt.\n";

fn killed() -> Vec<(i32, Option<&'static str>, &'static str)> {
    vec![(137, None, "")]
}

fn repo(fx: &Fixture) {
    fx.git_repo("repo");
}

fn reference() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/ai-task"),
    )
    .expect("read reference ai-task")
}

/// The text between `start` (excluded) and the first `end` after it.
fn between<'a>(s: &'a str, start: &str, end: &str) -> &'a str {
    let from = s.find(start).unwrap_or_else(|| panic!("{start:?}")) + start.len();
    let len = s[from..].find(end).unwrap_or_else(|| panic!("{end:?}"));
    &s[from..from + len]
}

/// `PREAMBLE="…"`: the raw source text.
fn ref_preamble() -> String {
    between(&reference(), "        PREAMBLE=\"", "\"\n").to_owned()
}

/// The ISOLATED WORKTREE paragraph (l.836–837) with its variables and, when
/// `container` is given as `(path, path in the worktree)`, the container
/// note (l.832) substituted.
fn ref_isolated(wt: &str, branch: &str, main: &str, container: Option<(&str, &str)>) -> String {
    let script = reference();
    let para = format!(
        "ISOLATED WORKTREE:{}",
        between(&script, "ISOLATED WORKTREE:", "\"\n")
    );
    let note = match container {
        None => String::new(),
        Some((path, cwt)) => between(&script, "CONTAINER_NOTE=\" Inside", "\"\n")
            .replace("$CONTAINER_PATH", path)
            .replace("$CONTAINER_WT", cwt),
    };
    let note = if note.is_empty() {
        note
    } else {
        format!(" Inside{note}")
    };
    para.replace("$WORKTREE_BRANCH", branch)
        .replace("$WORKTREE", wt)
        .replace("$MAIN_WORKDIR", main)
        .replace("${CONTAINER_NOTE}", &note)
}

fn rust_ctx(fx: &Fixture) -> (Ctx, String) {
    let cfg = fx.config(CONFIG);
    fx.script_provider(RUNNER);
    (ctx(fx, &cfg), cfg)
}

fn prompt_of(
    ctx: &Ctx,
    task: &Path,
    project: &str,
    iso: Option<&Isolated>,
) -> (String, Option<PathBuf>) {
    let provider = load_provider(
        RUNNER,
        ctx.providers_dir.as_deref(),
        &ctx.cfg,
        ctx.cli_path.as_deref(),
    )
    .unwrap();
    let mut err = Vec::new();
    work_prompt(ctx, task, project, provider.as_ref(), iso, &mut err).unwrap()
}

/// A shared project's prompt is the 1b-2 prompt: preamble, PROJECT
/// CONTEXT, provider extra, task text; no ISOLATED paragraph, the main
/// working directory, and no exported variable on the agent call.
#[test]
fn shared_project_prompt_unchanged() {
    let fx = Fixture::new();
    let (ctx, _) = rust_ctx(&fx);
    let wd = fx.root().join("wd");
    std::fs::create_dir_all(&wd).unwrap();
    let projects = fx.tasks().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(
        projects.join("p.md"),
        format!(
            "# p\n\n## Working Directory\n{}\n\n## Isolation\nshared\n",
            wd.display()
        ),
    )
    .unwrap();
    let task = fx.task("t", "# t\n\n## Project\np\n\nEdit the file.\n", 1_000);
    let (p, workdir) = prompt_of(&ctx, &task, "p", None);
    let context = between(&reference(), "PREAMBLE=\"$PREAMBLE\n\n", "\"\n")
        .replace("$PROJECTS_DIR", &projects.to_string_lossy())
        .replace("${PROJECT}", "p");
    assert_eq!(
        p,
        format!(
            "{}\n\n{context}\n\nextra for t.md\n\n# t\n\n## Project\np\n\nEdit the file.",
            ref_preamble()
        )
    );
    assert_eq!(workdir, Some(wd));

    // The whole run: the agent call sees none of the three variables.
    let c = Case {
        projects: &[("demo", "# demo\n\n## Isolation\nshared\n")],
        ..case(TASK, killed())
    };
    let (rx, cfg, rtask) = setup(&c);
    let (side, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert_eq!(
        outcome,
        RunOutcome::Deferred(Deferral::Interrupted { status: 137 })
    );
    assert!(!side.calls[0].prompt.contains("ISOLATED WORKTREE"));
    assert_eq!(side.stdout, "");
    let envs = call_envs(&rx);
    assert_eq!(
        envs,
        [
            "AI_WORKTREE<unset>\nAI_MAIN_WORKDIR<unset>\nAI_CONTAINER_PATH<unset>\nAI_RUNNER<unset>\n"
        ]
    );
}

/// The isolated prompt against the reference text: task paths rewritten,
/// the paragraph after PROJECT CONTEXT and before the provider extra, the
/// container note, the worktree as working directory.
#[test]
fn isolated_prompt_matches_reference() {
    let fx = Fixture::new();
    let (ctx, _) = rust_ctx(&fx);
    let repo = fx.git_repo("repo");
    let wt = support::gitrepo::add_ai_worktree(&repo, "k");
    let projects = fx.tasks().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(
        projects.join("demo.md"),
        format!(
            "# demo\n\n## Working Directory\n{}\n\n## Isolation\nworktree\n",
            repo.display()
        ),
    )
    .unwrap();
    let task = fx.task(
        "t",
        &format!(
            "# t\n\n## Project\ndemo\n\nEdit {}/file.txt and /srv/app/x.",
            repo.display()
        ),
        1_000,
    );
    let iso = Isolated {
        worktree: wt.clone(),
        branch: "ai/k".into(),
        key: "k".into(),
        main_workdir: repo.clone(),
        container_path: "/srv/app".into(),
        project: "demo".into(),
    };
    let (p, workdir) = prompt_of(&ctx, &task, "demo", Some(&iso));
    let context = between(&reference(), "PREAMBLE=\"$PREAMBLE\n\n", "\"\n")
        .replace("$PROJECTS_DIR", &projects.to_string_lossy())
        .replace("${PROJECT}", "demo");
    let (w, r) = (wt.display().to_string(), repo.display().to_string());
    let para = ref_isolated(
        &w,
        "ai/k",
        &r,
        Some(("/srv/app", "/srv/app/.ai-worktrees/k")),
    );
    assert_eq!(
        p,
        format!(
            "{}\n\n{context}\n\n{para}\n\nextra for t.md\n\n# t\n\n## Project\ndemo\n\nEdit {w}/file.txt and /srv/app/.ai-worktrees/k/x.",
            ref_preamble()
        )
    );
    assert_eq!(workdir, Some(wt.clone()));
    assert_eq!(
        iso.env(),
        [
            ("AI_WORKTREE".to_owned(), w.clone()),
            ("AI_MAIN_WORKDIR".to_owned(), r.clone()),
            ("AI_CONTAINER_PATH".to_owned(), "/srv/app".to_owned()),
        ]
    );

    // No container path: no note.
    let iso = Isolated {
        container_path: String::new(),
        ..iso
    };
    let (p, _) = prompt_of(&ctx, &task, "demo", Some(&iso));
    assert!(p.contains(&ref_isolated(&w, "ai/k", &r, None)));
    assert!(!p.contains("Inside a container"));
}

#[test]
fn first_run_creates_worktree() {
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: repo,
        ..case(TASK, killed())
    };
    let (rx, cfg, rtask) = setup(&c);
    let (side, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert_eq!(
        outcome,
        RunOutcome::Deferred(Deferral::Interrupted { status: 137 })
    );
    let top = std::fs::canonicalize(rx.root().join("repo")).unwrap();
    let wt = top.join(".ai-worktrees/t");
    assert!(wt.join("file.txt").is_file());
    let main = rx.root().join("repo");
    assert!(
        side.stdout.ends_with("on branch ai/t (from main)\n"),
        "{}",
        side.stdout
    );
    let envs = call_envs(&rx);
    assert_eq!(envs.len(), 1);
    let m = |p: &Path| support::mask(&p.to_string_lossy(), rx.root());
    assert_eq!(
        envs[0],
        format!(
            "AI_WORKTREE={}\nAI_MAIN_WORKDIR={}\nAI_CONTAINER_PATH=\nAI_RUNNER<unset>\n",
            m(&wt),
            m(&main)
        )
    );
    let git = git_state(&rx);
    assert!(git.contains("branch.ai/t.aibase main\n"), "{git}");
    assert!(git.contains("ai-owner: \"t\\n\""), "{git}");
}

/// `<dir>/t.md/t.md` is a non-empty directory: `mv` into `<dir>/` fails.
fn blocked_dest(fx: &Fixture, dir: &str) {
    let d = fx.tasks().join(dir).join("t.md/t.md");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("x"), "").unwrap();
}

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
    let c = Case {
        projects: &[("demo", PROJECT)],
        prepare: sibling_holds,
        ..case(BRIEF_TASK, killed())
    };
    let (rx, cfg, rtask) = setup(&c);
    let (side, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert_eq!(
        outcome,
        RunOutcome::Deferred(Deferral::WorktreeHeld {
            owner: "sibling".into()
        })
    );
    assert_eq!(
        side.stdout,
        "ai-task: t deferred: ai/b holds uncommitted work of sibling\n"
    );
    assert!(side.tree.contains_key("inbox/t.md"));
    assert!(side.calls.is_empty());
    assert!(side.notifications.is_empty());
}

const SETUP_FAILS: &str = "# demo\n\n## Working Directory\n~/repo\n\n## Isolation\nworktree\n\n## Worktree Setup\nexit 3\n";

#[test]
fn setup_failure_defers() {
    let c = Case {
        projects: &[("demo", SETUP_FAILS)],
        prepare: repo,
        ..case(TASK, killed())
    };
    let (rx, cfg, rtask) = setup(&c);
    let (side, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert_eq!(outcome, RunOutcome::Deferred(Deferral::WorktreeSetupFailed));
    assert!(side.tree.contains_key("inbox/t.md"));
    assert_eq!(side.notifications.len(), 1);
    assert!(side.calls.is_empty());
}

/// Each new `set -e` stop: the requeue of each new deferral, and the
/// refusal's move to `review/`.
#[test]
fn requeue_and_review_move_failures_abort() {
    let cases: [(&str, Case, &str); 3] = [
        (
            "held",
            Case {
                projects: &[("demo", PROJECT)],
                prepare: |fx| {
                    sibling_holds(fx);
                    blocked_dest(fx, "inbox");
                },
                ..case(BRIEF_TASK, killed())
            },
            "holds uncommitted work of sibling",
        ),
        (
            "setup",
            Case {
                projects: &[("demo", SETUP_FAILS)],
                prepare: |fx| {
                    repo(fx);
                    blocked_dest(fx, "inbox");
                },
                ..case(TASK, killed())
            },
            "## Worktree Setup failed",
        ),
        (
            "refuse",
            Case {
                projects: &[("demo", "# demo\n\n## Isolation\nworktree\n")],
                prepare: |fx| {
                    repo(fx);
                    blocked_dest(fx, "review");
                },
                ..case(TASK, killed())
            },
            "has no ## Working Directory",
        ),
    ];
    for (name, c, logged) in cases {
        let (rx, cfg, rtask) = setup(&c);
        let (side, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
        assert!(
            matches!(outcome, RunOutcome::Aborted { .. }),
            "{name}: {outcome:?}"
        );
        assert_eq!(side.status, 1, "{name}");
        // The setup's own failure line comes first.
        let last = side.stderr.lines().last().unwrap_or_default();
        assert!(last.starts_with("ai-task: "), "{name}: {}", side.stderr);
        assert!(side.stderr.contains("t.md"), "{name}: {}", side.stderr);
        assert_eq!(side.stdout, "", "{name}");
        assert!(side.notifications.is_empty(), "{name}");
        assert!(side.calls.is_empty(), "{name}");
        assert!(side.tree.contains_key("run/t.md"), "{name}");
        assert!(side.tree["DONE.md"].contains(logged), "{name}");
    }
}

#[test]
fn refusal_reason_is_the_outcome() {
    let c = Case {
        projects: &[("demo", "# demo\n\n## Isolation\nworktree\n")],
        prepare: repo,
        ..case(TASK, killed())
    };
    let (rx, cfg, rtask) = setup(&c);
    let (side, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert_eq!(
        outcome,
        RunOutcome::NeedsReview(Review::IsolationRefused(
            "project 'demo' has no ## Working Directory".into()
        ))
    );
    assert!(side.tree.contains_key("review/t.md"));
    assert!(side.calls.is_empty());
}

/// The suggester's agent call gets the exported variables too, after the
/// landing removed the worktree they name (`run_landing_diff` compares it
/// with bash).
#[test]
fn suggester_call_gets_env() {
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=1\n",
        projects: &[("demo", PROJECT)],
        prepare: repo,
        ..case(
            "# t\n\n## Project\ndemo\n\n## Retries\n0\n\nGo.\n",
            vec![(0, None, "## Summary\nworked"), (0, None, "NONE")],
        )
    };
    let (rx, cfg, rtask) = setup(&c);
    let (_, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    let envs = call_envs(&rx);
    assert_eq!(envs.len(), 2, "work call and suggester call");
    assert_eq!(envs[0], envs[1]);
    assert!(envs[1].starts_with("AI_WORKTREE="), "{}", envs[1]);
    assert!(envs[1].contains("/repo/.ai-worktrees/t\n"), "{}", envs[1]);
}
