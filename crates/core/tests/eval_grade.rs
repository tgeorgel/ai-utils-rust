//! `eval::evaluate`'s grading call == bash `ai-eval`: exit code, report,
//! stderr, and the call the `script.sh` stub recorded (the prompt golden).
#[macro_use]
mod support;

use pretty_assertions::assert_eq;
use support::eval::{Call, Case, Inv, Outcome, run_bash, run_rust};
use support::launcher::Fixture;

const TASK: &str = "# t\n\nDo it.\n\n## Acceptance Criteria\n- it works\n";
const CONFIG: &str = "default_runner=stub\n";
/// `eval_timeout_min` unset, `task_timeout_min` unset: 45 minutes.
const TIMEOUT: &str = "2700";
const INCONCLUSIVE: &str = "## Evaluation Inconclusive\n\nThe evaluator produced no usable verdict (authentication failure or empty response). No retry burned.";

/// Both sides agree; returns the common outcome.
fn agreed(case: &Case) -> Outcome {
    let (_b, bash) = run_bash(case);
    let (_r, rust) = run_rust(case);
    assert_eq!(rust, bash);
    bash
}

/// A `stub` script provider answering call 1 with `rc`, `stderr`, `text`.
fn responder(rc: i32, stderr: Option<&'static str>, text: &'static str) -> impl Fn(&Fixture) {
    move |fx: &Fixture| {
        fx.script_provider("stub");
        fx.respond(1, rc, stderr, text);
    }
}

/// `TASK` graded with the stub answering `rc`, `stderr`, `text`.
fn graded(rc: i32, stderr: Option<&'static str>, text: &'static str) -> Outcome {
    let prepare = responder(rc, stderr, text);
    agreed(&Case {
        prepare: &prepare,
        ..Case::new(CONFIG, TASK)
    })
}

fn one_call(o: &Outcome) -> &Call {
    assert_eq!(o.calls.len(), 1, "{o:?}");
    &o.calls[0]
}

#[test]
fn pass_verdict_is_0() {
    bashref_test!();
    let o = graded(0, None, "- [PASS] it works: yes\n\nVERDICT: PASS\n");
    assert_eq!(o.code, 0);
    assert_eq!(
        o.report.as_deref(),
        Some("- [PASS] it works: yes\n\nVERDICT: PASS\n")
    );
    assert_eq!(o.stderr, "");
    let call = one_call(&o);
    assert_eq!(call.args, ["", "", TIMEOUT]);
    assert_eq!(call.runner, "stub");
    assert!(call.prompt.starts_with("You are a skeptical evaluator"));
    assert!(
        call.prompt
            .contains(&format!("## TASK\n\n{TASK}\n---\n## RESULT\n\n"))
    );
    assert!(call.prompt.ends_with("## RESULT\n\n## Summary\ndone"));
}

#[test]
fn fail_verdict_is_1() {
    bashref_test!();
    let o = graded(
        0,
        None,
        "- [FAIL] it works: no\n## Issues\n- x\nVERDICT: FAIL",
    );
    assert_eq!(o.code, 1);
    assert_eq!(
        o.report.as_deref(),
        Some("- [FAIL] it works: no\n## Issues\n- x\nVERDICT: FAIL\n")
    );
    one_call(&o);
}

#[test]
fn nonzero_rc_with_pass_text_is_1() {
    bashref_test!();
    let o = graded(2, None, "VERDICT: PASS\n");
    assert_eq!(o.code, 1);
    assert_eq!(o.report.as_deref(), Some("VERDICT: PASS\n"));
    // A timeout (124) with a verdict is no different.
    let o = graded(124, None, "VERDICT: PASS\n");
    assert_eq!(o.code, 1);
}

#[test]
fn unsatisfiable_with_section_is_5() {
    bashref_test!();
    let text = "- [UNSATISFIABLE] it works: no\n\n## Unsatisfiable Criteria\n- it works: `x` -> 1\n\nVERDICT: UNSATISFIABLE\n";
    let o = graded(0, None, text);
    assert_eq!(o.code, 5);
    assert_eq!(o.report.as_deref(), Some(text));
    // The section heading is a prefix match.
    let o = graded(
        0,
        None,
        "## Unsatisfiable Criteria (two)\nVERDICT: UNSATISFIABLE",
    );
    assert_eq!(o.code, 5);
}

#[test]
fn unsatisfiable_without_section_is_1() {
    bashref_test!();
    let o = graded(
        0,
        None,
        "- [UNSATISFIABLE] it works\nVERDICT: UNSATISFIABLE\n",
    );
    assert_eq!(o.code, 1);
    // An indented heading is not the section.
    let o = graded(
        0,
        None,
        " ## Unsatisfiable Criteria\nVERDICT: UNSATISFIABLE\n",
    );
    assert_eq!(o.code, 1);
    // PASS wins over UNSATISFIABLE when both lines are there.
    let o = graded(
        0,
        None,
        "## Unsatisfiable Criteria\nVERDICT: UNSATISFIABLE\nVERDICT: PASS",
    );
    assert_eq!(o.code, 0);
}

#[test]
fn empty_response_is_3_no_verdict_line() {
    bashref_test!();
    for text in ["", "\n\n\n"] {
        let o = graded(0, None, text);
        assert_eq!(o.code, 3);
        assert_eq!(o.report, Some(format!("{INCONCLUSIVE}\n")));
        one_call(&o);
    }
    // A non-zero status with no text is also inconclusive, not a FAIL.
    let o = graded(1, None, "");
    assert_eq!(o.code, 3);
}

#[test]
fn auth_failure_partial_text_strips_verdict_lines_is_3() {
    bashref_test!();
    let o = graded(
        0,
        None,
        "- [PASS] a\nSTUB-AUTH-FAIL\n\nVERDICT: PASS\nmore\nVERDICT: FAIL\n",
    );
    assert_eq!(o.code, 3);
    assert_eq!(
        o.report,
        Some(format!(
            "{INCONCLUSIVE}\n\nPartial evaluator output:\n```\n- [PASS] a\nSTUB-AUTH-FAIL\n\nmore\n```\n"
        ))
    );
    // Only verdict lines (and blanks) left: grep keeps nothing but blanks,
    // whose trailing newlines `$(...)` strips.
    let o = graded(0, None, "STUB-AUTH-FAIL\nVERDICT: PASS");
    assert_eq!(
        o.report,
        Some(format!(
            "{INCONCLUSIVE}\n\nPartial evaluator output:\n```\nSTUB-AUTH-FAIL\n```\n"
        ))
    );
    let o = graded(1, Some("STUB-AUTH-FAIL"), "VERDICT: PASS\n\n");
    assert_eq!(
        o.report,
        Some(format!(
            "{INCONCLUSIVE}\n\nPartial evaluator output:\n```\n\n```\n"
        ))
    );
    // A trailing blank kept by grep before the stripped verdict goes too.
    let o = graded(0, None, "STUB-AUTH-FAIL\n\n\nVERDICT: PASS");
    assert_eq!(
        o.report,
        Some(format!(
            "{INCONCLUSIVE}\n\nPartial evaluator output:\n```\nSTUB-AUTH-FAIL\n```\n"
        ))
    );
}

#[test]
fn auth_in_stderr_only_is_3() {
    bashref_test!();
    let o = graded(
        0,
        Some("STUB-AUTH-FAIL here"),
        "- [PASS] a\nVERDICT: PASS\n",
    );
    assert_eq!(o.code, 3);
    assert_eq!(
        o.report,
        Some(format!(
            "{INCONCLUSIVE}\n\nPartial evaluator output:\n```\n- [PASS] a\n```\n"
        ))
    );
}

#[test]
fn verdict_must_be_whole_line() {
    bashref_test!();
    for text in [
        "VERDICT: PASS.",
        "VERDICT: PASS\r\n",
        " VERDICT: PASS",
        "VERDICT: PASS (all)",
        "verdict: pass",
    ] {
        let o = graded(0, None, text);
        assert_eq!(o.code, 1, "{text:?}");
    }
    // Anywhere in the text, as a line of its own.
    let o = graded(0, None, "a\nVERDICT: PASS\nb\n");
    assert_eq!(o.code, 0);
    // A CR line keeps its CR in the report.
    let o = graded(0, None, "x\r\nVERDICT: PASS\r\n");
    assert_eq!(o.report.as_deref(), Some("x\r\nVERDICT: PASS\r\n"));
}

/// The four runner levels, each set or not, and `winner` the only provider
/// that answers: a no-op provider stands for every other name, so a wrong
/// pick reads as an empty response (exit 3).
fn runner_case(
    winner: &'static str,
    flag: Option<&str>,
    ai_runner: Option<&str>,
    config: &str,
) -> Outcome {
    let prepare = move |fx: &Fixture| {
        for name in ["flag", "env", "evalr", "def"] {
            fx.provider(name);
        }
        fx.script_provider(winner);
        fx.respond(1, 0, None, "VERDICT: PASS\n");
    };
    agreed(&Case {
        inv: Inv {
            runner_flag: flag,
            ai_runner,
            ..Inv::default()
        },
        prepare: &prepare,
        ..Case::new(config, TASK)
    })
}

#[test]
fn runner_precedence() {
    bashref_test!();
    let all = "eval_runner=evalr\ndefault_runner=def\n";
    let cases = [
        ("flag", Some("flag"), Some("env"), all),
        ("env", None, Some("env"), all),
        ("evalr", None, None, all),
        ("def", None, None, "default_runner=def\n"),
        // Empty values fall through, as `[ -n ]` does.
        (
            "def",
            Some(""),
            Some(""),
            "eval_runner=\ndefault_runner=def\n",
        ),
    ];
    for (winner, flag, env, config) in cases {
        let o = runner_case(winner, flag, env, config);
        assert_eq!(o.code, 0, "{winner}: {o:?}");
        assert_eq!(o.calls.len(), 1, "{winner}");
    }
}

#[test]
fn no_runner_is_3() {
    bashref_test!();
    let prepare = responder(0, None, "VERDICT: PASS\n");
    let o = agreed(&Case {
        prepare: &prepare,
        ..Case::new("", TASK)
    });
    assert_eq!(
        o,
        Outcome {
            code: 3,
            report: None,
            stderr: "ai-eval: no runner (pass --runner, set AI_RUNNER, or set eval_runner / default_runner in config)\n".into(),
            calls: Vec::new(),
        }
    );
}

#[test]
fn runner_load_failure_is_3() {
    bashref_test!();
    for (runner, want) in [
        (
            "missing",
            "load_provider: unknown runner 'missing' (no providers/missing.sh under <TREE>/app)\n",
        ),
        (
            "Bad/Name",
            "load_provider: invalid runner name 'bad/name' (expected [a-z0-9_-]+)\n",
        ),
    ] {
        let prepare = responder(0, None, "VERDICT: PASS\n");
        let o = agreed(&Case {
            inv: Inv {
                runner_flag: Some(runner),
                ..Inv::default()
            },
            prepare: &prepare,
            ..Case::new(CONFIG, TASK)
        });
        assert_eq!(
            o,
            Outcome {
                code: 3,
                report: None,
                stderr: want.into(),
                calls: Vec::new(),
            }
        );
    }
}

fn model_of(flag: Option<&str>, config: &str, task: &str) -> String {
    let prepare = responder(0, None, "VERDICT: PASS\n");
    let o = agreed(&Case {
        inv: Inv {
            model_flag: flag,
            ..Inv::default()
        },
        prepare: &prepare,
        ..Case::new(config, task)
    });
    assert_eq!(o.code, 0, "{o:?}");
    one_call(&o).args[0].clone()
}

#[test]
fn model_precedence() {
    bashref_test!();
    let with_model = format!("{TASK}\n## Model\n big \n");
    let full = format!("{CONFIG}eval_model=m-eval\ndefault_model=m-def\n");
    let no_eval = format!("{CONFIG}default_model=m-def\n");
    assert_eq!(model_of(Some("m-flag"), &full, &with_model), "m-flag");
    assert_eq!(model_of(None, &full, &with_model), "m-eval");
    // The task's `## Model`, whitespace removed, then aliased.
    assert_eq!(model_of(None, &no_eval, &with_model), "stub-large");
    assert_eq!(model_of(None, &no_eval, TASK), "m-def");
    // The flag is aliased too; nothing set is the empty model.
    assert_eq!(model_of(Some("big"), CONFIG, TASK), "stub-large");
    assert_eq!(model_of(None, CONFIG, TASK), "");
}

#[test]
fn prompt_with_project_instructions() {
    bashref_test!();
    let task = format!("# t\n\n## Project\ndemo\n\n{}", &TASK[4..]);
    let prepare = |fx: &Fixture| {
        fx.script_provider("stub");
        fx.respond(1, 0, None, "VERDICT: PASS\n");
        let projects = fx.tasks().join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        std::fs::write(
            projects.join("demo.md"),
            "# demo\n## Instructions\nrules.md\n",
        )
        .unwrap();
        std::fs::write(projects.join("rules.md"), "Be careful.\n\n").unwrap();
    };
    let o = agreed(&Case {
        prepare: &prepare,
        ..Case::new(CONFIG, &task)
    });
    assert_eq!(o.code, 0);
    let call = one_call(&o);
    assert!(
        call.prompt.contains(&format!(
            "{task}\n--- BEGIN PROJECT INSTRUCTIONS ---\nSource: <TREE>/tasks/projects/rules.md\n\nBe careful.\n\n--- END PROJECT INSTRUCTIONS ---\n\n---\n## RESULT\n\n"
        )),
        "{}",
        call.prompt
    );

    // An unreadable reference warns on stderr, before the call.
    let prepare = |fx: &Fixture| {
        fx.script_provider("stub");
        fx.respond(1, 0, None, "VERDICT: PASS\n");
        let projects = fx.tasks().join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        std::fs::write(projects.join("demo.md"), "## Instructions\nnope.md\n").unwrap();
    };
    let o = agreed(&Case {
        prepare: &prepare,
        ..Case::new(CONFIG, &task)
    });
    assert_eq!(
        o.stderr,
        "Project instructions unavailable: <TREE>/tasks/projects/nope.md\n"
    );
    assert!(one_call(&o).prompt.contains("could not be read"));
}

#[test]
fn prompt_newlines_and_bytes() {
    bashref_test!();
    // The task keeps its trailing newlines (`cat`); the whole prompt loses
    // its own (`$(cat "$PROMPT_TMP")`), and CRs stay.
    let task = "# t\r\n## Acceptance Criteria\r\n- x \n\n\n";
    let prepare = responder(0, None, "VERDICT: PASS\n");
    let o = agreed(&Case {
        result: "line\r\n\n\n",
        prepare: &prepare,
        ..Case::new(CONFIG, task)
    });
    let call = one_call(&o);
    assert!(
        call.prompt
            .ends_with(&format!("## TASK\n\n{task}\n---\n## RESULT\n\nline\r")),
        "{:?}",
        call.prompt
    );
    // An empty result file: the separator's own newlines go too.
    let o = agreed(&Case {
        result: "",
        prepare: &prepare,
        ..Case::new(CONFIG, TASK)
    });
    assert!(
        one_call(&o)
            .prompt
            .ends_with("- it works\n\n---\n## RESULT")
    );
}

#[test]
fn tests_pass_then_grader_called() {
    bashref_test!();
    let task = format!("{TASK}\n## Test Command\nprintf 'secret-%s\\n' out\n");
    let prepare = responder(0, None, "VERDICT: PASS\n");
    let o = agreed(&Case {
        prepare: &prepare,
        ..Case::new(CONFIG, &task)
    });
    assert_eq!(o.code, 0);
    let call = one_call(&o);
    assert!(!call.prompt.contains("secret-out"), "{}", call.prompt);
    assert!(call.prompt.contains("printf 'secret-%s\\n' out"));

    // A failing test command never reaches the grader.
    let task = format!("{TASK}\n## Test Command\nexit 3\n");
    let o = agreed(&Case {
        prepare: &prepare,
        ..Case::new(CONFIG, &task)
    });
    assert_eq!(o.code, 1);
    assert!(o.calls.is_empty());
}

/// Rust only: with no `providers_dir`, the grader finds its provider under
/// `Ctx::home`, as the executor does, whatever the process `HOME` is. The
/// fixture root is a fresh temp dir, never the real `HOME`, and the runner
/// name cannot exist under a real providers directory.
#[test]
fn grader_provider_resolves_under_ctx_home() {
    use ai_core::ctx::Ctx;
    use ai_core::eval::{EvalArgs, evaluate};
    let runner = "aiu-home-probe-grader";
    let fx = Fixture::new();
    assert_ne!(
        std::env::var_os("HOME").map(std::path::PathBuf::from),
        Some(fx.root().to_path_buf())
    );
    let cfg = fx.config(&format!("default_runner={runner}\n"));
    let dir = fx.root().join(".config/ai-utils/providers");
    std::fs::create_dir_all(&dir).unwrap();
    fx.script_provider(runner);
    std::fs::rename(
        fx.root().join(format!("app/providers/{runner}.sh")),
        dir.join(format!("{runner}.sh")),
    )
    .unwrap();
    fx.respond(1, 0, None, "VERDICT: PASS\n");
    let task = fx.task("t", TASK, 1_000);
    let result = fx.root().join("result.md");
    std::fs::write(&result, "## Summary\ndone\n").unwrap();
    let home = fx.root().to_path_buf();
    let ctx = Ctx {
        tree: ai_core::tree::Tree::new(fx.tasks()),
        cfg: ai_core::config::Config::parse(&cfg, &home),
        providers_dir: None,
        cli_path: None,
        home,
    };
    let args = EvalArgs {
        task_file: &task,
        result_file: &result,
        runner_flag: None,
        ai_runner: None,
        model_flag: None,
        worktree: None,
        env: &[],
        now: &std::time::SystemTime::now,
        local_time: &support::utc_local,
        checkpoint: &|| {},
    };
    let mut err = Vec::new();
    let ev = evaluate(&ctx, &args, &mut err);
    assert_eq!(ev.code.code(), 0, "{}", String::from_utf8_lossy(&err));
    let calls = fx.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].runner, runner);
}
