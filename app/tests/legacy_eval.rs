//! `legacy:ai-eval` through its shim: bash's argument loop, then seven
//! invocations over stub providers (pass, fail, nothing to grade, a missing
//! task file, and the three status-2 refusals: an extra positional, too
//! few, an unknown option). The shim's own results are asserted on
//! every platform; under `AIU_BASHREF=1`, a copy of
//! `reference/ai-utils/ai-eval` and `lib.sh` runs the same invocations, and
//! the two give equal status, stdout, stderr and output file.
//!
//! Every run has a scratch `HOME` and `TASKS_DIR`. The shim is the committed
//! `shims/ai-eval`, copied beside a `config` and `providers/`; the built `ai`
//! is found on `PATH`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use ai_app::console::eval::{LegacyEval, parse_legacy_eval};
use ai_core::eval::USAGE;

/// The committed shim, so these tests cannot drift from it.
const SHIM: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../shims/ai-eval"));

fn bashref() -> bool {
    std::env::var("AIU_BASHREF").is_ok_and(|v| v == "1")
}

fn eval(task: &str, result: &str, output: Option<&str>) -> LegacyEval {
    LegacyEval {
        runner: None,
        model: None,
        task: task.to_owned(),
        result: result.to_owned(),
        output: output.map(str::to_owned),
        help: false,
    }
}

fn help() -> LegacyEval {
    LegacyEval {
        help: true,
        ..eval("", "", None)
    }
}

fn with_runner(r: &str, e: LegacyEval) -> LegacyEval {
    LegacyEval {
        runner: Some(r.to_owned()),
        ..e
    }
}

fn with_model(m: &str, e: LegacyEval) -> LegacyEval {
    LegacyEval {
        model: Some(m.to_owned()),
        ..e
    }
}

/// Each row's expected value read from bash's loop (ai-eval l.64–125).
#[test]
fn legacy_eval_args() {
    type Parsed = Result<LegacyEval, (u8, String)>;
    let unknown =
        |o: &str| -> Parsed { Err((2, format!("ai-eval: unknown option: {o}\n{USAGE}"))) };
    let extra = |a: &str| -> Parsed {
        Err((
            2,
            format!("ai-eval: unexpected extra argument: {a}\n{USAGE}"),
        ))
    };
    let usage = || -> Parsed { Err((2, USAGE.to_owned())) };
    let refused = |m: &str| -> Parsed { Err((1, format!("ai-eval: 2: {m}\n"))) };
    let rows: Vec<(Vec<&str>, Parsed)> = vec![
        (vec!["t", "r"], Ok(eval("t", "r", None))),
        (vec!["t", "r", "o"], Ok(eval("t", "r", Some("o")))),
        (
            vec!["--runner", "x", "t", "r"],
            Ok(with_runner("x", eval("t", "r", None))),
        ),
        (
            vec!["t", "r", "--runner", "x"],
            Ok(with_runner("x", eval("t", "r", None))),
        ),
        (
            vec!["--runner=x", "t", "r"],
            Ok(with_runner("x", eval("t", "r", None))),
        ),
        (
            vec!["--runner=a=b", "t", "r"],
            Ok(with_runner("a=b", eval("t", "r", None))),
        ),
        // `--runner=` leaves the flag empty: unset.
        (vec!["--runner=", "t", "r"], Ok(eval("t", "r", None))),
        (
            vec!["--model", "m", "t", "r"],
            Ok(with_model("m", eval("t", "r", None))),
        ),
        (
            vec!["t", "--model=m", "r"],
            Ok(with_model("m", eval("t", "r", None))),
        ),
        (vec!["--model=", "t", "r"], Ok(eval("t", "r", None))),
        (vec!["-h"], Ok(help())),
        (vec!["--help"], Ok(help())),
        (vec!["t", "r", "-h"], Ok(help())),
        // Help is seen in the loop, before the positionals are counted.
        (vec!["a", "b", "c", "d", "-h"], Ok(help())),
        (vec!["-h", "--bogus"], Ok(help())),
        (vec!["--bogus", "-h"], unknown("--bogus")),
        (vec!["--bogus"], unknown("--bogus")),
        (vec!["t", "r", "--bogus"], unknown("--bogus")),
        (vec!["a", "b", "c", "d", "--bogus"], unknown("--bogus")),
        (vec!["--runnerx", "t", "r"], unknown("--runnerx")),
        // The three status-2 refusals.
        (vec!["a", "b", "c", "d"], extra("d")),
        (vec!["a", "b", "c", "d", "e"], extra("d")),
        (vec!["t"], usage()),
        (vec![], usage()),
        (vec!["", "r"], usage()),
        (vec!["t", ""], usage()),
        // `--` passes everything after it on as positionals.
        (vec!["--", "--x", "r"], Ok(eval("--x", "r", None))),
        (vec!["t", "--", "r", "-h"], Ok(eval("t", "r", Some("-h")))),
        (vec!["--", "a", "b", "c", "d"], extra("d")),
        // Only `--*` is an option: `-x` is a positional.
        (vec!["-x", "r"], Ok(eval("-x", "r", None))),
        // An empty OUTPUT_FILE is stdout.
        (vec!["t", "r", ""], Ok(eval("t", "r", None))),
        // `${2:?}` refuses an empty value as it refuses a missing one (D8).
        (vec!["--runner"], refused("--runner requires a runner name")),
        (
            vec!["t", "r", "--runner", ""],
            refused("--runner requires a runner name"),
        ),
        (vec!["--model"], refused("--model requires a model id")),
        (vec!["--model", ""], refused("--model requires a model id")),
    ];
    let mut wrong = Vec::new();
    for (argv, want) in rows {
        let args: Vec<String> = argv.iter().map(|s| (*s).to_owned()).collect();
        let got = parse_legacy_eval(&args);
        if got != want {
            wrong.push(format!("{argv:?}: got {got:?}, want {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A provider whose call writes `text` as its whole response.
fn provider(text: &str) -> String {
    format!(
        "ai_run() {{ printf -- '{text}' > \"$5\"; : > \"$6\"; }}\n\
         ai_json_text() {{ cat \"$1\"; }}\n\
         ai_usage_table() {{ :; }}\n\
         ai_is_auth_failure() {{ return 1; }}\n\
         ai_model_alias() {{ printf '%s\\n' \"$1\"; }}\n\
         ai_preamble_extra() {{ :; }}\n"
    )
}

const PASS_TEXT: &str = "- [PASS] the file exists: it does\\n\\nVERDICT: PASS\\n";
const FAIL_TEXT: &str =
    "- [FAIL] the file exists: it does not\\n\\n## Issues\\n- missing\\n\\nVERDICT: FAIL\\n";

/// A scratch root: `shim/` (the shim, `config`, `providers/`), `bash/` (the
/// same beside bash's `ai-eval` and `lib.sh`), `home/`, `tasks/`, and
/// `work/`, the cwd, holding the task and result files.
struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    fn new() -> Scratch {
        let s = Scratch {
            dir: tempfile::Builder::new()
                .prefix("aiu-legacy-eval-")
                .tempdir()
                .unwrap(),
        };
        for d in ["home", "tasks", "work"] {
            fs::create_dir_all(s.path(d)).unwrap();
        }
        for side in ["shim", "bash"] {
            s.put(&format!("{side}/config"), "");
            s.put(&format!("{side}/providers/pass.sh"), &provider(PASS_TEXT));
            s.put(&format!("{side}/providers/fail.sh"), &provider(FAIL_TEXT));
        }
        s.put("shim/ai-eval", SHIM);
        fs::set_permissions(s.path("shim/ai-eval"), fs::Permissions::from_mode(0o755)).unwrap();
        let reference = Path::new(env!("CARGO_MANIFEST_DIR")).join("../reference/ai-utils");
        fs::copy(reference.join("ai-eval"), s.path("bash/ai-eval")).unwrap();
        fs::copy(reference.join("lib.sh"), s.path("bash/lib.sh")).unwrap();
        s.put(
            "work/task.md",
            "# t\n\n## Tasks\n1. make the file\n\n## Acceptance Criteria\n- the file exists\n",
        );
        s.put("work/bare.md", "# t\n\n## Tasks\n1. nothing to check\n");
        s.put("work/result.md", "## Summary\nmade it\n");
        s
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// `<side>/ai-eval args`, from `work/`, with the scratch `HOME`,
    /// `TASKS_DIR` and `TZ`, and the built `ai` first on `PATH`.
    fn command(&self, side: &str, args: &[&str]) -> Command {
        let bin = Path::new(env!("CARGO_BIN_EXE_ai")).parent().unwrap();
        let mut path = bin.as_os_str().to_owned();
        if let Some(p) = std::env::var_os("PATH") {
            path.push(":");
            path.push(p);
        }
        let mut cmd = Command::new(self.path(&format!("{side}/ai-eval")));
        cmd.args(args)
            .env_clear()
            .env("HOME", self.path("home"))
            .env("TASKS_DIR", self.path("tasks"))
            .env("TZ", "UTC")
            .env("PATH", path)
            .current_dir(self.path("work"))
            .stdin(Stdio::null());
        cmd
    }
}

const ETXTBSY: i32 = 26;

/// `cmd.output()`, retried on ETXTBSY (a parallel test may hold a freshly
/// written script open across its fork).
fn output(cmd: &mut Command) -> Output {
    for _ in 0..50 {
        match cmd.output() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            r => return r.expect("run"),
        }
    }
    panic!("ETXTBSY 50 times");
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// What one invocation leaves: status, stdout, stderr, and `work/out.md`
/// (then removed), `None` when it was never written.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    status: Option<i32>,
    stdout: String,
    stderr: String,
    output: Option<String>,
}

fn invoke(s: &Scratch, side: &str, args: &[&str]) -> Seen {
    let out = output(&mut s.command(side, args));
    let file = s.path("work/out.md");
    let written = fs::read_to_string(&file).ok();
    let _ = fs::remove_file(&file);
    Seen {
        status: out.status.code(),
        stdout: text(&out.stdout),
        stderr: text(&out.stderr),
        output: written,
    }
}

fn seen(status: i32, stdout: &str, stderr: &str, output: Option<&str>) -> Seen {
    Seen {
        status: Some(status),
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
        output: output.map(str::to_owned),
    }
}

/// The seven cases through the shim, each against its expected result; under
/// `AIU_BASHREF=1`, also against bash's `ai-eval` on the same files.
#[test]
fn legacy_eval_matches_bash() {
    let s = Scratch::new();
    let pass = PASS_TEXT.replace("\\n", "\n");
    let fail = FAIL_TEXT.replace("\\n", "\n");
    let cases: Vec<(&str, Vec<&str>, Seen)> = vec![
        (
            "pass, to the output file",
            vec!["--runner", "pass", "task.md", "result.md", "out.md"],
            seen(0, "", "", Some(&pass)),
        ),
        (
            "fail, to stdout",
            vec!["task.md", "result.md", "--runner=fail"],
            seen(1, &fail, "", None),
        ),
        (
            "nothing to grade",
            vec!["--runner", "pass", "bare.md", "result.md", "out.md"],
            seen(2, "", "", None),
        ),
        (
            "missing task file, named as typed",
            vec!["--runner", "pass", "missing.md", "result.md", "out.md"],
            seen(2, "", "ai-eval: task file not found: missing.md\n", None),
        ),
        (
            "an extra positional",
            vec!["task.md", "result.md", "out.md", "more.md"],
            seen(
                2,
                "",
                &format!("ai-eval: unexpected extra argument: more.md\n{USAGE}"),
                None,
            ),
        ),
        (
            "too few positionals",
            vec!["task.md"],
            seen(2, "", USAGE, None),
        ),
        (
            "unknown option",
            vec!["--bogus", "task.md", "result.md"],
            seen(
                2,
                "",
                &format!("ai-eval: unknown option: --bogus\n{USAGE}"),
                None,
            ),
        ),
    ];
    let mut wrong = Vec::new();
    for (what, args, want) in &cases {
        let got = invoke(&s, "shim", args);
        if &got != want {
            wrong.push(format!("shim, {what}: got {got:#?}, want {want:#?}"));
        }
        if bashref() {
            let bash = invoke(&s, "bash", args);
            if got != bash {
                wrong.push(format!("bash, {what}: shim {got:#?}, bash {bash:#?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The variables `ai-task` exports reach the evaluation: `AI_RUNNER` picks
/// the grader when no `--runner` is given, and an `AI_WORKTREE` that is not
/// a directory is a bad invocation (2). Compared with bash under
/// `AIU_BASHREF=1`.
#[test]
fn legacy_eval_reads_the_run_variables() {
    let s = Scratch::new();
    let pass = PASS_TEXT.replace("\\n", "\n");
    let fail = FAIL_TEXT.replace("\\n", "\n");
    let graded = ["task.md", "result.md"];
    type Case<'a> = (&'a str, Vec<&'a str>, Vec<(&'a str, &'a str)>, Seen);
    let cases: Vec<Case> = vec![
        (
            "AI_RUNNER grades",
            graded.to_vec(),
            vec![("AI_RUNNER", "fail")],
            seen(1, &fail, "", None),
        ),
        (
            "--runner wins over AI_RUNNER",
            vec!["--runner", "pass", "task.md", "result.md"],
            vec![("AI_RUNNER", "fail")],
            seen(0, &pass, "", None),
        ),
        (
            "AI_WORKTREE not a directory",
            graded.to_vec(),
            vec![
                ("AI_RUNNER", "pass"),
                ("AI_WORKTREE", "/nonexistent-aiu-wt"),
                ("AI_MAIN_WORKDIR", "/x"),
                ("AI_CONTAINER_PATH", "/c"),
            ],
            seen(
                2,
                "",
                "ai-eval: AI_WORKTREE=/nonexistent-aiu-wt is not a directory, or AI_MAIN_WORKDIR is unset\n",
                None,
            ),
        ),
    ];
    let mut wrong = Vec::new();
    for (what, args, vars, want) in &cases {
        let run = |side: &str| {
            let mut cmd = s.command(side, args);
            cmd.envs(vars.iter().copied());
            let out = output(&mut cmd);
            Seen {
                status: out.status.code(),
                stdout: text(&out.stdout),
                stderr: text(&out.stderr),
                output: None,
            }
        };
        let got = run("shim");
        if &got != want {
            wrong.push(format!("shim, {what}: got {got:#?}, want {want:#?}"));
        }
        if bashref() {
            let bash = run("bash");
            if got != bash {
                wrong.push(format!("bash, {what}: shim {got:#?}, bash {bash:#?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `-h` through the shim prints the usage on stdout, status 0.
#[test]
fn legacy_eval_help_through_shim() {
    let s = Scratch::new();
    let got = invoke(&s, "shim", &["-h"]);
    assert_eq!(got, seen(0, USAGE, "", None));
}

/// Without the shim, `legacy:ai-eval` refuses: it has no script directory.
#[test]
fn legacy_eval_requires_script_dir() {
    let s = Scratch::new();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ai"));
    cmd.args(["legacy:ai-eval", "--", "task.md", "result.md"])
        .env_clear()
        .env("HOME", s.path("home"))
        .env("TASKS_DIR", s.path("tasks"))
        .current_dir(s.path("work"));
    let out = output(&mut cmd);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        text(&out.stderr),
        "ai: legacy:ai-eval must be run through its shim (AI_SCRIPT_DIR unset)\n"
    );
}
