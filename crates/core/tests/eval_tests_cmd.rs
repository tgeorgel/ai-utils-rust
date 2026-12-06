//! `eval::evaluate`'s `## Test Command` phase == bash `ai-eval`: exit code,
//! the report `emit` writes to OUTPUT_FILE, and stderr.
//!
//! Each case builds twin fixtures from one task template: `@ROOT@` becomes
//! each fixture's own root, so commands that write files write inside their
//! own fixture, and both sides compare equal once roots are masked `<TREE>`.
#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::eval::{EvalArgs, EvalCode, WorktreeInputs, evaluate};
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};
use support::launcher::Fixture;

const RESULT: &str = "## Summary\ndone\n";

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    code: i32,
    /// OUTPUT_FILE's content, masked; `None` when it was never written.
    report: Option<String>,
    stderr: String,
}

struct Twin {
    bash_fx: Fixture,
    rust_fx: Fixture,
    bash: Outcome,
    rust: Outcome,
}

impl Twin {
    /// Asserts both sides agree and returns the (common) outcome.
    fn agreed(&self) -> &Outcome {
        assert_eq!(self.rust, self.bash);
        &self.bash
    }

    /// Whether `rel` exists under both fixture roots (asserting they agree).
    fn exists(&self, rel: &str) -> bool {
        let b = self.bash_fx.root().join(rel).exists();
        let r = self.rust_fx.root().join(rel).exists();
        assert_eq!(r, b, "{rel}: rust vs bash");
        b
    }

    /// `rel`'s content under both roots, masked, asserting they agree.
    fn read(&self, rel: &str) -> String {
        let b = support::mask(
            &std::fs::read_to_string(self.bash_fx.root().join(rel)).expect("bash file"),
            self.bash_fx.root(),
        );
        let r = support::mask(
            &std::fs::read_to_string(self.rust_fx.root().join(rel)).expect("rust file"),
            self.rust_fx.root(),
        );
        assert_eq!(r, b, "{rel}: rust vs bash");
        b
    }
}

fn setup(config: &str, task: &str) -> (Fixture, String, PathBuf, PathBuf, PathBuf) {
    let fx = Fixture::new();
    let cfg = fx.config(config);
    let body = task.replace("@ROOT@", &fx.root().to_string_lossy());
    let task = fx.task("t", &body, 1_000);
    let result = fx.root().join("result.md");
    std::fs::write(&result, RESULT).unwrap();
    let out = fx.root().join("out.md");
    (fx, cfg, task, result, out)
}

fn read_report(out: &Path, root: &Path) -> Option<String> {
    std::fs::read_to_string(out)
        .ok()
        .map(|s| support::mask(&s, root))
}

fn run_bash(config: &str, task: &str, env: &[(&str, &str)]) -> (Fixture, Outcome) {
    let (fx, _, task, result, out) = setup(config, task);
    let run = fx.eval(
        &[
            task.to_str().unwrap(),
            result.to_str().unwrap(),
            out.to_str().unwrap(),
        ],
        env,
    );
    let outcome = Outcome {
        code: run.status,
        report: read_report(&out, fx.root()),
        stderr: support::mask(&run.stderr, fx.root()),
    };
    assert!(fx.calls().is_empty(), "no grader call expected");
    (fx, outcome)
}

fn ctx(fx: &Fixture, cfg: &str) -> Ctx {
    let home = fx.root().to_path_buf();
    Ctx {
        tree: Tree::new(fx.tasks()),
        cfg: Config::parse(cfg, &home),
        providers_dir: Some(fx.root().join("app/providers")),
        home,
    }
}

fn run_rust(config: &str, task: &str, worktree: Option<&WorktreeInputs>) -> (Fixture, Outcome) {
    run_rust_as(config, task, worktree, None)
}

fn run_rust_as(
    config: &str,
    task: &str,
    worktree: Option<&WorktreeInputs>,
    ai_runner: Option<&str>,
) -> (Fixture, Outcome) {
    let (fx, cfg, task, result, _) = setup(config, task);
    let args = EvalArgs {
        task_file: &task,
        result_file: &result,
        runner_flag: None,
        ai_runner,
        model_flag: None,
        worktree,
    };
    let mut err = Vec::new();
    let ev = evaluate(&ctx(&fx, &cfg), &args, &mut err);
    let outcome = Outcome {
        code: i32::from(ev.code.code()),
        report: ev.report.map(|r| support::mask(&r, fx.root())),
        stderr: support::mask(&String::from_utf8_lossy(&err), fx.root()),
    };
    (fx, outcome)
}

fn twin_cfg(config: &str, task: &str) -> Twin {
    let (bash_fx, bash) = run_bash(config, task, &[]);
    let (rust_fx, rust) = run_rust(config, task, None);
    Twin {
        bash_fx,
        rust_fx,
        bash,
        rust,
    }
}

fn twin(task: &str) -> Twin {
    twin_cfg("", task)
}

fn report(cmd: &str, exit: i32, output: &str) -> Option<String> {
    Some(format!(
        "## Test Results\n\nCommand failed (exit {exit}):\n```\n{cmd}\n```\n\nOutput:\n```\n{output}\n```\n\nVERDICT: FAIL\n"
    ))
}

fn outcome(code: i32, report: Option<String>) -> Outcome {
    Outcome {
        code,
        report,
        stderr: String::new(),
    }
}

#[test]
fn eval_codes_are_the_interface() {
    let codes = [
        EvalCode::Pass,
        EvalCode::Fail,
        EvalCode::NothingToGrade,
        EvalCode::Inconclusive,
        EvalCode::TestTimeout,
        EvalCode::Unsatisfiable,
    ]
    .map(|c| c.code());
    assert_eq!(codes, [0, 1, 2, 3, 4, 5]);
}

#[test]
fn no_criteria_no_tests_is_2() {
    bashref_test!();
    assert_eq!(*twin("# t\n\nDo it.\n").agreed(), outcome(2, None));
    // A section with nothing runnable in it ran nothing: still 2.
    let t = twin("# t\n\n## Test Command\n\n   \n```bash\n```\n\\\n## Notes\nx\n");
    assert_eq!(*t.agreed(), outcome(2, None));
}

#[test]
fn tests_only_pass_is_0() {
    bashref_test!();
    let t = twin("# t\n\n## Test Command\necho ok\ntrue\n");
    assert_eq!(*t.agreed(), outcome(0, None));
}

#[test]
fn failing_command_is_1_with_report() {
    bashref_test!();
    let t = twin(
        "# t\n\n## Test Command\necho one\necho two >&2; exit 3\ntouch @ROOT@/marker\n\n## Notes\nn\n",
    );
    assert_eq!(
        *t.agreed(),
        outcome(1, report("echo two >&2; exit 3", 3, "one\ntwo"))
    );
    assert!(!t.exists("marker"), "the third command must never run");
}

#[test]
fn failure_output_keeps_inner_but_not_trailing_newlines() {
    bashref_test!();
    let t = twin("# t\n\n## Test Command\nprintf 'a\\n\\n\\nb\\n\\n\\n'; exit 1\n");
    assert_eq!(
        *t.agreed(),
        outcome(
            1,
            report("printf 'a\\n\\n\\nb\\n\\n\\n'; exit 1", 1, "a\n\n\nb")
        )
    );
}

#[test]
fn backslash_continuation_runs_as_one() {
    bashref_test!();
    let t = twin(
        "# t\n\n## Test Command\nmkdir -p @ROOT@/sub\ncd @ROOT@/sub && \\\npwd > out\ncd @ROOT@/sub && \\\npwd && \\\nexit 7\n",
    );
    assert_eq!(
        *t.agreed(),
        outcome(1, report("cd <TREE>/sub && pwd && exit 7", 7, "<TREE>/sub"))
    );
    assert_eq!(t.read("sub/out"), "<TREE>/sub\n");
    assert!(!t.exists("out"));
}

#[test]
fn trailing_backslash_at_section_end_still_runs() {
    bashref_test!();
    // Ended by the next heading, and passing.
    let t = twin("# t\n\n## Test Command\necho a\ntouch @ROOT@/tail \\\n## Notes\nn\n");
    assert_eq!(*t.agreed(), outcome(0, None));
    assert!(t.exists("tail"));
    // Ended by the end of the file, and failing: the command keeps its space.
    let t = twin("# t\n\n## Test Command\necho a\necho tail; exit 5 \\");
    assert_eq!(
        *t.agreed(),
        outcome(1, report("echo tail; exit 5 ", 5, "a\ntail"))
    );
    // A blank leftover is not run.
    let t = twin("# t\n\n## Test Command\necho a\n   \\\n");
    assert_eq!(*t.agreed(), outcome(0, None));
}

#[test]
fn fences_skipped() {
    bashref_test!();
    let t = twin(
        "# t\n\n## Test Command\n```bash\necho a\n```\n~~~\necho b\n~~~\necho c \\\n```\n&& exit 9\n",
    );
    assert_eq!(
        *t.agreed(),
        outcome(1, report("echo c && exit 9", 9, "a\nb\nc"))
    );
    // Only at column 0: an indented fence is a command.
    let t = twin("# t\n\n## Test Command\n  ```\n");
    assert_eq!(t.agreed().code, 1);
}

#[test]
fn blank_lines_skipped() {
    bashref_test!();
    let t = twin("# t\n\n## Test Command\n\n   \necho x\n \n\nexit 4\n");
    assert_eq!(*t.agreed(), outcome(1, report("exit 4", 4, "x")));
}

#[test]
fn tab_only_line_is_a_command() {
    bashref_test!();
    // `${cmd// }` strips spaces only: a tab line runs (and passes).
    let t = twin("# t\n\n## Test Command\n\t\n");
    assert_eq!(*t.agreed(), outcome(0, None));
}

#[test]
fn crlf_kept_in_command() {
    bashref_test!();
    let t = twin("# t\r\n\r\n## Test Command\r\necho a\r\nexit 3\r\ntouch @ROOT@/never\r\n");
    let o = t.agreed();
    assert_eq!(o.code, 1);
    assert!(o.report.as_deref().unwrap().contains("```\nexit 3\r\n```"));
    // `\<CR>` is not a continuation.
    let t = twin("# t\n\n## Test Command\necho a \\\r\nexit 6\n");
    assert_eq!(t.agreed().code, 1);
}

#[test]
fn timeout_is_4() {
    bashref_test!();
    let t = twin_cfg(
        "test_timeout_min=0.02\n",
        "# t\n\n## Test Command\necho before\necho partial; sleep 5\ntouch @ROOT@/never\n",
    );
    assert_eq!(
        *t.agreed(),
        outcome(
            4,
            Some(
                "## Test Results\n\nCommand timed out after 0.02m (verdict inconclusive):\n```\necho partial; sleep 5\n```\n\nPartial output:\n```\nbefore\npartial\n```\n"
                    .into()
            )
        )
    );
    assert!(!t.exists("never"));
}

#[test]
fn command_exiting_124_reads_as_timeout() {
    bashref_test!();
    let t = twin("# t\n\n## Test Command\nexit 124\n");
    assert_eq!(
        *t.agreed(),
        outcome(
            4,
            Some(
                "## Test Results\n\nCommand timed out after 20m (verdict inconclusive):\n```\nexit 124\n```\n\nPartial output:\n```\n\n```\n"
                    .into()
            )
        )
    );
}

#[test]
fn section_ends_at_next_h2_only() {
    bashref_test!();
    let t =
        twin("# t\n\n## Test Command\necho a\n### x\ntouch @ROOT@/b\n## Notes\ntouch @ROOT@/c\n");
    assert_eq!(*t.agreed(), outcome(0, None));
    assert!(t.exists("b"));
    assert!(!t.exists("c"));
}

#[test]
fn second_test_command_heading_does_not_end_section() {
    bashref_test!();
    let t = twin(
        "# t\n\n## Test Command\necho a\n## Test Commands, more\ntouch @ROOT@/b\n## Notes\ntouch @ROOT@/c\n",
    );
    assert_eq!(*t.agreed(), outcome(0, None));
    assert!(t.exists("b"));
    assert!(!t.exists("c"));
}

#[test]
fn commands_read_the_rest_of_the_section_on_stdin() {
    bashref_test!();
    // The builtin `read` takes exactly the next line, which never runs.
    let t = twin(
        "# t\n\n## Test Command\nread -r x; echo \"got=$x\"\ntouch @ROOT@/skipped\necho after\nexit 2\n",
    );
    assert_eq!(
        *t.agreed(),
        outcome(1, report("exit 2", 2, "got=touch <TREE>/skipped\nafter"))
    );
    assert!(!t.exists("skipped"));
    // `cat` drains the section: nothing after it runs, and the tests pass.
    let t = twin("# t\n\n## Test Command\necho one\ncat > /dev/null\ntouch @ROOT@/never\nexit 1\n");
    assert_eq!(*t.agreed(), outcome(0, None));
    assert!(!t.exists("never"));
}

#[test]
fn missing_task_or_result_file_is_2() {
    bashref_test!();
    for (task_name, result_name) in [("nope.md", "result.md"), ("t", "nope.md")] {
        let side = |rust: bool| {
            let (fx, cfg, task, _, out) = setup("", "# t\n## Test Command\ntrue\n");
            let task = if task_name == "t" {
                task
            } else {
                fx.root().join(task_name)
            };
            let result = fx.root().join(result_name);
            if rust {
                let mut err = Vec::new();
                let args = EvalArgs {
                    task_file: &task,
                    result_file: &result,
                    runner_flag: None,
                    ai_runner: None,
                    model_flag: None,
                    worktree: None,
                };
                let ev = evaluate(&ctx(&fx, &cfg), &args, &mut err);
                Outcome {
                    code: i32::from(ev.code.code()),
                    report: ev.report,
                    stderr: support::mask(&String::from_utf8_lossy(&err), fx.root()),
                }
            } else {
                let run = fx.eval(
                    &[
                        task.to_str().unwrap(),
                        result.to_str().unwrap(),
                        out.to_str().unwrap(),
                    ],
                    &[],
                );
                Outcome {
                    code: run.status,
                    report: read_report(&out, fx.root()),
                    stderr: support::mask(&run.stderr, fx.root()),
                }
            }
        };
        let (b, r) = (side(false), side(true));
        assert_eq!(r, b);
        assert_eq!(b.code, 2);
        assert!(b.stderr.contains("not found: <TREE>/"), "{}", b.stderr);
    }
}

#[test]
fn worktree_not_a_directory_is_2() {
    bashref_test!();
    let task = "# t\n## Test Command\ntouch @ROOT@/ran\n";
    let missing = "/nonexistent/aiu-worktree";
    let (bash_fx, bash) = run_bash(
        "",
        task,
        &[("AI_WORKTREE", missing), ("AI_MAIN_WORKDIR", "/x")],
    );
    let wt = WorktreeInputs {
        worktree: PathBuf::from(missing),
        main_workdir: PathBuf::from("/x"),
        container_path: String::new(),
    };
    let (rust_fx, rust) = run_rust("", task, Some(&wt));
    assert_eq!(rust, bash);
    assert_eq!(
        bash,
        Outcome {
            code: 2,
            report: None,
            stderr: format!(
                "ai-eval: AI_WORKTREE={missing} is not a directory, or AI_MAIN_WORKDIR is unset\n"
            ),
        }
    );
    assert!(!bash_fx.root().join("ran").exists());
    assert!(!rust_fx.root().join("ran").exists());
}

#[test]
fn worktree_grading_is_not_ported_yet() {
    let task = "# t\n## Test Command\ntouch @ROOT@/ran\n";
    let dir = tempfile::tempdir().unwrap();
    let wt = WorktreeInputs {
        worktree: dir.path().to_path_buf(),
        main_workdir: PathBuf::from("/x"),
        container_path: String::new(),
    };
    let (fx, o) = run_rust("", task, Some(&wt));
    assert_eq!(
        o,
        Outcome {
            code: 2,
            report: None,
            stderr: "ai-eval: worktree grading is not ported yet (phase 1b-3)\n".into(),
        }
    );
    assert!(!fx.root().join("ran").exists());
}

#[test]
fn empty_worktree_path_is_unset() {
    bashref_test!();
    // bash tests `[ -n "$AI_WORKTREE" ]`: an empty path grades normally.
    let task = "# t\n## Test Command\ntouch @ROOT@/ran\n";
    let empty = WorktreeInputs {
        worktree: PathBuf::new(),
        main_workdir: PathBuf::new(),
        container_path: String::new(),
    };
    let (fx, o) = run_rust("", task, Some(&empty));
    assert_eq!(o, outcome(0, None));
    assert!(fx.root().join("ran").exists());
}

#[test]
fn commands_see_ai_runner() {
    bashref_test!();
    // ai-task runs ai-eval with `AI_RUNNER=$RUNNER`; test commands inherit it.
    let task = "# t\n## Test Command\necho \"r=${AI_RUNNER:-unset}\"; exit 1\n";
    for runner in [Some("alpha"), None] {
        let env: Vec<(&str, &str)> = runner.map(|r| ("AI_RUNNER", r)).into_iter().collect();
        let (_bfx, bash) = run_bash("", task, &env);
        let (_rfx, rust) = run_rust_as("", task, None, runner);
        assert_eq!(rust, bash);
        let want = format!("r={}", runner.unwrap_or("unset"));
        assert!(bash.report.as_deref().unwrap().contains(&want), "{bash:?}");
    }
}
