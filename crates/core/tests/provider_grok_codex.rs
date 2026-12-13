//! The compiled `grok` and `codex` providers, on macOS and Linux. The
//! `codex_*` tests port `reference/ai-utils/tests/test_codex.py` method by
//! method; the differential against the `.sh` files is
//! `provider_grok_codex_diff.rs`.

#[macro_use]
mod support;

use ai_core::providers::codex::{self, Codex};
use ai_core::providers::grok::{self, Grok};
use ai_core::providers::{Provider, RunRequest};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::fakecli;

fn reference(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../reference/ai-utils")
        .join(rel)
}

fn fixture(name: &str) -> PathBuf {
    reference(&format!("tests/fixtures/{name}"))
}

// Generated with bash and jq 1.7.1 in `rust:1.99` (`scripts/test-linux`'s
// image), the reference mounted at /ref:
//   source /ref/providers/grok.sh; F=/ref/tests/fixtures/<fixture>
//   printf '%s' "$(ai_json_text $F)" | jq -Rs .      # json_text
//   ai_json_text $F | jq -Rs .                       # json_text_raw
//   ai_usage_table $F /tmp/u; jq -Rs . < /tmp/u      # usage_table
//   ai_is_auth_failure $F; echo $?                   # is_auth_failure
const GROK_TEXT: &str = "Fixture result text for the second provider.\nSecond line, to prove multi-line text survives extraction.";
const GROK_USAGE: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read | Cost |\n|-------|-------|--------|------------|------|\n| model-tier-camel | 2210 | 640 | 15980 | $0.0121 |\n| model-tier-snake | 480 | 130 | 0 | $0.0066 |\n\n**Total cost:** $0.0187\n\n**Session:** aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee\n";
const NOCOST_TEXT: &str = "Fixture with usage counts but no cost fields anywhere, which is what some auth paths actually return.";
const NOCOST_USAGE: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read | Cost |\n|-------|-------|--------|------------|------|\n| model-tier-nocost | 1020 | 310 | n/a | $n/a |\n\n**Total cost:** $n/a\n";
// `ai_usage_table /tmp/nope /tmp/u` (missing), then on an empty file.
const GROK_MISSING_USAGE: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read | Cost |\n|-------|-------|--------|------------|------|\n| (none reported) | n/a | n/a | n/a | $n/a |\n\n**Total cost:** $n/a\n";
const GROK_EMPTY_USAGE: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read | Cost |\n|-------|-------|--------|------------|------|\n| (none reported) | n/a | n/a | n/a | $n/a |\n\n**Total cost:** $\n";

// ── grok ───────────────────────────────────────────────────────────────────

/// `grok-result.json` has the session line, `grok-result-nocost.json` not.
#[test]
fn grok_fixtures_parse_identically() {
    let p = Grok::new(None);

    let f = fixture("grok-result.json");
    assert_eq!(p.json_text(&f), GROK_TEXT);
    assert_eq!(p.json_text_raw(&f), format!("{GROK_TEXT}\n").into_bytes());
    assert_eq!(p.usage_table(&f), GROK_USAGE);
    assert!(!p.is_auth_failure(&f));

    let f = fixture("grok-result-nocost.json");
    assert_eq!(p.json_text(&f), NOCOST_TEXT);
    assert_eq!(p.json_text_raw(&f), format!("{NOCOST_TEXT}\n").into_bytes());
    assert_eq!(p.usage_table(&f), NOCOST_USAGE);
    assert!(!p.is_auth_failure(&f));

    // A capture of the other CLI reads as empty: no `.result` fallback.
    let f = fixture("claude-result.json");
    assert_eq!(p.json_text(&f), "");
}

#[test]
fn grok_missing_and_empty_captures() {
    let p = Grok::new(None);
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("missing.json");
    assert_eq!(p.json_text(&missing), "");
    assert_eq!(p.json_text_raw(&missing), b"");
    assert!(!p.is_auth_failure(&missing));
    assert_eq!(p.usage_table(&missing), GROK_MISSING_USAGE);
    let empty = tmp.path().join("empty.json");
    fs::write(&empty, "").unwrap();
    assert_eq!(p.usage_table(&empty), GROK_EMPTY_USAGE);
    // `jq -e '.sessionId // .session_id'`: the snake_case key is read too.
    let f = tmp.path().join("s.json");
    fs::write(&f, r#"{"session_id":"s-1","totalCostUSD":2}"#).unwrap();
    assert!(
        p.usage_table(&f)
            .ends_with("\n**Total cost:** $2\n\n**Session:** s-1\n"),
        "{}",
        p.usage_table(&f)
    );
}

#[test]
fn grok_auth_patterns_are_verbatim() {
    let src = fs::read_to_string(reference("providers/grok.sh")).unwrap();
    assert!(src.contains(&format!("local strong='{}'\n", grok::STRONG)));
    assert!(src.contains(&format!("local broad='{}'\n", grok::BROAD)));
}

/// The envelope test reads `.result`, not grok's own `.text`: a completed
/// grok capture whose text quotes a third party's 401 still matches
/// `broad` (a quirk of the file, reproduced).
#[test]
fn grok_envelope_reads_result() {
    let p = Grok::new(None);
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("c.json");
    fs::write(&f, r#"{"type":"result","text":"The API said HTTP 401."}"#).unwrap();
    assert!(p.is_auth_failure(&f));
    fs::write(&f, r#"{"type":"result","result":"The API said HTTP 401."}"#).unwrap();
    assert!(!p.is_auth_failure(&f));
    // `strong` is scanned everywhere, envelope or not.
    fs::write(&f, r#"{"result":"ok","error":"XAI_API_KEY missing"}"#).unwrap();
    assert!(p.is_auth_failure(&f));
    fs::write(&f, "couldn't start session\n").unwrap();
    assert!(p.is_auth_failure(&f));
}

#[test]
fn grok_model_alias_and_preamble() {
    let p = Grok::new(None);
    for (raw, want) in [
        ("", ""),
        ("build", "grok-build"),
        ("Build", "Build"),
        ("build\n", "build"),
        ("grok-x", "grok-x"),
        (" build", " build"),
    ] {
        assert_eq!(p.model_alias(raw), want, "{raw:?}");
    }
    let tmp = tempfile::tempdir().unwrap();
    let task = tmp.path().join("t.md");
    fs::write(&task, "## Workflow\n").unwrap();
    assert_eq!(p.preamble_extra(&task), "");
    assert_eq!(p.preamble_extra(Path::new("")), "");
}

// ── codex: test_codex.py ───────────────────────────────────────────────────

/// `CodexProviderTests`: a capture file in a temp directory.
struct Events {
    tmp: tempfile::TempDir,
    capture: PathBuf,
}

impl Events {
    fn new() -> Events {
        let tmp = tempfile::tempdir().unwrap();
        let capture = tmp.path().join("events.jsonl");
        Events { tmp, capture }
    }

    /// `self.events(*events)`: one JSON document per line.
    fn events(&self, lines: &[&str]) {
        let mut s = String::new();
        for l in lines {
            s += l;
            s.push('\n');
        }
        fs::write(&self.capture, s).unwrap();
    }

    fn append(&self, s: &str) {
        let mut b = fs::read(&self.capture).unwrap();
        b.extend_from_slice(s.as_bytes());
        fs::write(&self.capture, b).unwrap();
    }

    fn completed(&self, text: &str) {
        let msg = serde_json::to_string(text).unwrap();
        self.events(&[
            r#"{"type": "turn.started"}"#,
            r#"{"type": "item.completed", "item": {"type": "agent_message", "text": "Working"}}"#,
            &format!(
                r#"{{"type": "item.completed", "item": {{"type": "agent_message", "text": {msg}}}}}"#
            ),
            r#"{"type": "turn.completed", "usage": {"input_tokens": 100, "output_tokens": 20, "cached_input_tokens": 80}}"#,
        ]);
    }
}

// From bash in `rust:1.99`: `source /ref/providers/codex.sh;
// ai_usage_table F /tmp/u; jq -Rs . < /tmp/u`, F the `completed()` stream,
// then a missing file.
const CODEX_USAGE: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read |\n|-------|-------|--------|------------|\n| (not reported) | 100 | 20 | 80 |\n\n**Total cost:** $n/a\n";
const CODEX_NO_USAGE: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read |\n|-------|-------|--------|------------|\n| (not reported) | n/a | n/a | n/a |\n\n**Total cost:** $n/a\n";

#[test]
fn codex_final_message_and_usage() {
    let p = Codex::new(None);
    let ev = Events::new();
    ev.completed("VERDICT: PASS");
    assert_eq!(p.json_text(&ev.capture), "VERDICT: PASS");
    assert_eq!(p.json_text_raw(&ev.capture), b"VERDICT: PASS\n");
    let table = p.usage_table(&ev.capture);
    assert!(table.contains("| (not reported) | 100 | 20 | 80 |"));
    assert!(table.contains("**Total cost:** $n/a"));
    assert_eq!(table, CODEX_USAGE);
}

#[test]
fn codex_incomplete_failed_and_malformed_are_empty() {
    let p = Codex::new(None);
    let ev = Events::new();
    let msg =
        r#"{"type": "item.completed", "item": {"type": "agent_message", "text": "VERDICT: PASS"}}"#;
    ev.events(&[msg]);
    assert_eq!(p.json_text(&ev.capture), "");
    ev.events(&[
        msg,
        r#"{"type": "turn.failed", "error": {"message": "failed"}}"#,
    ]);
    assert_eq!(p.json_text(&ev.capture), "");
    ev.completed("VERDICT: PASS");
    ev.append(r#"{"type":"#);
    assert_eq!(p.json_text(&ev.capture), "");
    assert_eq!(p.json_text_raw(&ev.capture), b"");
    // bash returns 1 for a missing file; the trait has no status: empty.
    let missing = ev.tmp.path().join("missing");
    assert_eq!(p.json_text(&missing), "");
    assert_eq!(p.json_text_raw(&missing), b"");
}

#[test]
fn codex_new_turn_does_not_reuse_old_answer() {
    let p = Codex::new(None);
    let ev = Events::new();
    ev.completed("VERDICT: PASS");
    ev.append("{\"type\":\"turn.started\"}\n");
    assert_eq!(p.json_text(&ev.capture), "");
}

#[test]
fn codex_auth_errors_only_not_agent_or_tool_output() {
    let p = Codex::new(None);
    let ev = Events::new();
    ev.completed("API returned 401 Unauthorized; documentation mentions codex login");
    assert!(!p.is_auth_failure(&ev.capture));
    ev.events(&[
        r#"{"type": "item.completed", "item": {"type": "command_execution", "aggregated_output": "401 Unauthorized"}}"#,
    ]);
    assert!(!p.is_auth_failure(&ev.capture));
    for event in [
        r#"{"type": "error", "message": "401 Unauthorized"}"#,
        r#"{"type": "turn.failed", "error": {"message": "refresh_token_reused"}}"#,
    ] {
        ev.events(&[event]);
        assert!(p.is_auth_failure(&ev.capture), "{event}");
    }
    fs::write(&ev.capture, "Please run codex login\n").unwrap();
    assert!(p.is_auth_failure(&ev.capture));
    fs::write(&ev.capture, "429 rate limit\n").unwrap();
    assert!(!p.is_auth_failure(&ev.capture));
}

#[test]
fn codex_auth_pattern_is_verbatim() {
    let src = fs::read_to_string(reference("providers/codex.sh")).unwrap();
    assert!(src.contains(&format!("    '{}'\n", codex::AUTH)));
}

/// What bash's `$(…)` does to the scanned text: NUL bytes are dropped (so
/// `4\0 01` joins into `401`), and an error raised by a later event drops
/// the messages jq printed before it (`|| errors=""`).
#[test]
fn codex_auth_scans_after_command_substitution() {
    let p = Codex::new(None);
    let ev = Events::new();
    fs::write(&ev.capture, b"HTTP 4\x0001\n").unwrap();
    assert!(p.is_auth_failure(&ev.capture));
    fs::write(&ev.capture, "HTTP 4010\n").unwrap();
    assert!(!p.is_auth_failure(&ev.capture));
    ev.events(&[
        r#"{"type":"error","message":"401 Unauthorized"}"#,
        r#"{"type":"turn.failed","error":"x"}"#,
    ]);
    assert!(!p.is_auth_failure(&ev.capture));
    // A line that is not an event object: the whole file is plain text.
    ev.events(&[r#"{"type":"item.completed","item":{"text":"401"}}"#, "3"]);
    assert!(p.is_auth_failure(&ev.capture));
}

#[test]
fn codex_missing_usage_and_model_passthrough() {
    let p = Codex::new(None);
    let ev = Events::new();
    let table = p.usage_table(&ev.capture);
    assert!(table.contains("| (not reported) | n/a | n/a | n/a |"));
    assert_eq!(table, CODEX_NO_USAGE);
    assert_eq!(p.model_alias(""), "");
    assert_eq!(p.model_alias("custom-model"), "custom-model");
    assert_eq!(p.model_alias("x\n\n"), "x");
    assert_eq!(p.preamble_extra(Path::new("")), "");
}

// ── run ────────────────────────────────────────────────────────────────────

struct Fake {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Fake {
    /// The fake CLI installed as `name` in `<tmp>/bin`.
    fn new(name: &str) -> Fake {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fakecli::install(&root.join("bin"), name);
        fs::create_dir(root.join("rec")).unwrap();
        Fake { _tmp: tmp, root }
    }

    fn cli_path(&self, rest: &str) -> OsString {
        format!("{}:{rest}", self.root.join("bin").display()).into()
    }

    fn request(&self, prompt: &str, model: &str, env: &[(&str, &str)]) -> RunRequest {
        let mut all = vec![(
            "FAKE_RECORD".to_owned(),
            self.root.join("rec").display().to_string(),
        )];
        all.extend(env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        RunRequest {
            prompt: prompt.into(),
            model: model.into(),
            workdir: None,
            timeout: Duration::from_secs(5),
            json_out: self.root.join("out"),
            err_out: self.root.join("err"),
            env: all,
        }
    }

    fn record(&self) -> fakecli::Record {
        fakecli::read(&self.root.join("rec"), &[])
    }
}

fn args(v: &[&str]) -> Option<Vec<Vec<u8>>> {
    Some(v.iter().map(|s| s.as_bytes().to_vec()).collect())
}

/// `test_invocation_quoting_streams_status_and_shell_options`, with the
/// fake installed as `timeout` so the whole command line is recorded.
/// The shell-option checks (`[[ $- == *e* ]]`) have no counterpart: `run`
/// changes no caller state.
#[test]
fn codex_invocation_quoting_streams_status() {
    let fx = Fake::new("timeout");
    let p = Codex::new(Some(fx.cli_path("/usr/bin:/bin")));
    let ev = Events::new();
    ev.completed("VERDICT: PASS");
    fs::write(fx.root.join("warn"), "CLI warning\n").unwrap();
    let directory = fx.root.join("directory with spaces");
    fs::create_dir(&directory).unwrap();
    let prompt = "-literal $(not-a-command)\nsecond line";
    let (events, warn) = (
        ev.capture.display().to_string(),
        fx.root.join("warn").display().to_string(),
    );
    let mut req = fx.request(
        prompt,
        "model [literal]",
        &[("FAKE_STDOUT_FILE", &events), ("FAKE_STDERR_FILE", &warn)],
    );
    req.workdir = Some(directory.clone());
    assert_eq!(p.run(&req).unwrap(), 0);
    assert_eq!(
        fs::read(&req.json_out).unwrap(),
        fs::read(&ev.capture).unwrap()
    );
    assert_eq!(fs::read_to_string(&req.err_out).unwrap(), "CLI warning\n");
    let rec = fx.record();
    assert_eq!(rec.stdin, Some(format!("{prompt}\n").into_bytes()));
    let dir = directory.display().to_string();
    assert_eq!(
        rec.argv,
        args(&[
            "5",
            "codex",
            "exec",
            "--json",
            "--color",
            "never",
            "--skip-git-repo-check",
            "--dangerously-bypass-approvals-and-sandbox",
            "--model",
            "model [literal]",
            "--cd",
            &dir,
            "-",
        ])
    );
    // No `cd`: the CLI runs where the caller is.
    assert_ne!(rec.cwd, Some(format!("{dir}\n").into_bytes()));

    let req = fx.request("prompt", "", &[("FAKE_RC", "7")]);
    assert_eq!(p.run(&req).unwrap(), 7);
    let rec = fx.record();
    assert!(!rec.argv.unwrap().iter().any(|a| a == b"--model"));
    assert_eq!(rec.stdin, Some(b"prompt\n".to_vec()));

    // A workdir that is not a directory gives no `--cd`.
    let mut req = fx.request("prompt", "", &[]);
    req.workdir = Some(fx.root.join("warn"));
    assert_eq!(p.run(&req).unwrap(), 0);
    assert!(!fx.record().argv.unwrap().iter().any(|a| a == b"--cd"));
}

/// The 124 of `test_invocation_quoting…`, with GNU `timeout` (the trait
/// takes whole seconds: 3 s against a 30 s sleep, where Python used 0.1 s
/// against 2 s, so the fake has recorded its stdin long before it is
/// stopped, even under load). Pinned on Linux by `codex_run_matches_bash`
/// too. Skipped only on a Mac without coreutils; on Linux a missing GNU
/// `timeout` is a failure.
#[test]
fn codex_timeout_is_124() {
    let rest = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin";
    let found = rest
        .split(':')
        .any(|d| Path::new(d).join("timeout").is_file());
    #[cfg(target_os = "linux")]
    assert!(found, "no GNU timeout on {rest}");
    if !found {
        eprintln!("skipped: no GNU timeout on {rest}");
        return;
    }
    let fx = Fake::new("codex");
    let p = Codex::new(Some(fx.cli_path(rest)));
    let mut req = fx.request("prompt", "", &[("FAKE_SLEEP", "30")]);
    req.timeout = Duration::from_secs(3);
    assert_eq!(p.run(&req).unwrap(), 124);
    assert_eq!(fx.record().stdin, Some(b"prompt\n".to_vec()));
}

#[test]
fn grok_run_command_line() {
    let fx = Fake::new("timeout");
    let p = Grok::new(Some(fx.cli_path("/usr/bin:/bin")));
    let wd = fx.root.join("w d");
    fs::create_dir(&wd).unwrap();
    let mut req = fx.request("-p x\n\n", "grok-x", &[("AI_RUNNER", "grok")]);
    req.workdir = Some(wd.clone());
    assert_eq!(p.run(&req).unwrap(), 0);
    let rec = fx.record();
    let w = wd.display().to_string();
    assert_eq!(
        rec.argv,
        args(&[
            "5",
            "grok",
            "-p",
            "-p x\n\n",
            "--always-approve",
            "--model",
            "grok-x",
            "--cwd",
            &w,
            "--output-format",
            "json",
        ])
    );
    assert_eq!(rec.stdin, Some(Vec::new()));
    assert_ne!(rec.cwd, Some(format!("{w}\n").into_bytes()));
    let env = rec.env.unwrap();
    assert_eq!(env.get(&b"AI_RUNNER"[..]), Some(&b"grok".to_vec()));

    req.model.clear();
    req.workdir = Some(fx.root.join("nowhere"));
    assert_eq!(p.run(&req).unwrap(), 0);
    assert_eq!(
        fx.record().argv,
        args(&[
            "5",
            "grok",
            "-p",
            "-p x\n\n",
            "--always-approve",
            "--output-format",
            "json",
        ])
    );
}

/// Not `exec`ed: bash's message is `timeout: command not found` (after
/// its `file: line N: ` prefix), not `exec`'s.
#[test]
fn run_without_timeout_binary() {
    let fx = Fake::new("timeout");
    let empty = fx.root.join("empty");
    fs::create_dir(&empty).unwrap();
    let providers: [Box<dyn Provider>; 2] = [
        Box::new(Grok::new(Some(empty.clone().into_os_string()))),
        Box::new(Codex::new(Some(empty.into_os_string()))),
    ];
    for p in providers {
        let req = fx.request("p", "", &[]);
        assert_eq!(p.run(&req).unwrap(), 127, "{}", p.name());
        assert_eq!(fs::read(&req.json_out).unwrap(), b"");
        assert_eq!(
            fs::read_to_string(&req.err_out).unwrap(),
            "timeout: command not found\n"
        );
    }
}

#[test]
fn run_captures_and_signal() {
    let fx = Fake::new("timeout");
    fs::write(fx.root.join("so"), "{\"text\":\"x\"}\n").unwrap();
    fs::write(fx.root.join("se"), "warn\n").unwrap();
    let so = fx.root.join("so").display().to_string();
    let se = fx.root.join("se").display().to_string();
    let providers: [Box<dyn Provider>; 2] = [
        Box::new(Grok::new(Some(fx.cli_path("/usr/bin:/bin")))),
        Box::new(Codex::new(Some(fx.cli_path("/usr/bin:/bin")))),
    ];
    for p in providers {
        let req = fx.request(
            "p",
            "",
            &[
                ("FAKE_STDOUT_FILE", &so),
                ("FAKE_STDERR_FILE", &se),
                ("FAKE_RC", "3"),
            ],
        );
        assert_eq!(p.run(&req).unwrap(), 3, "{}", p.name());
        assert_eq!(
            fs::read_to_string(&req.json_out).unwrap(),
            "{\"text\":\"x\"}\n"
        );
        assert_eq!(fs::read_to_string(&req.err_out).unwrap(), "warn\n");
        let req = fx.request("p", "", &[("FAKE_SIGNAL", "TERM")]);
        assert_eq!(p.run(&req).unwrap(), 143, "{}", p.name());
    }
}

// ── test_codex.py, black-box: `ai-eval --runner codex` ─────────────────────

/// `CodexProviderTests`' black-box setup: a tasks tree under the work
/// directory, the compiled codex resolved by name (`--runner codex`, no
/// providers directory holds a `codex.sh`), and the file-scripted fake
/// `codex` first on `cli_path`. The fake prints the capture on stdout and
/// `CLI warning` on stderr, as `fake_cli`.
struct EvalSetup {
    work: tempfile::TempDir,
    fake: fakecli::Scripted,
    cli_path: OsString,
}

impl EvalSetup {
    fn new() -> EvalSetup {
        let work = tempfile::Builder::new()
            .prefix("ai-utils-codex-")
            .tempdir()
            .unwrap();
        let bin = work.path().join("bin");
        let fake = fakecli::install_scripted(&bin, "codex", &work.path().join("fake"));
        let mut cli_path = bin.into_os_string();
        cli_path.push(":");
        cli_path.push(std::env::var_os("PATH").unwrap_or_default());
        fs::create_dir_all(work.path().join("tasks/projects")).unwrap();
        EvalSetup {
            work,
            fake,
            cli_path,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.work.path().join(rel)
    }

    /// `self.events(...)`, the fake answering with it.
    fn events(&self, lines: &[&str]) {
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        self.fake
            .script(Some(body.as_bytes()), Some(b"CLI warning\n"), 0);
    }

    /// `ai-eval --runner codex TASK REPORT VERDICT` with `HOME` = `home`:
    /// the code, the report, stderr, and the prompt the fake read.
    fn eval(&self, home: &Path) -> (u8, Option<String>, String, String) {
        use ai_core::config::Config;
        use ai_core::ctx::Ctx;
        use ai_core::eval::{EvalArgs, evaluate};
        use ai_core::tree::Tree;
        self.fake.clear();
        let ctx = Ctx {
            tree: Tree::new(self.path("tasks")),
            cfg: Config::parse("", home),
            providers_dir: None,
            cli_path: Some(self.cli_path.clone()),
            home: home.to_path_buf(),
        };
        let (task, report) = (self.path("task.md"), self.path("report.md"));
        let args = EvalArgs {
            task_file: &task,
            result_file: &report,
            runner_flag: Some("codex"),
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
        let prompt = self
            .fake
            .records()
            .first()
            .and_then(|r| r.stdin.clone())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        (
            ev.code.code(),
            ev.report,
            String::from_utf8_lossy(&err).into_owned(),
            prompt,
        )
    }
}

/// `self.completed()`.
const COMPLETED: [&str; 4] = [
    r#"{"type": "turn.started"}"#,
    r#"{"type": "item.completed", "item": {"type": "agent_message", "text": "Working"}}"#,
    r#"{"type": "item.completed", "item": {"type": "agent_message", "text": "VERDICT: PASS"}}"#,
    r#"{"type": "turn.completed", "usage": {"input_tokens": 100, "output_tokens": 20, "cached_input_tokens": 80}}"#,
];

/// `test_evaluator_accepts_provider_result_and_defers_auth`: a completed
/// turn grades 0 with the project instructions in the prompt; a
/// `turn.failed` 401 is inconclusive (3). Departure: the python test
/// writes the verdict to a file; here the report is returned (what bash
/// writes there).
#[test]
fn codex_evaluator_accepts_provider_result_and_defers_auth() {
    let s = EvalSetup::new();
    s.events(&COMPLETED);
    let instructions = s.path("project rules.md");
    fs::write(
        &instructions,
        "PROJECT RULE: preserve the existing database.\n",
    )
    .unwrap();
    fs::write(
        s.path("tasks/projects/example.md"),
        format!("## CLAUDE.md\n`{}`\n", instructions.display()),
    )
    .unwrap();
    fs::write(
        s.path("task.md"),
        "## Project\nexample\n## Acceptance Criteria\n- The work is complete\n",
    )
    .unwrap();
    fs::write(s.path("report.md"), "## Summary\nThe work is complete\n").unwrap();
    let home = s.path("home");
    let (code, report, err, prompt) = s.eval(&home);
    assert_eq!(code, 0, "{err}");
    assert!(report.unwrap_or_default().contains("VERDICT: PASS"));
    assert!(
        prompt.contains("PROJECT RULE: preserve the existing database.\n"),
        "{prompt}"
    );

    s.events(&[r#"{"type": "turn.failed", "error": {"message": "401 Unauthorized"}}"#]);
    let (code, _, err, _) = s.eval(&home);
    assert_eq!(code, 3, "{err}");
}

/// `test_project_instruction_resolution`, through the grading prompt
/// (the python test calls `project_instructions` after `load_provider
/// codex`; here `ai-eval --runner codex` embeds its output, so each check
/// is on the prompt the fake read). Departure: "prints nothing" reads as
/// "the prompt has no instruction block".
#[test]
fn codex_project_instruction_resolution() {
    let s = EvalSetup::new();
    s.events(&COMPLETED);
    let projects = s.path("tasks/projects");
    let project = projects.join("example.md");
    let rules = projects.join("rules with spaces.md");
    let text = "Unique project instructions\nSecond line\n";
    fs::write(&rules, text).unwrap();
    fs::write(s.path("report.md"), "## Summary\ndone\n").unwrap();
    let task = |proj: &str| {
        fs::write(
            s.path("task.md"),
            format!("## Project\n{proj}\n## Acceptance Criteria\n- done\n"),
        )
        .unwrap();
    };
    task("example");
    let home = s.path("home");
    const BEGIN: &str = "--- BEGIN PROJECT INSTRUCTIONS ---";

    for reference in [rules.display().to_string(), "rules with spaces.md".into()] {
        fs::write(
            &project,
            format!("## CLAUDE.md\n\n`{reference}`\n\n## Notes\nOther context\n"),
        )
        .unwrap();
        let (code, _, err, prompt) = s.eval(&home);
        assert_eq!(code, 0, "{err}");
        assert!(prompt.contains(text), "{reference}: {prompt}");
        assert!(!prompt.contains("Other context"), "{reference}");
    }

    // `~/` is HOME.
    fs::write(&project, "## CLAUDE.md\n`~/rules with spaces.md`\n").unwrap();
    assert!(s.eval(&projects).3.contains(text));

    // `## Instructions` takes precedence.
    fs::write(
        &project,
        "## Instructions\n`rules with spaces.md`\n## CLAUDE.md\nmissing\n",
    )
    .unwrap();
    assert!(s.eval(&home).3.contains(text));

    // Never evaluated: reported unreadable, nothing run.
    fs::write(&project, "## CLAUDE.md\n`$(touch injected)`\n").unwrap();
    let (code, _, err, prompt) = s.eval(&home);
    assert_eq!(code, 0, "{err}");
    assert!(prompt.contains("could not be read"), "{prompt}");
    assert!(err.contains("unavailable"), "{err}");
    assert!(!s.path("injected").exists());
    assert!(!projects.join("injected").exists());
    assert!(!Path::new("injected").exists());

    // No reference, no project file: no block.
    fs::write(&project, "## Notes\nNo instruction reference\n").unwrap();
    assert!(!s.eval(&home).3.contains(BEGIN));
    task("absent");
    assert!(!s.eval(&home).3.contains(BEGIN));
}
