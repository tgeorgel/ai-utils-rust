//! `prompt` == bash `ai-task --run`: the work and strategy prompts the
//! `script.sh` stub recorded, and the result file in `done/`.
//!
//! Each case builds twin fixtures from the same setup. bash runs `--run` on
//! one; on the other, the Rust side builds the work prompt, runs the same
//! shell provider with it, and assembles header + body + footer. Roots are
//! masked `<TREE>`; both sides run at the fixed instant of the `date` shim.
#[macro_use]
mod support;

use ai_core::prompt::{report_body, report_footer, report_header, strategy_prompt, work_prompt};
use ai_core::providers::{RunRequest, load_provider};
use ai_core::taskfile::{model_from_task_file, project_from_task_file};
use pretty_assertions::assert_eq;
use std::path::PathBuf;
use std::time::Duration;
use support::eval::{Call, calls, ctx};
use support::launcher::Fixture;

const RUNNER: &str = "alpha";
/// `date '+%Y-%m-%d %H:%M'` at `FIXED_EPOCH`, `TZ=UTC`.
const NOW: &str = "2026-12-06 09:41";
/// `task_timeout_min` unset: 45 minutes.
const TIMEOUT: &str = "2700";

/// `script.sh` with no preamble extra.
const NO_EXTRA: &str = "\nai_preamble_extra() { :; }\n";
/// `script.sh` whose stdout capture is left empty after the call.
const EMPTY_STDOUT: &str = "\neval \"script_$(declare -f ai_run)\"\nai_run() { local rc=0; script_ai_run \"$@\" || rc=$?; : > \"$5\"; return \"$rc\"; }\n";

struct Case<'a> {
    task: &'a str,
    /// Project files: `(name, body)`; `@ROOT@` is the fixture root.
    projects: &'a [(&'a str, &'a str)],
    /// Other files under the fixture root: `(relative path, body)`.
    files: &'a [(&'a str, &'a str)],
    /// Directories to create under the fixture root.
    dirs: &'a [&'a str],
    /// Appended to `script.sh`.
    provider: &'a str,
    /// Responses `(rc, stderr, text)` for calls 1, 2, …
    responses: Vec<(i32, Option<&'a str>, &'a str)>,
}

fn case(task: &'static str, text: &'static str) -> Case<'static> {
    Case {
        task,
        projects: &[],
        files: &[],
        dirs: &[],
        provider: NO_EXTRA,
        responses: vec![(0, None, text)],
    }
}

const CONFIG: &str = "default_runner=alpha\nsuggest_enabled=0\n";

fn setup(c: &Case) -> (Fixture, String, PathBuf) {
    let fx = Fixture::new();
    let cfg = fx.config(CONFIG);
    fx.script_provider(RUNNER);
    let provider_file = fx.root().join(format!("app/providers/{RUNNER}.sh"));
    let mut text = std::fs::read_to_string(&provider_file).unwrap();
    text.push_str(c.provider);
    std::fs::write(&provider_file, text).unwrap();
    for (n, (rc, err, text)) in c.responses.iter().enumerate() {
        fx.respond(n + 1, *rc, *err, text);
    }
    let root = fx.root().to_string_lossy().into_owned();
    let projects = fx.tasks().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    for (name, body) in c.projects {
        std::fs::write(
            projects.join(format!("{name}.md")),
            body.replace("@ROOT@", &root),
        )
        .unwrap();
    }
    for d in c.dirs {
        std::fs::create_dir_all(fx.root().join(d)).unwrap();
    }
    for (rel, body) in c.files {
        let p = fx.root().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    let task = fx.task("t", c.task, 1_000);
    (fx, cfg, task)
}

fn mask(s: &str, fx: &Fixture) -> String {
    support::mask(s, fx.root())
}

/// The result file bash wrote in `done/`.
fn bash_result(fx: &Fixture) -> String {
    let done = fx.tasks().join("done");
    let file = std::fs::read_dir(&done)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            let n = p.file_name().unwrap().to_string_lossy().into_owned();
            n.ends_with("_t.md") && !n.ends_with(".task.md")
        })
        .unwrap_or_else(|| panic!("no result file in {}", done.display()));
    mask(
        &String::from_utf8(std::fs::read(file).unwrap()).unwrap(),
        fx,
    )
}

struct Sides {
    bash_calls: Vec<Call>,
    rust_call: Call,
    bash_result: String,
    rust_result: String,
}

fn run(c: &Case) -> Sides {
    // bash.
    let (bx, _, btask) = setup(c);
    let out = bx.bash(&["--run", btask.to_str().unwrap()], &[]);
    assert_eq!(
        out.status, 0,
        "stdout: {}\nstderr: {}",
        out.stdout, out.stderr
    );
    let bash_calls = calls(&bx);

    // Rust, on the twin fixture.
    let (rx, cfg, rtask) = setup(c);
    let ctx = ctx(&rx, &cfg);
    let provider = load_provider(
        RUNNER,
        ctx.providers_dir.as_deref(),
        &ctx.cfg,
        ctx.cli_path.as_deref(),
    )
    .unwrap();
    let project = project_from_task_file(&rtask);
    let mut err = Vec::new();
    let (prompt, workdir) =
        work_prompt(&ctx, &rtask, &project, provider.as_ref(), None, &mut err).unwrap();
    let model = provider.model_alias(&model_from_task_file(&rtask));
    let (json, errf) = (rx.root().join("json.tmp"), rx.root().join("err.tmp"));
    let req = RunRequest {
        prompt: prompt.clone(),
        model: model.clone(),
        workdir: workdir.clone(),
        timeout: Duration::from_secs(2700),
        json_out: json.clone(),
        err_out: errf.clone(),
        env: Vec::new(),
    };
    provider.run(&req).unwrap();
    let rust_call = Call {
        prompt: mask(&prompt, &rx),
        args: vec![
            model,
            mask(
                &workdir
                    .as_deref()
                    .map(|w| w.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                &rx,
            ),
            TIMEOUT.to_owned(),
        ],
        runner: RUNNER.to_owned(),
    };
    // What the stub recorded is the prompt handed over, unchanged.
    assert_eq!(calls(&rx), std::slice::from_ref(&rust_call));
    let mut result = report_header("t", RUNNER, NOW).into_bytes();
    result.extend(report_body(provider.as_ref(), &json, &errf));
    result.extend(report_footer(NOW).into_bytes());
    Sides {
        bash_calls,
        rust_call,
        bash_result: bash_result(&bx),
        rust_result: mask(&String::from_utf8(result).unwrap(), &rx),
    }
}

/// Work prompt and workdir agree; returns the common call.
fn prompt_agrees(c: &Case) -> Call {
    let s = run(c);
    assert!(!s.bash_calls.is_empty());
    assert_eq!(s.rust_call, s.bash_calls[0]);
    s.rust_call
}

const TASK: &str = "# t\n\nDo it.\n";
const PROJECT_TASK: &str = "# t\n\n## Project\np\n\nDo it.\n";
const PROJECT_P: &str = "# p\n\n## Working Directory\n@ROOT@/wd\n";

#[test]
fn work_prompt_matches_bash() {
    bashref_test!();
    // No project.
    let call = prompt_agrees(&case(TASK, "done\n"));
    assert!(call.prompt.ends_with(".\n\n# t\n\nDo it."), "{call:?}");
    assert_eq!(call.args, ["", "", TIMEOUT]);

    // A project with a file and a working directory that exists.
    let call = prompt_agrees(&Case {
        projects: &[("p", PROJECT_P)],
        dirs: &["wd"],
        ..case(PROJECT_TASK, "done\n")
    });
    assert!(call.prompt.contains("\n\nPROJECT CONTEXT: "), "{call:?}");
    assert_eq!(call.args, ["", "<TREE>/wd", TIMEOUT]);

    // Its working directory missing: context kept, no workdir.
    let call = prompt_agrees(&Case {
        projects: &[("p", PROJECT_P)],
        ..case(PROJECT_TASK, "done\n")
    });
    assert!(call.prompt.contains("\n\nPROJECT CONTEXT: "), "{call:?}");
    assert_eq!(call.args, ["", "", TIMEOUT]);

    // Project instructions (relative to the project file, trailing
    // newlines stripped).
    let call = prompt_agrees(&Case {
        projects: &[(
            "p",
            "# p\n\n## Working Directory\n@ROOT@/wd\n\n## Instructions\nrules.md\n",
        )],
        files: &[("tasks/projects/rules.md", "be careful\n\n\n")],
        dirs: &["wd"],
        ..case(PROJECT_TASK, "done\n")
    });
    assert!(
        call.prompt
            .contains("\n\n\n--- BEGIN PROJECT INSTRUCTIONS ---\nSource: <TREE>/tasks/projects/rules.md\n\nbe careful\n\n--- END PROJECT INSTRUCTIONS ---\n\n# t"),
        "{call:?}"
    );

    // A provider extra (script.sh's own).
    let call = prompt_agrees(&Case {
        provider: "",
        ..case(TASK, "done\n")
    });
    assert!(
        call.prompt.ends_with("\n\nextra for t.md\n\n# t\n\nDo it."),
        "{call:?}"
    );
}

#[test]
fn prompt_newlines_match_bash() {
    bashref_test!();
    let call = prompt_agrees(&case("# t\n\nDo it.\n\n\n", "done\n"));
    assert!(call.prompt.ends_with("\n\n# t\n\nDo it."), "{call:?}");
}

#[test]
fn strategy_prompt_matches_bash() {
    bashref_test!();
    let c = Case {
        responses: vec![
            (0, None, "## Summary\ndone\n"),
            (0, None, "- [FAIL] it works: no\n\nVERDICT: FAIL\n"),
            // Empty: nothing is appended to the task after the call.
            (0, None, ""),
        ],
        ..case(
            "# t\n\nDo it.\n\n## Acceptance Criteria\n- it works\n\n## Retries\n1\n",
            "",
        )
    };
    let (fx, _, task) = setup(&c);
    let out = fx.bash(&["--run", task.to_str().unwrap()], &[]);
    assert_eq!(
        out.status, 0,
        "stdout: {}\nstderr: {}",
        out.stdout, out.stderr
    );
    let recorded = calls(&fx);
    assert_eq!(recorded.len(), 3, "{recorded:?}");
    // A direct --run requeues in place: the file bash interpolated.
    let expected = Call {
        prompt: mask(&strategy_prompt(&task, 2), &fx),
        args: vec![String::new(), String::new(), TIMEOUT.to_owned()],
        runner: RUNNER.to_owned(),
    };
    assert_eq!(recorded[2], expected);
    assert!(
        expected
            .prompt
            .contains("## Retry Strategy (Attempt 2)\n\n---\n# t\n"),
        "{expected:?}"
    );
}

fn report_agrees(c: &Case) -> String {
    let s = run(c);
    assert_eq!(s.rust_call, s.bash_calls[0]);
    assert_eq!(s.rust_result, s.bash_result);
    s.rust_result
}

#[test]
fn report_body_cases() {
    bashref_test!();
    let head = format!("# t\n\n**Runner:** {RUNNER}\n**Started:** <TS>\n\n---\n\n");
    let usage = "## Token Usage\n\n| in | out |\n|----|-----|\n| 1 | 2 |\n";
    let foot = "\n---\n\n**Finished:** <TS>\n";

    // With `## Suggested Commit Message`: the usage table goes before it.
    let r = report_agrees(&case(
        TASK,
        "## Summary\ndone\n\n## Suggested Commit Message\nfix: x\n",
    ));
    assert_eq!(
        r,
        format!("{head}## Summary\ndone\n\n{usage}\n## Suggested Commit Message\nfix: x\n{foot}")
    );

    // Without it: body, a blank line, the table.
    let r = report_agrees(&case(TASK, "## Summary\ndone\n"));
    assert_eq!(r, format!("{head}## Summary\ndone\n\n{usage}{foot}"));

    // Empty response, both captures non-empty: the WARNING block.
    let r = report_agrees(&Case {
        responses: vec![(0, Some("warned"), "")],
        ..case(TASK, "")
    });
    assert!(
        r.contains("WARNING: could not parse")
            && r.contains("_stdout:_\n```\nSTUB-RESULT\n```\n")
            && r.contains("_stderr:_\n```\nwarned\n```\n"),
        "{r}"
    );

    // Empty response, empty captures: a blank line.
    let r = report_agrees(&Case {
        provider: &format!("{NO_EXTRA}{EMPTY_STDOUT}"),
        ..case(TASK, "")
    });
    assert_eq!(r, format!("{head}\n\n{usage}{foot}"));

    // A response ending in `\n\n`: trailing newlines stripped, one added.
    let r = report_agrees(&case(TASK, "## Summary\ndone\n\n"));
    assert_eq!(r, format!("{head}## Summary\ndone\n\n{usage}{foot}"));
}

/// awk quirk: the usage table goes before EVERY line starting with the
/// heading, a longer heading included.
#[test]
fn report_usage_before_every_commit_heading() {
    bashref_test!();
    let r = report_agrees(&case(
        TASK,
        "a\n## Suggested Commit Message\nx\n## Suggested Commit Messages\ny",
    ));
    assert_eq!(r.matches("## Token Usage").count(), 2, "{r}");
}
