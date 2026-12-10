//! `brief::prompt` == bash `ai-brief --run`: the decomposition and repair
//! prompts the `script.sh` stub recorded, with their model, working
//! directory and timeout, and bash's stderr.
//!
//! Each case builds twin fixtures from the same setup. bash runs `--run` on
//! one, and the stub answers empty text, so bash stops right after the call
//! ("Empty output"). On the other fixture, Rust builds the same prompt.
//! Model and timeout are computed here the way bash does (l.566–570, l.588):
//! `model_from_task`, else `default_model`, through the provider's alias;
//! `brief_timeout_min * 60`. Roots are masked `<TREE>`.
#[macro_use]
mod support;

use ai_core::brief::criteria::brief_criteria_issues;
use ai_core::brief::prompt::{decomposition_prompt, repair_prompt, work_prompt};
use ai_core::brief::stamp::resolve_stamp_runner;
use ai_core::providers::{LEGACY_INSTRUCTIONS_HEADING, load_provider};
use ai_core::taskfile::model_from_task;
use pretty_assertions::assert_eq;
use std::path::PathBuf;
use support::eval::{Call, calls, ctx};
use support::launcher::{Fixture, output_retrying};

const RUNNER: &str = "alpha";
/// `date '+%Y-%m-%d'` at `FIXED_EPOCH`, `TZ=UTC`.
const TODAY: &str = "2026-12-06";

struct Case<'a> {
    brief: &'a str,
    /// Lines added to the config.
    config: &'a str,
    /// Project files: `(name, body)`; `@ROOT@` is the fixture root.
    projects: &'a [(&'a str, &'a str)],
    /// Other files under the fixture root: `(relative path, body)`.
    files: &'a [(&'a str, &'a str)],
    /// Directories to create under the fixture root.
    dirs: &'a [&'a str],
    /// Responses `(rc, text)` for calls 1, 2, …
    responses: &'a [(i32, &'a str)],
}

fn case(brief: &str) -> Case<'_> {
    Case {
        brief,
        config: "",
        projects: &[],
        files: &[],
        dirs: &[],
        responses: &[(0, "")],
    }
}

fn setup(c: &Case) -> (Fixture, String, PathBuf) {
    let fx = Fixture::new();
    let cfg = fx.config(c.config);
    fx.script_provider(RUNNER);
    // A stamp runner other than the decomposing one only needs to load.
    fx.provider("beta");
    for (n, (rc, text)) in c.responses.iter().enumerate() {
        fx.respond(n + 1, *rc, None, text);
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
    // Where the launcher puts a brief before `--run`.
    let run = fx.tasks().join("run");
    std::fs::create_dir_all(&run).unwrap();
    let brief = run.join("b.md");
    std::fs::write(&brief, c.brief).unwrap();
    (fx, cfg, brief)
}

fn mask(s: &str, fx: &Fixture) -> String {
    support::mask(s, fx.root())
}

struct Bash {
    calls: Vec<Call>,
    stderr: String,
}

fn bash(c: &Case) -> Bash {
    let (fx, _, brief) = setup(c);
    let out = output_retrying(&mut fx.command(
        "ai-brief",
        &["--run", brief.to_str().unwrap(), "--runner", RUNNER],
        &[],
    ));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !calls(&fx).is_empty(),
        "no call: status {:?}\nstdout: {stdout}\nstderr: {stderr}",
        out.status
    );
    Bash {
        calls: calls(&fx),
        stderr: mask(&stderr, &fx),
    }
}

/// Rust's side of a case: the twin fixture, the preamble, the call's
/// model, workdir and timeout, and what went to `err`.
struct Rust {
    fx: Fixture,
    brief_text: Vec<u8>,
    preamble: String,
    args: Vec<String>,
    stderr: String,
}

fn rust(c: &Case) -> Rust {
    let (fx, cfg, brief) = setup(c);
    let ctx = ctx(&fx, &cfg);
    let provider = load_provider(
        RUNNER,
        ctx.providers_dir.as_deref(),
        &ctx.cfg,
        ctx.cli_path.as_deref(),
    )
    .unwrap();
    let stamp = resolve_stamp_runner(&ctx, &brief, Some(RUNNER)).unwrap();
    let text = std::fs::read(&brief).unwrap();
    let mut err = Vec::new();
    let p = decomposition_prompt(&ctx, &brief, &text, TODAY, &stamp, &mut err);
    let mut model = model_from_task(&String::from_utf8_lossy(&text));
    if model.is_empty() {
        model = ctx.cfg.default_model().unwrap_or_default();
    }
    let model = provider.model_alias(&model);
    let workdir = p
        .workdir
        .as_deref()
        .map(|w| w.to_string_lossy().into_owned())
        .unwrap_or_default();
    let args = vec![
        model,
        mask(&workdir, &fx),
        (ctx.cfg.brief_timeout_min() * 60).to_string(),
    ];
    let stderr = mask(&String::from_utf8(err).unwrap(), &fx);
    Rust {
        brief_text: text,
        preamble: p.preamble,
        args,
        stderr,
        fx,
    }
}

/// The first call and stderr agree; returns the common call.
fn agrees(c: &Case) -> Call {
    let b = bash(c);
    let r = rust(c);
    let call = Call {
        prompt: mask(&work_prompt(&r.preamble, &r.brief_text), &r.fx),
        args: r.args,
        runner: RUNNER.to_owned(),
    };
    assert_eq!(call, b.calls[0]);
    assert_eq!(r.stderr, b.stderr);
    // `ai_preamble_extra` is never appended (script.sh defines one).
    assert!(!call.prompt.contains("extra for"), "{call:?}");
    call
}

const PROJECT_P: &str = "# p\n\n## Working Directory\n@ROOT@/wd\n";
const ISO: &str = "# iso\n\n## Working Directory\n@ROOT@/wd\n\n## Isolation\nworktree\n\n## Aliases\n- iso-alias\n";

#[test]
fn prompt_matches_bash() {
    bashref_test!();

    // Review Focus line three: brief text bash would expand, reaching the
    // prompt verbatim; trailing newlines stripped.
    for brief in [
        "# B\n\nUse $HOME and ${PATH} and $(id) here.\n",
        "# B\n\nRun `cmd` and `rm -rf /tmp/x`.\n",
        "# B\n\nSay \"hello\" and 'bye'.\n",
        "# B\n\nA \\ backslash, \\n, \\$HOME and a trailing \\\n",
        "# B\n\nNo final newline.",
        "# B\n\nThree trailing blank lines.\n\n\n\n",
        "# B\r\n\r\nCRLF lines.\r\n",
    ] {
        let call = agrees(&case(brief));
        assert!(
            call.prompt
                .ends_with(&format!("\n\n{}", brief.trim_end_matches('\n'))),
            "{call:?}"
        );
        assert_eq!(call.args, ["", "", "2700"]);
    }

    // A shared project with a working directory.
    let call = agrees(&Case {
        projects: &[("p", PROJECT_P)],
        dirs: &["wd"],
        ..case("# B\n\n## Project\np\n\nDo it.\n")
    });
    assert!(call.prompt.contains("\n\nPROJECT CONTEXT: "), "{call:?}");
    assert!(!call.prompt.contains("WORKTREE PROJECT:"), "{call:?}");
    assert_eq!(call.args, ["", "<TREE>/wd", "2700"]);

    // Its working directory missing: context kept, no workdir.
    let call = agrees(&Case {
        projects: &[("p", PROJECT_P)],
        ..case("# B\n\n## Project\np\n")
    });
    assert!(call.prompt.contains("\n\nPROJECT CONTEXT: "), "{call:?}");
    assert_eq!(call.args, ["", "", "2700"]);

    // No `## Project`.
    let call = agrees(&Case {
        projects: &[("p", PROJECT_P)],
        dirs: &["wd"],
        ..case("# B\n\nDo it.\n")
    });
    assert!(!call.prompt.contains("PROJECT CONTEXT: "), "{call:?}");

    // A missing project file.
    let call = agrees(&Case {
        projects: &[("p", PROJECT_P)],
        dirs: &["wd"],
        ..case("# B\n\n## Project\nnope\n")
    });
    assert!(!call.prompt.contains("PROJECT CONTEXT: "), "{call:?}");
    assert_eq!(call.args, ["", "", "2700"]);

    // An isolated project, named directly and through an alias.
    let call = agrees(&Case {
        projects: &[("iso", ISO)],
        dirs: &["wd"],
        ..case("# B\n\n## Project\niso\n")
    });
    assert!(
        call.prompt.contains("\n\nPROJECT CONTEXT: ")
            && call.prompt.contains("\n\nWORKTREE PROJECT: "),
        "{call:?}"
    );
    assert_eq!(call.args, ["", "<TREE>/wd", "2700"]);
    let call = agrees(&Case {
        projects: &[("iso", ISO)],
        dirs: &["wd"],
        ..case("# B\n\n## Project\nIso-Alias\n")
    });
    assert!(
        !call.prompt.contains("PROJECT CONTEXT: ")
            && call.prompt.contains("\n\nWORKTREE PROJECT: "),
        "{call:?}"
    );
    assert_eq!(call.args, ["", "", "2700"]);

    // An unknown isolation value: no paragraph, nothing on stderr.
    let call = agrees(&Case {
        projects: &[("p", "# p\n\n## Isolation\nsideways\n")],
        ..case("# B\n\n## Project\np\n")
    });
    assert!(!call.prompt.contains("WORKTREE PROJECT:"), "{call:?}");

    // A stamp runner from the brief's own `## Runner`.
    let call = agrees(&case("# B\n\n## Runner\nBeta\n\nDo it.\n"));
    assert!(
        call.prompt.contains("runner named 'beta'")
            && call.prompt.contains("## Runner beta on every"),
        "{call:?}"
    );
}

#[test]
fn prompt_instructions_match_bash() {
    bashref_test!();
    let legacy = format!("# p\n\n## {LEGACY_INSTRUCTIONS_HEADING}\nlegacy.md\n");
    let both = format!(
        "# p\n\n## {LEGACY_INSTRUCTIONS_HEADING}\nlegacy.md\n\n## Instructions\nrules.md\n"
    );
    let files: &[(&str, &str)] = &[
        ("tasks/projects/rules.md", "be careful\n\n\n"),
        ("tasks/projects/legacy.md", "legacy rules\n"),
    ];

    // Readable.
    let call = agrees(&Case {
        projects: &[("p", "# p\n\n## Instructions\nrules.md\n")],
        files,
        ..case("# B\n\n## Project\np\n")
    });
    assert!(
        call.prompt.contains(
            "\n\n\n--- BEGIN PROJECT INSTRUCTIONS ---\nSource: <TREE>/tasks/projects/rules.md\n\nbe careful\n\n--- END PROJECT INSTRUCTIONS ---\n\n# B"
        ),
        "{call:?}"
    );

    // Unreadable: a warning on stderr (compared) and a notice in the prompt.
    let b = bash(&Case {
        projects: &[("p", "# p\n\n## Instructions\nnot-there.md\n")],
        ..case("# B\n\n## Project\np\n")
    });
    assert!(b.stderr.contains("not-there.md"), "{}", b.stderr);
    let call = agrees(&Case {
        projects: &[("p", "# p\n\n## Instructions\nnot-there.md\n")],
        ..case("# B\n\n## Project\np\n")
    });
    assert!(call.prompt.contains("could not be read"), "{call:?}");

    // The legacy heading.
    let call = agrees(&Case {
        projects: &[("p", &legacy)],
        files,
        ..case("# B\n\n## Project\np\n")
    });
    assert!(call.prompt.contains("\nlegacy rules\n"), "{call:?}");

    // `## Instructions` winning over it.
    let call = agrees(&Case {
        projects: &[("p", &both)],
        files,
        ..case("# B\n\n## Project\np\n")
    });
    assert!(
        call.prompt.contains("\nbe careful\n") && !call.prompt.contains("legacy rules"),
        "{call:?}"
    );
}

#[test]
fn prompt_model_and_timeout_match_bash() {
    bashref_test!();
    // From the brief's `## Model`.
    let call = agrees(&case("# B\n\n## Model\nsmall\n"));
    assert_eq!(call.args, ["small", "", "2700"]);
    // From `default_model`.
    let call = agrees(&Case {
        config: "default_model=medium\n",
        ..case("# B\n")
    });
    assert_eq!(call.args, ["medium", "", "2700"]);
    // Through the provider's alias, from either source.
    let call = agrees(&case("# B\n\n## Model\nbig\n"));
    assert_eq!(call.args, ["stub-large", "", "2700"]);
    let call = agrees(&Case {
        config: "default_model=big\n",
        ..case("# B\n")
    });
    assert_eq!(call.args, ["stub-large", "", "2700"]);
    // Empty.
    let call = agrees(&case("# B\n\n## Model\n\n"));
    assert_eq!(call.args, ["", "", "2700"]);

    // `brief_timeout_min`.
    let call = agrees(&Case {
        config: "brief_timeout_min=1\n",
        ..case("# B\n")
    });
    assert_eq!(call.args, ["", "", "60"]);
    let call = agrees(&Case {
        config: "brief_timeout_min=0\n",
        ..case("# B\n")
    });
    assert_eq!(call.args, ["", "", "0"]);
}

/// A draft the validator rejects: a `| wc -l` on `git diff` that must
/// return 0.
const BAD_DRAFT: &str = "===TASK_FILE_BEGIN: 2026-12-06_fix.md===\n## Project\np\n\n## Acceptance Criteria\n- `git diff --stat | wc -l` returns 0\r\n===TASK_FILE_END===\n\n\n";

#[test]
fn repair_prompt_matches_bash() {
    bashref_test!();
    let c = Case {
        projects: &[("p", PROJECT_P)],
        dirs: &["wd"],
        responses: &[(0, BAD_DRAFT), (0, "")],
        ..case("# B\n\n## Project\np\n\nDo `it` with $HOME.\n\n")
    };
    let b = bash(&c);
    assert_eq!(b.calls.len(), 2, "{:?}", b.calls);

    let r = rust(&c);
    // bash: `$(ai_json_text …)`, `tr -d '\r'` under `$(...)`.
    let draft = BAD_DRAFT.trim_end_matches('\n').replace('\r', "");
    let draft = draft.trim_end_matches('\n');
    // bash: `printf '%s\n' "$RESULT_TEXT" > draft`, `$(brief_criteria_issues …)`.
    let issues = brief_criteria_issues(format!("{draft}\n").as_bytes());
    let issues = String::from_utf8_lossy(&issues);
    let issues = issues.trim_end_matches('\n');
    assert!(issues.contains("git working-tree assertion"), "{issues}");

    let expected = Call {
        prompt: mask(
            &repair_prompt(&r.preamble, &r.brief_text, issues, draft),
            &r.fx,
        ),
        // A fixed clock: the whole budget remains for the repair call.
        args: r.args,
        runner: RUNNER.to_owned(),
    };
    assert_eq!(expected, b.calls[1]);
    assert!(
        expected.prompt.contains(
            "\n\nSOURCE BRIEF:\n# B\n\n## Project\np\n\nDo `it` with $HOME.\n\nREPAIR PASS:"
        ),
        "{expected:?}"
    );
}
