//! `eval::evaluate` with a worktree == bash `ai-eval` with `AI_WORKTREE`
//! set (l.160–192, 207–260, 289, 349, 380–405): the task is read from a
//! rewritten copy, the test commands run from inside the worktree, and the
//! grader gets the ISOLATED WORKTREE note and starts in the worktree.
//!
//! Each side gets its own fixture, so the worktree inputs are built per
//! fixture: `<root>/repo` is the main working directory and
//! `<root>/repo/.ai-worktrees/t` the worktree (plain directories: grading
//! needs no git).
#[macro_use]
mod support;

use ai_core::eval::WorktreeInputs;
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};
use support::eval::{Case, Inv, Outcome, Setup, bash_on_env, rust_on, setup};
use support::launcher::Fixture;

const WT: &str = "<TREE>/repo/.ai-worktrees/t";
const PASS: &str = "- [PASS] it works: yes\n\nVERDICT: PASS\n";

/// How a case builds its worktree inputs from a fixture root.
struct Wt {
    /// The worktree, relative to the root.
    worktree: &'static str,
    /// The main working directory, relative to the root; `None` is unset.
    main: Option<&'static str>,
    container: &'static str,
}

const DEFAULT_WT: Wt = Wt {
    worktree: "repo/.ai-worktrees/t",
    main: Some("repo"),
    container: "",
};

impl Wt {
    fn inputs(&self, root: &Path) -> WorktreeInputs {
        WorktreeInputs {
            worktree: root.join(self.worktree),
            main_workdir: self.main.map(|m| root.join(m)).unwrap_or_default(),
            container_path: self.container.to_owned(),
        }
    }
}

/// The main tree and its worktree, each with a `marker.txt` naming it.
fn trees(fx: &Fixture) {
    let main = fx.root().join("repo");
    let wt = main.join(".ai-worktrees/t");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(main.join("marker.txt"), "main\n").unwrap();
    std::fs::write(wt.join("marker.txt"), "worktree\n").unwrap();
}

/// A stub grader answering PASS, on top of [`trees`].
fn trees_and_grader(fx: &Fixture) {
    trees(fx);
    fx.script_provider("stub");
    fx.respond(1, 0, None, PASS);
}

struct Twin {
    bash: Outcome,
    rust: Outcome,
    bash_s: Setup,
    rust_s: Setup,
}

impl Twin {
    fn agreed(&self) -> &Outcome {
        assert_eq!(self.rust, self.bash);
        &self.bash
    }
}

/// `case` on both sides with `wt`'s inputs; bash gets a private `TMPDIR`
/// (`<root>/tmp`), so what its `mktemp` leaves behind can be checked.
fn twin(case: &Case, wt: &Wt) -> Twin {
    let side = |rust: bool| {
        let s = setup(case);
        let inputs = wt.inputs(s.fx.root());
        let inv = Inv {
            worktree: Some(&inputs),
            ..case.inv
        };
        let o = if rust {
            rust_on(&s, &inv)
        } else {
            let tmp = s.fx.root().join("tmp");
            std::fs::create_dir_all(&tmp).unwrap();
            let tmp = tmp.to_string_lossy().into_owned();
            bash_on_env(&s, &inv, &[("TMPDIR", &tmp)])
        };
        (s, o)
    };
    let (bash_s, bash) = side(false);
    let (rust_s, rust) = side(true);
    Twin {
        bash,
        rust,
        bash_s,
        rust_s,
    }
}

fn failed(cmd: &str, exit: i32, output: &str) -> Option<String> {
    Some(format!(
        "## Test Results\n\nCommand failed (exit {exit}):\n```\n{cmd}\n```\n\nOutput:\n```\n{output}\n```\n\nVERDICT: FAIL\n"
    ))
}

fn outcome(code: i32, report: Option<String>) -> Outcome {
    Outcome {
        code,
        report,
        stderr: String::new(),
        calls: Vec::new(),
    }
}

#[test]
fn test_commands_run_in_worktree() {
    bashref_test!();
    let case = Case {
        prepare: &trees,
        ..Case::new(
            "",
            "# t\n\n## Test Command\npwd; echo \"$PWD\"\ncat marker.txt\necho \"${AI_WORKTREE-unset}\"; exit 3\n",
        )
    };
    let t = twin(&case, &DEFAULT_WT);
    assert_eq!(
        *t.agreed(),
        outcome(
            1,
            failed(
                "echo \"${AI_WORKTREE-unset}\"; exit 3",
                3,
                &format!("{WT}\n{WT}\nworktree\n{WT}")
            )
        )
    );

    // Through a symlink: `cd` keeps the logical path, which `pwd` prints.
    // The leftover of a section ending in a backslash runs there too.
    let linked = |fx: &Fixture| {
        trees(fx);
        std::os::unix::fs::symlink(fx.root().join("repo"), fx.root().join("link")).unwrap();
    };
    let case = Case {
        prepare: &linked,
        ..Case::new(
            "",
            "# t\n\n## Test Command\npwd; cat marker.txt; \\\nexit 4 \\\n",
        )
    };
    let wt = Wt {
        worktree: "link/.ai-worktrees/t",
        ..DEFAULT_WT
    };
    let t = twin(&case, &wt);
    assert_eq!(
        *t.agreed(),
        outcome(
            1,
            failed(
                "pwd; cat marker.txt; exit 4 ",
                4,
                "<TREE>/link/.ai-worktrees/t\nworktree"
            )
        )
    );
}

#[test]
fn test_command_paths_rewritten() {
    bashref_test!();
    let case = Case {
        prepare: &trees,
        ..Case::new(
            "",
            "# t\n\n## Test Command\ncat @ROOT@/repo/marker.txt ~/repo/marker.txt @ROOT@/repo-old/x 2>&1; exit 5\n",
        )
    };
    let t = twin(&case, &DEFAULT_WT);
    let cmd = format!("cat {WT}/marker.txt {WT}/marker.txt <TREE>/repo-old/x 2>&1; exit 5");
    let o = t.agreed();
    assert_eq!(o.code, 1);
    let report = o.report.as_deref().unwrap();
    assert!(
        report.starts_with(&format!(
            "## Test Results\n\nCommand failed (exit 5):\n```\n{cmd}\n```\n\nOutput:\n```\nworktree\nworktree\ncat: <TREE>/repo-old/x: No such file or directory\n"
        )),
        "{report}"
    );

    // `## Container Path`: rewritten only when the worktree is under the
    // real working directory, as both sides compute it.
    let case = Case {
        prepare: &trees,
        ..Case::new("", "# t\n\n## Test Command\necho /srv/app/bin; exit 1\n")
    };
    let wt = Wt {
        container: "/srv/app/",
        ..DEFAULT_WT
    };
    let t = twin(&case, &wt);
    assert_eq!(t.agreed().code, 1);
}

#[test]
fn grader_prompt_note_and_workdir() {
    bashref_test!();
    let case = Case {
        prepare: &trees_and_grader,
        ..Case::new(
            "default_runner=stub\n",
            "# t\n\nEdit @ROOT@/repo/marker.txt.\n\n## Acceptance Criteria\n- it works\n",
        )
    };
    let t = twin(&case, &DEFAULT_WT);
    let o = t.agreed();
    assert_eq!(o.code, 0);
    assert_eq!(o.calls.len(), 1);
    let call = &o.calls[0];
    assert_eq!(call.args[1], WT);
    assert!(
        call.prompt.contains(&format!(
            "## TASK\n\n# t\n\nEdit {WT}/marker.txt.\n\n## Acceptance Criteria\n- it works\n\nISOLATED WORKTREE: this task ran in its own git worktree, {WT}, and the work to evaluate is there, uncommitted. Verify every criterion in that directory, never in the main working directory <TREE>/repo, which does not contain this work. Paths in the task above have already been rewritten to point at the worktree.\n\n---\n## RESULT\n\n"
        )),
        "{}",
        call.prompt
    );
}

#[test]
fn worktree_missing_exits_2() {
    bashref_test!();
    let case = Case::new("", "# t\n## Test Command\ntouch @ROOT@/ran\n");
    let t = twin(&case, &DEFAULT_WT);
    assert_eq!(
        *t.agreed(),
        Outcome {
            stderr: format!(
                "ai-eval: AI_WORKTREE={WT} is not a directory, or AI_MAIN_WORKDIR is unset\n"
            ),
            ..outcome(2, None)
        }
    );
    assert!(!t.rust_s.fx.root().join("ran").exists());
    assert!(!t.bash_s.fx.root().join("ran").exists());
}

#[test]
fn main_workdir_unset_exits_2() {
    bashref_test!();
    let case = Case {
        prepare: &trees,
        ..Case::new("", "# t\n## Test Command\ntouch @ROOT@/ran\n")
    };
    let wt = Wt {
        main: None,
        ..DEFAULT_WT
    };
    let t = twin(&case, &wt);
    assert_eq!(
        *t.agreed(),
        Outcome {
            stderr: format!(
                "ai-eval: AI_WORKTREE={WT} is not a directory, or AI_MAIN_WORKDIR is unset\n"
            ),
            ..outcome(2, None)
        }
    );
    assert!(!t.rust_s.fx.root().join("ran").exists());
}

#[test]
fn criteria_read_from_rewritten_copy() {
    bashref_test!();
    // No final newline: the copy has one (awk's `print`), and the prompt
    // shows it before the note.
    let case = Case {
        prepare: &trees_and_grader,
        ..Case::new(
            "default_runner=stub\n",
            "# t\n\n## Acceptance Criteria\n- `cat @ROOT@/repo/marker.txt` prints worktree",
        )
    };
    let t = twin(&case, &DEFAULT_WT);
    let o = t.agreed();
    assert_eq!(o.code, 0);
    assert!(o.calls[0].prompt.contains(&format!(
        "## Acceptance Criteria\n- `cat {WT}/marker.txt` prints worktree\n\nISOLATED WORKTREE: "
    )));

    // A task whose only test reads a path that exists in the worktree
    // alone passes: the section is the rewritten one.
    let only_wt = |fx: &Fixture| {
        trees(fx);
        std::fs::write(fx.root().join("repo/.ai-worktrees/t/new.txt"), "").unwrap();
    };
    let case = Case {
        prepare: &only_wt,
        ..Case::new("", "# t\n\n## Test Command\ntest -f @ROOT@/repo/new.txt\n")
    };
    assert_eq!(*twin(&case, &DEFAULT_WT).agreed(), outcome(0, None));
}

/// Whether some top-level file of `dir` contains `needle`.
fn some_file_contains(dir: &Path, needle: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .find_map(|e| {
            let p = e.path();
            let text = std::fs::read(&p).ok()?;
            String::from_utf8_lossy(&text).contains(needle).then_some(p)
        })
}

#[test]
fn rewritten_copy_removed() {
    bashref_test!();
    for (name, config, test, code) in [
        ("pass", "", "true", 0),
        ("fail", "", "exit 1", 1),
        ("timeout", "test_timeout_min=0.01\n", "sleep 5", 4),
    ] {
        let task = format!("# t\n\nIn @ROOT@/repo.\n\n## Test Command\n{test}\n");
        let case = Case {
            prepare: &trees,
            ..Case::new(config, &task)
        };
        let t = twin(&case, &DEFAULT_WT);
        assert_eq!(t.agreed().code, code, "{name}");
        // bash: its private TMPDIR is empty again.
        let left: Vec<_> = std::fs::read_dir(t.bash_s.fx.root().join("tmp"))
            .unwrap()
            .collect();
        assert!(left.is_empty(), "{name}: bash left {left:?}");
        // Rust: no temporary file holds this fixture's rewritten task.
        let wt = t.rust_s.fx.root().join("repo/.ai-worktrees/t");
        let found = some_file_contains(&std::env::temp_dir(), &wt.to_string_lossy());
        assert_eq!(found, None, "{name}");
    }
}

/// Rust only, so it runs everywhere (on macOS the fixture root itself sits
/// behind a symlink): the commands start in the worktree, at its logical
/// path, and read the rewritten section.
#[test]
fn rust_grades_in_worktree() {
    let case = Case {
        prepare: &trees,
        ..Case::new(
            "",
            "# t\n\n## Test Command\npwd; cat @ROOT@/repo/marker.txt marker.txt; exit 3\n",
        )
    };
    let s = setup(&case);
    let inputs = DEFAULT_WT.inputs(s.fx.root());
    let o = rust_on(
        &s,
        &Inv {
            worktree: Some(&inputs),
            ..Inv::default()
        },
    );
    assert_eq!(
        o,
        outcome(
            1,
            failed(
                &format!("pwd; cat {WT}/marker.txt marker.txt; exit 3"),
                3,
                &format!("{WT}\nworktree\nworktree")
            )
        )
    );
}
