//! The compiled `grok` and `codex` providers against
//! `reference/ai-utils/providers/{grok,codex}.sh` (Linux, `AIU_BASHREF=1`).
//!
//! - `grok_matches_bash`, `codex_matches_bash`: the parsing functions,
//!   compiled against the file run by `ShellProvider`, over a corpus of
//!   captures, aliases and task files.
//! - `grok_run_matches_bash`, `codex_run_matches_bash`: `run` with the fake
//!   CLI first on the path, against `ai_run` sourced from the file: what the
//!   CLI received (argv, stdin, cwd, environment), both captures and the
//!   status.

#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::providers::codex::Codex;
use ai_core::providers::grok::Grok;
use ai_core::providers::shell::ShellProvider;
use ai_core::providers::{Provider, RunRequest};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use support::fakecli;

fn reference(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../reference/ai-utils")
        .join(rel)
}

fn provider_file(runner: &str) -> PathBuf {
    reference(&format!("providers/{runner}.sh"))
}

fn shell(runner: &str) -> ShellProvider {
    let cfg = Config::parse("", Path::new("/nonexistent"));
    ShellProvider::load(runner.into(), provider_file(runner), &cfg).unwrap()
}

fn compiled(runner: &str, cli_path: Option<OsString>) -> Box<dyn Provider> {
    match runner {
        "grok" => Box::new(Grok::new(cli_path)),
        "codex" => Box::new(Codex::new(cli_path)),
        _ => unreachable!(),
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

type Corpus = Vec<(String, Option<Vec<u8>>)>;

/// The five reference fixtures, each provider reading the others' as
/// wrong-CLI captures.
fn fixtures(c: &mut Corpus) {
    for f in [
        "claude-result.json",
        "auth-401.txt",
        "third-party-401-result.json",
        "grok-result.json",
        "grok-result-nocost.json",
    ] {
        c.push((
            f.to_owned(),
            Some(fs::read(reference(&format!("tests/fixtures/{f}"))).unwrap()),
        ));
    }
}

/// Capture shapes neither provider expects (Task 2's).
fn odd_shapes(c: &mut Corpus) {
    let mut add = |name: &str, b: &[u8]| c.push((name.to_owned(), Some(b.to_vec())));
    add("empty", b"");
    add("blank lines", b"\n\n");
    add("non-object top level", b"[1,2]\n");
    add("string top level", b"\"x\"\n");
    add("number top level", b"3\n");
    add("NUL bytes", b"{\"text\":\"a\"}\x00\x00\n");
    add("stderr dump", b"Error: something went wrong\n  at line 3\n");
    add("invalid UTF-8 text", b"\xff\xfe not json \xc3\n");
}

// ── grok corpus ────────────────────────────────────────────────────────────

/// One example of each alternative of grok's `strong`, then of `broad`.
const GROK_STRONG: &[&str] = &[
    "API Error: 401",
    "XAI_API_KEY",
    "xai_api_key not set",
    "couldn't start session",
    "couldnt create session",
    "COULDN’T START SESSION",
];
const GROK_BROAD: &[&str] = &[
    "HTTP 401",
    "status 401",
    "status401",
    "Invalid authentication",
    "authentication failed",
    "Authentication error",
    "authentication required",
    "Failed to authenticate",
    "not authenticated",
    "Unauthorized",
    "OAuth token",
    "invalid api key",
    "invalid_api_key",
    "missing-api-key",
    "auth token expired",
    "Auth is invalid",
];

fn grok_corpus() -> Corpus {
    let mut c = Vec::new();
    fixtures(&mut c);
    odd_shapes(&mut c);
    let mut add = |name: &str, b: &[u8]| c.push((name.to_owned(), Some(b.to_vec())));
    for (name, v) in [
        ("false", "false"),
        ("null", "null"),
        ("number", "42"),
        ("float", "1.50"),
        ("zero", "0"),
        ("object", r#"{"a":[1,"x"]}"#),
        ("array", r#"[1,"x",{"b":null}]"#),
        ("trailing newlines", r#""text\n\n\n""#),
        ("only newlines", r#""\n\n""#),
        ("empty string", r#""""#),
        ("escaped NUL", r#""a\u0000b""#),
        ("only NUL", r#""\u0000""#),
        ("curly apostrophe", r#""it’s done""#),
    ] {
        add(
            &format!("text {name}"),
            format!(r#"{{"text":{v},"total_cost_usd":{v},"sessionId":{v}}}"#).as_bytes(),
        );
        add(
            &format!("camel {name}"),
            format!(r#"{{"text":"t","totalCostUSD":{v},"session_id":{v}}}"#).as_bytes(),
        );
        add(
            &format!("both falsy then {name}"),
            format!(
                r#"{{"total_cost_usd":false,"totalCostUSD":{v},"sessionId":null,"session_id":{v}}}"#
            )
            .as_bytes(),
        );
    }
    add(
        "result only (the other CLI's field)",
        br#"{"result":"from the other CLI","sessionId":"s"}"#,
    );
    add(
        "text and result",
        br#"{"text":"t","result":"r","total_cost_usd":1,"totalCostUSD":2}"#,
    );
    add(
        "two documents",
        b"{\"text\":\"a\",\"sessionId\":\"s1\"}\n{\"text\":\"b\",\"total_cost_usd\":2}\n",
    );
    add(
        "two documents, session in the second",
        b"{\"text\":\"a\"}\n{\"session_id\":\"s2\"}\n",
    );
    add(
        "invalid tail",
        b"{\"text\":\"a\",\"total_cost_usd\":1,\"sessionId\":\"s\",\"modelUsage\":{\"m\":{}}}\ngarbage\n",
    );
    add(
        "non-object then object",
        b"3\n{\"text\":\"b\",\"modelUsage\":{\"m\":{}},\"sessionId\":\"s\"}\n",
    );
    add(
        "invalid UTF-8",
        b"{\"text\":\"a\xff\xfeb\xc3\",\"modelUsage\":{\"m\xff\":{\"inputTokens\":1}}}\n",
    );
    add(
        "CRLF",
        b"{\r\n  \"text\": \"x\\r\\ny\",\r\n  \"sessionId\": \"s\"\r\n}\r\n",
    );
    add(
        "modelUsage empty",
        br#"{"text":"x","modelUsage":{},"total_cost_usd":1}"#,
    );
    add(
        "modelUsage snake_case",
        br#"{"text":"x","modelUsage":{"m":{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cost_usd":0.5}}}"#,
    );
    add(
        "modelUsage camel wins over snake",
        br#"{"modelUsage":{"m":{"inputTokens":0,"input_tokens":9,"outputTokens":null,"output_tokens":8,"costUSD":false,"cost_usd":7}}}"#,
    );
    add(
        "modelUsage value not an object",
        br#"{"modelUsage":{"a":{"inputTokens":1},"b":5,"c":{}}}"#,
    );
    add("modelUsage a string", br#"{"modelUsage":"abc"}"#);
    add(
        "modelUsage an array",
        br#"{"modelUsage":[{"inputTokens":1}]}"#,
    );
    add("modelUsage false", br#"{"modelUsage":false,"sessionId":0}"#);
    for (i, p) in GROK_STRONG.iter().chain(GROK_BROAD).enumerate() {
        let q = json_str(p);
        add(
            &format!("auth {i} stderr"),
            format!("warning: x\n{p}\n").as_bytes(),
        );
        add(
            &format!("auth {i} stderr CRLF"),
            format!("{p}\r\n").as_bytes(),
        );
        // The envelope test reads `.result`: grok's own `.text` does not
        // protect it (a quirk of the file).
        add(
            &format!("auth {i} completed text"),
            format!(r#"{{"type":"result","text":{q}}}"#).as_bytes(),
        );
        add(
            &format!("auth {i} completed result"),
            format!(r#"{{"type":"result","result":{q}}}"#).as_bytes(),
        );
        add(
            &format!("auth {i} empty result"),
            format!(r#"{{"result":"","error":{q}}}"#).as_bytes(),
        );
        add(
            &format!("auth {i} false result"),
            format!(r#"{{"result":false,"error":{q}}}"#).as_bytes(),
        );
        add(
            &format!("auth {i} NUL result"),
            format!(r#"{{"result":"\u0000","error":{q}}}"#).as_bytes(),
        );
    }
    add("auth split by NUL", b"API Error: \x00401\nHTTP\x00401\n");
    add("auth after NUL", b"x\x00XAI_API_KEY\n");
    add(
        "auth long s",
        "Un\u{17f}upported; unauthoriz\u{17f}d\n".as_bytes(),
    );
    add("auth in invalid UTF-8", b"\xff Unauthorized \xfe\n");
    add(
        "agent quotes a limit and a 401 in .text",
        br#"{"type":"result","text":"The API said: usage limit reached, then 429, then HTTP 401 Unauthorized."}"#,
    );
    c.push(("missing file".to_owned(), None));
    c
}

// ── codex corpus ───────────────────────────────────────────────────────────

/// One example of each alternative of codex's pattern.
const CODEX_AUTH: &[&str] = &[
    "401",
    "HTTP 401 from upstream",
    "Unauthorized",
    "invalid api key",
    "Incorrect API key provided",
    "missing_api_key",
    "Authentication failed",
    "authentication required",
    "Authentication error",
    "Failed to authenticate",
    "failed to refresh the access token",
    "refresh_token_reused",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "Your access token has expired",
    "token was revoked",
    "You are not logged in",
    "not signed in",
    "Please log in again",
    "please run the login command",
    "please sign in",
    "Run codex login",
    "You’re not logged in",
];

const STARTED: &str = r#"{"type":"turn.started"}"#;
const DONE: &str = r#"{"type":"turn.completed","usage":{"input_tokens":100,"output_tokens":20,"cached_input_tokens":80}}"#;

fn message(text: &str) -> String {
    format!(
        r#"{{"type":"item.completed","item":{{"type":"agent_message","text":{}}}}}"#,
        json_str(text)
    )
}

fn jsonl(lines: &[&str]) -> Vec<u8> {
    let mut s = String::new();
    for l in lines {
        s += l;
        s.push('\n');
    }
    s.into_bytes()
}

fn codex_corpus() -> Corpus {
    let mut c = Vec::new();
    fixtures(&mut c);
    odd_shapes(&mut c);
    let mut add = |name: &str, b: &[u8]| c.push((name.to_owned(), Some(b.to_vec())));
    let pass = message("VERDICT: PASS");
    let completed = jsonl(&[STARTED, &message("Working"), &pass, DONE]);
    add("completed", &completed);
    for n in 0..completed.len() {
        // Every prefix: a stream with a truncated last line.
        add(&format!("prefix {n}"), &completed[..n]);
    }
    add("no turn.completed", &jsonl(&[&pass]));
    add(
        "turn.failed after a message",
        &jsonl(&[
            STARTED,
            &pass,
            r#"{"type":"turn.failed","error":{"message":"failed"}}"#,
        ]),
    );
    add(
        "turn.started resets the text",
        &jsonl(&[STARTED, &pass, DONE, STARTED]),
    );
    add(
        "second turn completes",
        &jsonl(&[STARTED, &pass, DONE, STARTED, &message("second"), DONE]),
    );
    add(
        "second turn without a message",
        &jsonl(&[STARTED, &pass, DONE, STARTED, DONE]),
    );
    add(
        "usage of the last turn",
        &jsonl(&[
            STARTED,
            r#"{"type":"turn.completed","usage":{"input_tokens":1}}"#,
            r#"{"type":"turn.completed","usage":{"output_tokens":2}}"#,
        ]),
    );
    add(
        "last turn without usage",
        &jsonl(&[DONE, r#"{"type":"turn.completed"}"#]),
    );
    add(
        "usage false",
        &jsonl(&[r#"{"type":"turn.completed","usage":false}"#]),
    );
    add(
        "usage a number",
        &jsonl(&[r#"{"type":"turn.completed","usage":5}"#]),
    );
    add(
        "usage strings with newlines and NUL",
        &jsonl(&[
            r#"{"type":"turn.completed","usage":{"input_tokens":"a\n\n","output_tokens":"b\u0000c","cached_input_tokens":0}}"#,
        ]),
    );
    add(
        "usage zero and null",
        &jsonl(&[
            r#"{"type":"turn.completed","usage":{"input_tokens":0,"output_tokens":null,"cached_input_tokens":false}}"#,
        ]),
    );
    for (name, v) in [
        ("null", "null"),
        ("false", "false"),
        ("number", "42"),
        ("object", r#"{"a":1}"#),
        ("trailing newlines", r#""t\n\n""#),
        ("escaped NUL", r#""a\u0000b""#),
        ("curly apostrophe", r#""it’s done""#),
        ("empty", r#""""#),
    ] {
        add(
            &format!("item text {name}"),
            &jsonl(&[
                &format!(
                    r#"{{"type":"item.completed","item":{{"type":"agent_message","text":{v}}}}}"#
                ),
                DONE,
            ]),
        );
    }
    add(
        "item without text keeps nothing",
        &jsonl(&[
            &pass,
            r#"{"type":"item.completed","item":{"type":"agent_message"}}"#,
            DONE,
        ]),
    );
    add(
        "other items do not count",
        &jsonl(&[
            &pass,
            r#"{"type":"item.completed","item":{"type":"command_execution","text":"x"}}"#,
            DONE,
        ]),
    );
    add("type not a string", &jsonl(&[r#"{"type":3}"#, &pass, DONE]));
    add(
        "item null",
        &jsonl(&[r#"{"type":"item.completed","item":null}"#, DONE]),
    );
    add(
        "item a string (jq error)",
        &jsonl(&[&pass, r#"{"type":"item.completed","item":"x"}"#, DONE]),
    );
    add(
        "event without type",
        &jsonl(&[r#"{"msg":"401"}"#, &pass, DONE]),
    );
    add(
        "non-object line (auth scans the plain text)",
        &jsonl(&[
            r#"{"type":"error","message":"fine"}"#,
            "3",
            r#"{"x":"Unauthorized"}"#,
        ]),
    );
    add(
        "401 inside a number",
        &jsonl(&[r#"{"type":"error","message":"code 4010"}"#]),
    );
    add("401 inside a number, plain", b"code 4010 and 14012\n");
    add("401 at the ends, plain", b"401\nx401");
    add(
        "error message not a string",
        &jsonl(&[r#"{"type":"error","message":401}"#]),
    );
    add(
        "error then turn.failed with a string error (jq error)",
        &jsonl(&[
            r#"{"type":"error","message":"401 Unauthorized"}"#,
            r#"{"type":"turn.failed","error":"x"}"#,
        ]),
    );
    add(
        "turn.failed without error",
        &jsonl(&[r#"{"type":"turn.failed"}"#]),
    );
    add(
        "error message with newlines",
        &jsonl(&[r#"{"type":"error","message":"line one\nnot logged in\n\n"}"#]),
    );
    add("NUL inside a plain 401", b"HTTP 4\x0001\n");
    add("NUL inside an event stream", b"{\"type\":\"error\"}\x00\n");
    add(
        "CRLF stream",
        format!("{STARTED}\r\n{pass}\r\n{DONE}\r\n").as_bytes(),
    );
    add("glued events", format!("{STARTED}{pass}{DONE}").as_bytes());
    add(
        "blank lines in a stream",
        format!("\n{pass}\n\n{DONE}\n\n").as_bytes(),
    );
    add(
        "invalid UTF-8 in a message",
        b"{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"a\xffb\"}}\n{\"type\":\"turn.completed\"}\n",
    );
    for (i, p) in CODEX_AUTH.iter().enumerate() {
        let q = json_str(p);
        add(
            &format!("auth {i} stderr"),
            format!("warning: x\n{p}\n").as_bytes(),
        );
        add(
            &format!("auth {i} stderr CRLF"),
            format!("{p}\r\n").as_bytes(),
        );
        add(
            &format!("auth {i} error event"),
            &jsonl(&[STARTED, &format!(r#"{{"type":"error","message":{q}}}"#)]),
        );
        add(
            &format!("auth {i} turn.failed"),
            &jsonl(&[
                STARTED,
                &format!(r#"{{"type":"turn.failed","error":{{"message":{q}}}}}"#),
            ]),
        );
        // Agent prose and command output never count.
        add(
            &format!("auth {i} agent message"),
            &jsonl(&[STARTED, &message(p), DONE]),
        );
        add(
            &format!("auth {i} command output"),
            &jsonl(&[&format!(
                r#"{{"type":"item.completed","item":{{"type":"command_execution","aggregated_output":{q}}}}}"#
            )]),
        );
    }
    add(
        "agent quotes a limit and a 401",
        &jsonl(&[
            STARTED,
            &message("The API said: usage limit reached, then 429, then HTTP 401 Unauthorized."),
            DONE,
        ]),
    );
    c.push(("missing file".to_owned(), None));
    c
}

// ── parsing ────────────────────────────────────────────────────────────────

/// `printf %s "$(ai_json_text F)"`: bash's callers always substitute it,
/// which drops NUL bytes (`ShellProvider::json_text` does not, until Task
/// 4). bash's `ignored null byte` warning is dropped.
fn bash_json_text(runner: &str, f: &Path) -> String {
    let out = Command::new("/bin/bash")
        .args([
            "-c",
            r#"source "$1"; printf %s "$(ai_json_text "$2")""#,
            "_",
        ])
        .arg(provider_file(runner))
        .arg(f)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn parsing_matches(runner: &str, corpus: Corpus, aliases: &[&str]) {
    let (sh, rs) = (shell(runner), compiled(runner, None));
    let tmp = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    let mut n = 0;
    let mut check = |what: String, r: String, b: String| {
        n += 1;
        if r != b {
            failures.push(format!("{what}\n  rust {r:?}\n  bash {b:?}"));
        }
    };
    for (i, (name, bytes)) in corpus.into_iter().enumerate() {
        let f = tmp.path().join(format!("c{i}.json"));
        if let Some(b) = &bytes {
            fs::write(&f, b).unwrap();
        }
        check(
            format!("{name}: json_text"),
            rs.json_text(&f),
            bash_json_text(runner, &f),
        );
        check(
            format!("{name}: json_text_raw"),
            format!("{:?}", rs.json_text_raw(&f)),
            format!("{:?}", sh.json_text_raw(&f)),
        );
        check(
            format!("{name}: usage_table"),
            rs.usage_table(&f),
            sh.usage_table(&f),
        );
        check(
            format!("{name}: is_auth_failure"),
            rs.is_auth_failure(&f).to_string(),
            sh.is_auth_failure(&f).to_string(),
        );
    }
    // A directory is not a capture.
    let d = tmp.path();
    check(
        "directory: json_text".into(),
        rs.json_text(d),
        bash_json_text(runner, d),
    );
    check(
        "directory: usage_table".into(),
        rs.usage_table(d),
        sh.usage_table(d),
    );
    check(
        "directory: is_auth_failure".into(),
        rs.is_auth_failure(d).to_string(),
        sh.is_auth_failure(d).to_string(),
    );
    for raw in aliases {
        check(
            format!("model_alias {raw:?}"),
            rs.model_alias(raw),
            sh.model_alias(raw),
        );
    }
    let task = tmp.path().join("t.md");
    fs::write(&task, "# T\n\n## Workflow\n1. a\n").unwrap();
    for f in [
        task.as_path(),
        Path::new(""),
        tmp.path(),
        &tmp.path().join("none"),
    ] {
        check(
            format!("preamble_extra {f:?}"),
            rs.preamble_extra(f),
            sh.preamble_extra(f),
        );
    }
    assert!(
        failures.is_empty(),
        "{} of {n} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
    eprintln!("{runner}_matches_bash: {n} comparisons equal");
}

const ALIASES: &[&str] = &[
    "",
    "build",
    "Build",
    "BUILD",
    "build\n",
    " build",
    "grok-x",
    "custom-model",
    "model [literal]",
    "x\n\n",
    "opus",
];

#[test]
fn grok_matches_bash() {
    bashref_test!();
    parsing_matches("grok", grok_corpus(), ALIASES);
}

#[test]
fn codex_matches_bash() {
    bashref_test!();
    parsing_matches("codex", codex_corpus(), ALIASES);
}

// ── run ────────────────────────────────────────────────────────────────────

/// Environment variables that differ by construction: bash's own
/// (`SHLVL`, `_`), the record directory, one per side, and `PWD`/`OLDPWD`:
/// neither file `cd`s, so both are the caller's.
const MASK: &[&str] = &["PWD", "OLDPWD", "SHLVL", "_", "FAKE_RECORD"];

/// `ai_run` from the file, the prompt read from a file with builtins only
/// (the path may hold nothing but the fake CLI).
const BASH_RUN: &str =
    r#"source "$1"; IFS= read -r -d '' prompt < "$2"; ai_run "$prompt" "$3" "$4" "$5" "$6" "$7""#;

#[derive(Clone, Copy, PartialEq)]
enum OnPath {
    /// The fake CLI, then `/usr/bin:/bin`.
    Fake,
    /// `/usr/bin:/bin` behind an empty directory: `timeout`, no CLI.
    NoCli,
    /// An empty directory alone: no `timeout`.
    NoTimeout,
}

#[derive(Clone, Copy)]
enum Workdir {
    None,
    /// `Some("")`: bash's `""`.
    Empty,
    Dir,
    /// Passed to the CLI as written.
    Unnormalised,
    DoubleSlash,
    WithSpace,
    File,
    Missing,
}

struct Case {
    name: &'static str,
    prompt: String,
    model: &'static str,
    workdir: Workdir,
    timeout: u64,
    env: Vec<(&'static str, String)>,
    path: OnPath,
    /// The err capture holds bash's own diagnostic: recorded, compared
    /// once bash's `file: line N: ` prefix is stripped, and only when
    /// `compare_err` (bash names the resolved `timeout` path on E2BIG).
    err_recorded: bool,
    compare_err: bool,
}

impl Case {
    fn new(name: &'static str) -> Case {
        Case {
            name,
            prompt: "Do the task.\nIt's \"quoted\" $HOME `x` -p --model\n\n".into(),
            model: "model-x [literal]",
            workdir: Workdir::None,
            timeout: 30,
            env: Vec::new(),
            path: OnPath::Fake,
            err_recorded: false,
            compare_err: true,
        }
    }
}

struct Outcome {
    status: i32,
    record: fakecli::Record,
    json: Option<Vec<u8>>,
    err: Option<Vec<u8>>,
}

fn cases(root: &Path) -> Vec<Case> {
    let out = root.join("cli-stdout").display().to_string();
    let err = root.join("cli-stderr").display().to_string();
    let with = |name, f: &dyn Fn(&mut Case)| {
        let mut c = Case::new(name);
        c.env.push(("FAKE_STDOUT_FILE", out.clone()));
        c.env.push(("FAKE_STDERR_FILE", err.clone()));
        f(&mut c);
        c
    };
    vec![
        with("model", &|_| {}),
        with("empty model", &|c| c.model = ""),
        with("prompt with a leading dash", &|c| {
            c.prompt = "-literal $(not-a-command)\nsecond line".into()
        }),
        with("empty prompt", &|c| c.prompt = String::new()),
        with("workdir directory", &|c| c.workdir = Workdir::Dir),
        with("workdir unnormalised", &|c| {
            c.workdir = Workdir::Unnormalised
        }),
        with("workdir with two leading slashes", &|c| {
            c.workdir = Workdir::DoubleSlash
        }),
        with("workdir with a space", &|c| c.workdir = Workdir::WithSpace),
        with("workdir empty", &|c| c.workdir = Workdir::Empty),
        with("workdir file", &|c| c.workdir = Workdir::File),
        with("workdir missing", &|c| c.workdir = Workdir::Missing),
        with("req.env set", &|c| {
            c.env.push(("AI_RUNNER", "x".into()));
            c.env.push(("AI_WORKTREE", "/w t".into()));
        }),
        with("rc 7", &|c| c.env.push(("FAKE_RC", "7".into()))),
        with("signal TERM", &|c| {
            c.env.push(("FAKE_SIGNAL", "TERM".into()))
        }),
        with("signal KILL", &|c| {
            c.env.push(("FAKE_SIGNAL", "KILL".into()))
        }),
        // 3 s against 30: the fake records its argv and stdin long
        // before `timeout` stops it, even under load.
        with("timeout", &|c| {
            c.timeout = 3;
            c.env.push(("FAKE_SLEEP", "30".into()));
        }),
        with("no CLI on the path", &|c| c.path = OnPath::NoCli),
        with("no timeout on the path", &|c| {
            c.path = OnPath::NoTimeout;
            c.err_recorded = true;
        }),
        with("200 KiB prompt", &|c| {
            c.prompt = format!("{}\n\n", "a".repeat(200 * 1024));
            c.err_recorded = true;
        }),
    ]
}

fn cli_path(root: &Path, on: OnPath) -> OsString {
    match on {
        OnPath::Fake => format!("{}:/usr/bin:/bin", root.join("bin").display()),
        OnPath::NoCli => format!("{}:/usr/bin:/bin", root.join("empty").display()),
        OnPath::NoTimeout => root.join("empty").display().to_string(),
    }
    .into()
}

fn workdir(root: &Path, w: Workdir) -> Option<PathBuf> {
    match w {
        Workdir::None => None,
        Workdir::Empty => Some(PathBuf::new()),
        Workdir::Dir => Some(root.join("wd")),
        Workdir::Unnormalised => Some(format!("{}/wd/./sub//../", root.display()).into()),
        Workdir::DoubleSlash => Some(format!("/{}/wd", root.display()).into()),
        Workdir::WithSpace => Some(root.join("w d")),
        Workdir::File => Some(root.join("cli-stdout")),
        Workdir::Missing => Some(root.join("nowhere")),
    }
}

fn request(root: &Path, side: &str, c: &Case) -> RunRequest {
    let dir = root.join(side);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("rec")).unwrap();
    let mut env = vec![(
        "FAKE_RECORD".to_owned(),
        dir.join("rec").display().to_string(),
    )];
    env.extend(c.env.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
    RunRequest {
        prompt: c.prompt.clone(),
        model: c.model.into(),
        workdir: workdir(root, c.workdir),
        timeout: Duration::from_secs(c.timeout),
        json_out: dir.join("out.json"),
        err_out: dir.join("out.err"),
        env,
    }
}

fn outcome(req: &RunRequest, status: i32) -> Outcome {
    Outcome {
        status,
        record: fakecli::read(&req.json_out.parent().unwrap().join("rec"), MASK),
        json: fs::read(&req.json_out).ok(),
        err: fs::read(&req.err_out).ok(),
    }
}

fn rust_side(runner: &str, root: &Path, c: &Case) -> Outcome {
    let req = request(root, "rust", c);
    let status = compiled(runner, Some(cli_path(root, c.path)))
        .run(&req)
        .unwrap();
    outcome(&req, status)
}

/// The outcome, and bash's own stderr (job notices such as `Terminated`).
fn bash_side(runner: &str, root: &Path, c: &Case) -> (Outcome, String) {
    let req = request(root, "bash", c);
    let prompt = root.join("bash/prompt");
    fs::write(&prompt, &req.prompt).unwrap();
    let workdir = req.workdir.clone().unwrap_or_default();
    let out = Command::new("/bin/bash")
        .args(["-c", BASH_RUN, "_"])
        .arg(provider_file(runner))
        .arg(&prompt)
        .arg(&req.model)
        .arg(&workdir)
        .arg(c.timeout.to_string())
        .arg(&req.json_out)
        .arg(&req.err_out)
        .env("PATH", cli_path(root, c.path))
        .envs(req.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let status = out.status.code().expect("bash exits");
    fs::remove_file(&prompt).unwrap();
    (
        outcome(&req, status),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Bash's diagnostics carry the sourced file and line
/// (`…/grok.sh: line 45: `); Rust's do not.
fn strip_bash_prefix(runner: &str, b: &[u8]) -> Vec<u8> {
    let re =
        regex::bytes::Regex::new(&format!(r"(?m)^[^\n]*/{runner}\.sh: line [0-9]+: ")).unwrap();
    re.replace_all(b, &b""[..]).into_owned()
}

fn run_matches(runner: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fakecli::install(&root.join("bin"), runner);
    for d in ["empty", "wd", "wd/sub", "w d"] {
        fs::create_dir(root.join(d)).unwrap();
    }
    fs::write(root.join("cli-stdout"), "{\"text\":\"ok\"}\n").unwrap();
    fs::write(root.join("cli-stderr"), "a warning\n").unwrap();
    let mut failures = Vec::new();
    for mut c in cases(&root) {
        // codex reads the prompt on stdin: a long one runs, compared in full.
        if runner == "codex" && c.name == "200 KiB prompt" {
            c.err_recorded = false;
        }
        // grok's E2BIG: bash names the resolved `/usr/bin/timeout`.
        if runner == "grok" && c.name == "200 KiB prompt" {
            c.compare_err = false;
        }
        let r = rust_side(runner, &root, &c);
        let (b, bash_stderr) = bash_side(runner, &root, &c);
        let mut differ = |what: &str, rv: String, bv: String| {
            if rv != bv {
                failures.push(format!("{}: {what}\n  rust {rv}\n  bash {bv}", c.name));
            }
        };
        differ("status", r.status.to_string(), b.status.to_string());
        differ(
            "record",
            format!("{:?}", r.record),
            format!("{:?}", b.record),
        );
        differ(
            "json capture",
            format!("{:?}", r.json),
            format!("{:?}", b.json),
        );
        let shown =
            |e: &Option<Vec<u8>>| format!("{:?}", e.as_deref().map(String::from_utf8_lossy));
        if c.err_recorded {
            eprintln!(
                "{runner} {}: status {}\n  rust err capture {}\n  bash err capture {}",
                c.name,
                r.status,
                shown(&r.err),
                shown(&b.err)
            );
            let stripped = b.err.as_deref().map(|e| strip_bash_prefix(runner, e));
            if c.compare_err {
                differ("err capture", shown(&r.err), shown(&stripped));
            }
        } else {
            differ("err capture", shown(&r.err), shown(&b.err));
        }
        if !bash_stderr.is_empty() {
            eprintln!(
                "{runner} {}: bash's own stderr (not reproduced): {bash_stderr:?}",
                c.name
            );
        }
        if c.name == "model" {
            assert!(r.record.argv.is_some(), "the fake CLI did not run");
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    eprintln!("{runner}_run_matches_bash: equal");
}

#[test]
fn grok_run_matches_bash() {
    bashref_test!();
    run_matches("grok");
}

#[test]
fn codex_run_matches_bash() {
    bashref_test!();
    run_matches("codex");
}
