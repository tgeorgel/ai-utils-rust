//! The compiled `claude` provider against
//! `reference/ai-utils/providers/claude.sh` (Linux, `AIU_BASHREF=1`).
//!
//! - `claude_matches_bash`: the parsing functions, compiled against the
//!   file run by `ShellProvider`, over a corpus of captures, aliases and
//!   task files.
//! - `claude_run_matches_bash`: `run` with the fake CLI first on the path,
//!   against `ai_run` sourced from the file: what the CLI received (argv,
//!   stdin, cwd, environment), both captures and the status.

#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::providers::claude::Claude;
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

fn shell() -> ShellProvider {
    let cfg = Config::parse("", Path::new("/nonexistent"));
    ShellProvider::load("claude".into(), reference("providers/claude.sh"), &cfg).unwrap()
}

// ── parsing ────────────────────────────────────────────────────────────────

/// One example of each alternative of `strong`, then of `broad`.
const STRONG: &[&str] = &[
    "API Error: 401",
    "please run claude login",
    "Please run `claude login`",
    "run claude auth login",
    "RUN 'claude auth login'",
    "login reached its time limit",
    "claude setup-token",
    "OAuth token expired",
    "OAuth token has expired",
    "oauth TOKEN revoked",
    "ANTHROPIC_API_KEY",
];
const BROAD: &[&str] = &[
    "HTTP 401",
    "status 401",
    "status401",
    "Status: 401",
    "Invalid authentication",
    "authentication failed",
    "Authentication error",
    "authentication required",
    "Failed to authenticate",
    "not authenticated",
    "Unauthorized",
    "credential expired",
    "credentials invalid",
    "Credentials missing",
];

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn corpus() -> Vec<(String, Option<Vec<u8>>)> {
    let mut c: Vec<(String, Option<Vec<u8>>)> = Vec::new();
    let mut add = |name: &str, bytes: &[u8]| c.push((name.to_owned(), Some(bytes.to_vec())));
    for f in [
        "claude-result.json",
        "auth-401.txt",
        "third-party-401-result.json",
        "grok-result.json",
        "grok-result-nocost.json",
    ] {
        add(
            f,
            &fs::read(reference(&format!("tests/fixtures/{f}"))).unwrap(),
        );
    }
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
    ] {
        add(
            &format!("result {name}"),
            format!(r#"{{"result":{v},"total_cost_usd":{v},"num_turns":{v}}}"#).as_bytes(),
        );
    }
    add(
        "two documents",
        b"{\"result\":\"a\",\"total_cost_usd\":1}\n{\"result\":\"b\",\"total_cost_usd\":2}\n",
    );
    add(
        "invalid tail",
        b"{\"result\":\"a\",\"total_cost_usd\":1,\"modelUsage\":{\"m\":{}}}\ngarbage\n",
    );
    add("non-object top level", b"[1,2]\n");
    add("string top level", b"\"x\"\n");
    add(
        "non-object then object",
        b"3\n{\"result\":\"b\",\"modelUsage\":{\"m\":{}}}\n",
    );
    add("NUL bytes", b"{\"result\":\"a\"}\x00\x00\n");
    add(
        "invalid UTF-8",
        b"{\"result\":\"a\xff\xfeb\xc3\",\"modelUsage\":{\"m\xff\":{\"inputTokens\":1}}}\n",
    );
    add(
        "CRLF",
        b"{\r\n  \"result\": \"x\\r\\ny\",\r\n  \"num_turns\": 2\r\n}\r\n",
    );
    add(
        "modelUsage empty",
        br#"{"result":"x","modelUsage":{},"total_cost_usd":1}"#,
    );
    add("modelUsage absent", br#"{"result":"x","num_turns":3}"#);
    add(
        "modelUsage snake_case",
        br#"{"result":"x","modelUsage":{"m":{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cache_creation_input_tokens":4,"cost_usd":0.5}}}"#,
    );
    add(
        "modelUsage camel wins over snake",
        br#"{"modelUsage":{"m":{"inputTokens":0,"input_tokens":9,"outputTokens":null,"output_tokens":8,"costUSD":false,"cost_usd":7}}}"#,
    );
    add(
        "modelUsage partial",
        br#"{"modelUsage":{"a":{},"b":{"outputTokens":5}}}"#,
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
    add(
        "modelUsage false",
        br#"{"modelUsage":false,"total_cost_usd":0}"#,
    );
    add(
        "total_cost_usd missing",
        br#"{"result":"x","modelUsage":{"m":{"inputTokens":1}},"num_turns":1}"#,
    );
    add("empty", b"");
    add("blank lines", b"\n\n");
    for (i, p) in STRONG.iter().chain(BROAD).enumerate() {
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
            &format!("auth {i} completed result"),
            format!(r#"{{"type":"result","is_error":false,"result":{q}}}"#).as_bytes(),
        );
        add(
            &format!("auth {i} empty result"),
            format!(r#"{{"type":"result","is_error":true,"result":"","error":{q}}}"#).as_bytes(),
        );
        add(
            &format!("auth {i} false result"),
            format!(r#"{{"is_error":true,"result":false,"error":{q}}}"#).as_bytes(),
        );
        add(
            &format!("auth {i} newline result"),
            format!(r#"{{"result":"\n","error":{q}}}"#).as_bytes(),
        );
        add(
            &format!("auth {i} NUL result"),
            format!(r#"{{"result":"\u0000","error":{q}}}"#).as_bytes(),
        );
    }
    add(
        "auth split by NUL",
        b"please run \x00claude login\nHTTP\x00401\n",
    );
    add("auth after NUL", b"x\x00API Error: 401\n");
    add(
        "auth long s",
        "Un\u{17f}upported; unauthoriz\u{17f}d\n".as_bytes(),
    );
    add("auth Kelvin", "OAuth to\u{212a}en revoked\n".as_bytes());
    add("auth in invalid UTF-8", b"\xff Unauthorized \xfe\n");
    add(
        "agent quotes a limit and a 401",
        br#"{"type":"result","is_error":false,"result":"The API said: usage limit reached, then 429, then HTTP 401 Unauthorized."}"#,
    );
    c.push(("missing file".to_owned(), None));
    c
}

/// `printf %s "$(ai_json_text F)"`: bash's callers always substitute it,
/// which drops NUL bytes (`ShellProvider::json_text` does not, until Task
/// 4). bash's `ignored null byte` warning is dropped.
fn bash_json_text(f: &Path) -> String {
    let out = Command::new("/bin/bash")
        .args([
            "-c",
            r#"source "$1"; printf %s "$(ai_json_text "$2")""#,
            "_",
        ])
        .arg(reference("providers/claude.sh"))
        .arg(f)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn claude_matches_bash() {
    bashref_test!();
    let (sh, rs) = (shell(), Claude::new(None));
    let tmp = tempfile::tempdir().unwrap();
    let mut failures = Vec::new();
    let mut n = 0;
    for (i, (name, bytes)) in corpus().into_iter().enumerate() {
        let f = tmp.path().join(format!("c{i}.json"));
        if let Some(b) = &bytes {
            fs::write(&f, b).unwrap();
        }
        let mut check = |what: &str, r: String, b: String| {
            n += 1;
            if r != b {
                failures.push(format!("{name}: {what}\n  rust {r:?}\n  bash {b:?}"));
            }
        };
        check("json_text", rs.json_text(&f), bash_json_text(&f));
        check(
            "json_text_raw",
            format!("{:?}", rs.json_text_raw(&f)),
            format!("{:?}", sh.json_text_raw(&f)),
        );
        check("usage_table", rs.usage_table(&f), sh.usage_table(&f));
        check(
            "is_auth_failure",
            rs.is_auth_failure(&f).to_string(),
            sh.is_auth_failure(&f).to_string(),
        );
    }
    // A directory is not a capture.
    let d = tmp.path();
    for (what, r, b) in [
        ("json_text", rs.json_text(d), bash_json_text(d)),
        ("usage_table", rs.usage_table(d), sh.usage_table(d)),
        (
            "is_auth_failure",
            rs.is_auth_failure(d).to_string(),
            sh.is_auth_failure(d).to_string(),
        ),
    ] {
        n += 1;
        if r != b {
            failures.push(format!("directory: {what}\n  rust {r:?}\n  bash {b:?}"));
        }
    }
    for raw in [
        "opus",
        "OPUS",
        "opus1m",
        "OPUS1M",
        "sonnet",
        "Haiku",
        "Fable",
        "",
        "claude-x[1m]",
        "Claude-X",
        "opus\n",
        "x\n\n",
        " opus",
    ] {
        n += 1;
        let (r, b) = (rs.model_alias(raw), sh.model_alias(raw));
        if r != b {
            failures.push(format!("model_alias {raw:?}\n  rust {r:?}\n  bash {b:?}"));
        }
    }
    let tasks: &[(&str, Option<&[u8]>)] = &[
        ("with workflow", Some(b"# T\n\n## Workflow\n1. a\n")),
        ("workflow first line", Some(b"## Workflow")),
        ("without workflow", Some(b"# T\n\n## Steps\n")),
        ("indented workflow", Some(b"# T\n ## Workflow\n")),
        ("lowercase workflow", Some(b"## workflow\n")),
        ("workflow after NUL", Some(b"x\x00## Workflow\n")),
        ("empty", Some(b"")),
        ("missing", None),
    ];
    for (i, (name, body)) in tasks.iter().enumerate() {
        let f = tmp.path().join(format!("t{i}.md"));
        if let Some(b) = body {
            fs::write(&f, b).unwrap();
        }
        n += 1;
        let (r, b) = (rs.preamble_extra(&f), sh.preamble_extra(&f));
        if r != b {
            failures.push(format!("preamble_extra {name}\n  rust {r:?}\n  bash {b:?}"));
        }
    }
    for f in [Path::new(""), tmp.path()] {
        n += 1;
        let (r, b) = (rs.preamble_extra(f), sh.preamble_extra(f));
        if r != b {
            failures.push(format!("preamble_extra {f:?}\n  rust {r:?}\n  bash {b:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {n} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
    eprintln!("claude_matches_bash: {n} comparisons equal");
}

// ── run ────────────────────────────────────────────────────────────────────

/// Environment variables that differ by construction: bash's own
/// (`SHLVL`, `_`), `OLDPWD` (bash's `cd` exports the caller's cwd, which
/// `core` never reads: a recorded departure) and the record directory,
/// one per side. `PWD` is compared after a `cd` into an absolute
/// directory; otherwise it is the caller's, masked too.
const MASK: &[&str] = &["OLDPWD", "SHLVL", "_", "FAKE_RECORD"];
const MASK_PWD: &[&str] = &["PWD", "OLDPWD", "SHLVL", "_", "FAKE_RECORD"];

/// `ai_run` from the file, the prompt read from a file with builtins only
/// (the path may hold nothing but the fake CLI).
const BASH_RUN: &str =
    r#"source "$1"; IFS= read -r -d '' prompt < "$2"; ai_run "$prompt" "$3" "$4" "$5" "$6" "$7""#;

#[derive(Clone, Copy, PartialEq)]
enum OnPath {
    /// The fake `claude`, then `/usr/bin:/bin`.
    Fake,
    /// `/usr/bin:/bin` behind an empty directory: `timeout`, no `claude`.
    NoClaude,
    /// An empty directory alone: no `timeout`.
    NoTimeout,
}

#[derive(Clone, Copy)]
enum Workdir {
    None,
    /// `Some("")`: bash's `""`.
    Empty,
    Dir,
    /// `<root>/wd/./sub//../`: bash's `PWD` is `<root>/wd`.
    Unnormalised,
    /// `/<root>/wd`, two leading slashes, which bash's `PWD` keeps.
    DoubleSlash,
    File,
    Missing,
}

impl Workdir {
    /// A `cd` happens (bash sets `PWD`).
    fn chdirs(self) -> bool {
        matches!(
            self,
            Workdir::Dir | Workdir::Unnormalised | Workdir::DoubleSlash
        )
    }
}

struct Case {
    name: &'static str,
    prompt: String,
    model: &'static str,
    workdir: Workdir,
    timeout: u64,
    env: Vec<(&'static str, String)>,
    path: OnPath,
    /// The err capture holds bash's own diagnostic (script and line
    /// prefix, resolved path): recorded, not compared.
    err_recorded: bool,
}

impl Case {
    fn new(name: &'static str) -> Case {
        Case {
            name,
            prompt: "Do the task.\nIt's \"quoted\" $HOME `x` -p --model\n\n".into(),
            model: "claude-x[1m]",
            workdir: Workdir::None,
            timeout: 30,
            env: Vec::new(),
            path: OnPath::Fake,
            err_recorded: false,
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
    let printing = |mut c: Case| {
        c.env.push(("FAKE_STDOUT_FILE", out.clone()));
        c.env.push(("FAKE_STDERR_FILE", err.clone()));
        c
    };
    let with = |name, f: &dyn Fn(&mut Case)| {
        let mut c = printing(Case::new(name));
        f(&mut c);
        c
    };
    vec![
        with("model", &|_| {}),
        with("empty model", &|c| c.model = ""),
        with("workdir directory", &|c| c.workdir = Workdir::Dir),
        with("workdir unnormalised", &|c| {
            c.workdir = Workdir::Unnormalised
        }),
        with("workdir with two leading slashes", &|c| {
            c.workdir = Workdir::DoubleSlash
        }),
        with("workdir empty", &|c| c.workdir = Workdir::Empty),
        with("workdir file", &|c| c.workdir = Workdir::File),
        with("workdir missing", &|c| c.workdir = Workdir::Missing),
        with("req.env set", &|c| {
            c.env.push(("AI_RUNNER", "claude".into()));
            c.env.push(("AI_WORKTREE", "/w t".into()));
        }),
        with("rc 3", &|c| c.env.push(("FAKE_RC", "3".into()))),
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
        with("no claude on the path", &|c| c.path = OnPath::NoClaude),
        with("no timeout on the path", &|c| {
            c.path = OnPath::NoTimeout;
            c.err_recorded = true;
        }),
        with("200 KiB prompt", &|c| {
            c.prompt = "a".repeat(200 * 1024);
            c.err_recorded = true;
        }),
    ]
}

fn cli_path(root: &Path, on: OnPath) -> OsString {
    match on {
        OnPath::Fake => format!("{}:/usr/bin:/bin", root.join("bin").display()),
        OnPath::NoClaude => format!("{}:/usr/bin:/bin", root.join("empty").display()),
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

fn outcome(req: &RunRequest, c: &Case, status: i32) -> Outcome {
    let mask = if c.workdir.chdirs() { MASK } else { MASK_PWD };
    Outcome {
        status,
        record: fakecli::read(&req.json_out.parent().unwrap().join("rec"), mask),
        json: fs::read(&req.json_out).ok(),
        err: fs::read(&req.err_out).ok(),
    }
}

fn rust_side(root: &Path, c: &Case) -> Outcome {
    let req = request(root, "rust", c);
    let status = Claude::new(Some(cli_path(root, c.path))).run(&req).unwrap();
    outcome(&req, c, status)
}

/// The outcome, and bash's own stderr (job notices such as `Terminated`).
fn bash_side(root: &Path, c: &Case) -> (Outcome, String) {
    let req = request(root, "bash", c);
    let prompt = root.join("bash/prompt");
    fs::write(&prompt, &req.prompt).unwrap();
    let workdir = req.workdir.clone().unwrap_or_default();
    let out = Command::new("/bin/bash")
        .args(["-c", BASH_RUN, "_"])
        .arg(reference("providers/claude.sh"))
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
        outcome(&req, c, status),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Bash's diagnostics carry the sourced file and line
/// (`…/claude.sh: line 52: `); Rust's do not.
fn strip_bash_prefix(b: &[u8]) -> Vec<u8> {
    let re = regex::bytes::Regex::new(r"(?m)^[^\n]*/claude\.sh: line [0-9]+: ").unwrap();
    re.replace_all(b, &b""[..]).into_owned()
}

#[test]
fn claude_run_matches_bash() {
    bashref_test!();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fakecli::install(&root.join("bin"), "claude");
    for d in ["empty", "wd", "wd/sub"] {
        fs::create_dir(root.join(d)).unwrap();
    }
    fs::write(root.join("cli-stdout"), "{\"result\":\"ok\"}\n").unwrap();
    fs::write(root.join("cli-stderr"), "a warning\n").unwrap();
    let mut failures = Vec::new();
    for c in cases(&root) {
        let r = rust_side(&root, &c);
        let (b, bash_stderr) = bash_side(&root, &c);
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
                "{}: status {}\n  rust err capture {}\n  bash err capture {}",
                c.name,
                r.status,
                shown(&r.err),
                shown(&b.err)
            );
            let stripped = b.err.as_deref().map(strip_bash_prefix);
            if c.path == OnPath::NoTimeout {
                differ("err capture", shown(&r.err), shown(&stripped));
            }
        } else {
            differ("err capture", shown(&r.err), shown(&b.err));
        }
        if !bash_stderr.is_empty() {
            eprintln!(
                "{}: bash's own stderr (not reproduced): {bash_stderr:?}",
                c.name
            );
        }
        if c.name == "model" {
            assert!(r.record.argv.is_some(), "the fake CLI did not run");
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
