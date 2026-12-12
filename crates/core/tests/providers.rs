use ai_core::config::Config;
use ai_core::providers::stub::{Outcome, Stub};
use ai_core::providers::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/providers")
}

fn cfg(text: &str) -> Config {
    Config::parse(text, Path::new("/home/u"))
}

fn load(name: &str) -> Result<Box<dyn Provider>, LoadError> {
    load_provider(name, Some(&dir()), &cfg(""), None)
}

#[test]
fn name_normalised_and_validated() {
    assert_eq!(load(" Stub \n").unwrap().name(), "stub");
    assert!(matches!(load("../x"), Err(LoadError::InvalidName(n)) if n == "../x"));
    assert!(matches!(load(""), Err(LoadError::Empty)));
    assert!(matches!(load("  "), Err(LoadError::Empty)));
    assert!(matches!(load("nope"), Err(LoadError::Unknown { runner, .. }) if runner == "nope"));
}

#[test]
fn providers_dir_from_config() {
    let c = cfg(&format!("providers_dir={}\n", dir().display()));
    assert_eq!(
        load_provider("stub", None, &c, None).unwrap().name(),
        "stub"
    );
}

#[test]
fn shell_provider_missing_function_refused() {
    let err = load("half").err().unwrap();
    assert!(
        matches!(&err, LoadError::MissingFunction { runner, function: "ai_preamble_extra" } if runner == "half"),
        "{err:?}"
    );
    assert_eq!(
        err.to_string(),
        "load_provider: provider 'half' does not define ai_preamble_extra (broken provider, refusing to run)"
    );
}

#[test]
fn shell_provider_source_failure_refused() {
    let err = load("broken").err().unwrap();
    assert!(
        matches!(&err, LoadError::SourceFailed { runner, .. } if runner == "broken"),
        "{err:?}"
    );
    assert_eq!(
        err.to_string(),
        format!(
            "load_provider: failed to source provider for runner 'broken' ({})",
            dir().join("broken.sh").display()
        )
    );
}

fn request(tmp: &Path) -> RunRequest {
    RunRequest {
        prompt: "do it".into(),
        model: "m1".into(),
        workdir: Some(PathBuf::from("/w")),
        timeout: Duration::from_secs(90),
        json_out: tmp.join("out.json"),
        err_out: tmp.join("out.err"),
        env: Vec::new(),
    }
}

#[test]
fn shell_provider_run_exit_verbatim() {
    let tmp = tempfile::tempdir().unwrap();
    let p = load_provider("stub", Some(&dir()), &cfg("stub_rc=124\n"), None).unwrap();
    let req = request(tmp.path());
    assert_eq!(p.run(&req).unwrap(), 124);
    assert_eq!(
        std::fs::read_to_string(&req.json_out).unwrap(),
        "{\"result\":\"do it\",\"model\":\"m1\",\"workdir\":\"/w\",\"timeout\":\"90\"}\n"
    );
    assert_eq!(
        std::fs::read_to_string(&req.err_out).unwrap(),
        "stub warning\n"
    );
}

#[test]
fn shell_provider_functions_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let p = load("stub").unwrap();
    let mut req = request(tmp.path());
    req.workdir = None;
    assert_eq!(p.run(&req).unwrap(), 0);
    assert!(
        std::fs::read_to_string(&req.json_out)
            .unwrap()
            .contains("\"workdir\":\"\"")
    );
    assert_eq!(p.json_text(&req.json_out), "do it");
    assert_eq!(
        p.usage_table(&req.json_out),
        "## Token Usage\n\n| in | out |\n|----|-----|\n| 1 | 2 |\n"
    );
    assert!(!p.is_auth_failure(&req.json_out));
    std::fs::write(&req.err_out, "x STUB-AUTH-FAIL y").unwrap();
    assert!(p.is_auth_failure(&req.err_out));
    assert!(!p.is_auth_failure(&tmp.path().join("missing")));
    assert_eq!(p.model_alias("big"), "stub-large");
    assert_eq!(p.model_alias("a [1m]"), "a [1m]");
    assert_eq!(p.model_alias(""), "");
    assert_eq!(
        p.preamble_extra(Path::new("/t/run/x.md")),
        "extra for x.md; model=unset"
    );
    assert_eq!(
        p.capabilities(),
        Caps {
            streaming: false,
            resume: false,
            input: false
        }
    );
}

#[test]
fn shell_provider_sees_config() {
    let p = load_provider("stub", Some(&dir()), &cfg("default_model=opus\n"), None).unwrap();
    assert_eq!(
        p.preamble_extra(Path::new("t.md")),
        "extra for t.md; model=opus"
    );
}

#[test]
fn rust_stub_scripted() {
    let tmp = tempfile::tempdir().unwrap();
    let s = Stub::scripted(vec![
        Outcome::Exit(0, "{\"result\":\"ok\"}".into()),
        Outcome::Exit(124, String::new()),
    ]);
    let req = request(tmp.path());
    assert_eq!(s.name(), "stub");
    assert_eq!(s.run(&req).unwrap(), 0);
    assert_eq!(
        std::fs::read_to_string(&req.json_out).unwrap(),
        "{\"result\":\"ok\"}"
    );
    assert_eq!(s.run(&req).unwrap(), 124);
    assert_eq!(std::fs::read_to_string(&req.json_out).unwrap(), "");
    assert!(s.run(&req).is_err(), "script exhausted");
    assert_eq!(s.calls().len(), 3);
    assert_eq!(s.calls()[0].prompt, "do it");
}

#[test]
fn stub_json_text_strips_trailing_newlines() {
    let tmp = tempfile::tempdir().unwrap();
    let capture = tmp.path().join("out");
    std::fs::write(&capture, "text\n\nmore\n\n\n").unwrap();
    assert_eq!(Stub::default().json_text(&capture), "text\n\nmore");
}

// ── resolution: compiled first ─────────────────────────────────────────────

/// A providers directory holding `<runner>.sh`: the six functions as
/// no-ops, then `body` (later definitions win).
fn sh_dir(runner: &str, body: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let noops: String = CONTRACT_FUNCTIONS
        .iter()
        .map(|f| format!("{f}() {{ :; }}\n"))
        .collect();
    std::fs::write(d.path().join(format!("{runner}.sh")), noops + body).unwrap();
    d
}

#[test]
fn compiled_wins_over_sh_file() {
    let shell = "ai_model_alias() { printf 'from-the-sh-file\\n'; }\n\
                 ai_preamble_extra() { printf 'sh preamble\\n'; }\n";
    for runner in ["claude", "grok", "codex"] {
        let d = sh_dir(runner, shell);
        let p = load_provider(runner, Some(d.path()), &cfg(""), None).unwrap();
        assert_eq!(p.name(), runner);
        assert_ne!(p.model_alias("opus"), "from-the-sh-file", "{runner}");
        assert_ne!(
            p.preamble_extra(Path::new("t.md")),
            "sh preamble",
            "{runner}"
        );
        // The normalised name resolves the same way.
        let p = load_provider(" Claude\n", Some(d.path()), &cfg(""), None).unwrap();
        assert_eq!(p.name(), "claude");
    }
    // claude's own table (`claude.sh`), not the file's.
    let d = sh_dir("claude", shell);
    let p = load_provider("claude", Some(d.path()), &cfg(""), None).unwrap();
    assert_eq!(p.model_alias("OPUS1M"), "claude-opus-5-5[1m]");
    // No directory at all: still compiled.
    let none = Path::new("/nonexistent/providers");
    for runner in ["claude", "grok", "codex"] {
        assert_eq!(
            load_provider(runner, Some(none), &cfg(""), None)
                .unwrap()
                .name(),
            runner
        );
    }
}

#[test]
fn unknown_runner_still_needs_sh() {
    let err = load("nope").err().unwrap();
    assert_eq!(
        err.to_string(),
        format!(
            "load_provider: unknown runner 'nope' (no providers/nope.sh under {})",
            dir().parent().unwrap().display()
        )
    );
    // A near-miss of a compiled name is not one of them.
    assert!(
        matches!(load("claude2"), Err(LoadError::Unknown { runner, .. }) if runner == "claude2")
    );
    assert!(matches!(load("codex-x"), Err(LoadError::Unknown { .. })));
}

/// `reference/ai-utils/tests/test_claude_auth.sh`, its four checks, on the
/// compiled provider. The JSON is `jq -n`'s (pretty-printed) output.
#[test]
fn test_claude_auth_ported() {
    use ai_core::providers::claude::Claude;
    let msg = "Failed to authenticate: this login reached its time limit and cannot be renewed. Run `claude auth login` to sign in again, or use `claude setup-token` and set CLAUDE_CODE_OAUTH_TOKEN for unattended jobs";
    let jq_n = |result: &str| {
        format!(
            "{{\n  \"type\": \"result\",\n  \"result\": {}\n}}\n",
            serde_json::to_string(result).unwrap()
        )
    };
    let tmp = tempfile::tempdir().unwrap();
    let p = Claude::new(None);
    let file = |name: &str, body: String| {
        let f = tmp.path().join(name);
        std::fs::write(&f, body).unwrap();
        f
    };
    assert!(
        p.is_auth_failure(&file("json", jq_n(msg))),
        "expired login as .result"
    );
    assert!(
        p.is_auth_failure(&file("stderr", format!("{msg}\n"))),
        "expired login on stderr"
    );
    assert!(
        !p.is_auth_failure(&file("ok", jq_n("I fixed the bug and the tests pass."))),
        "normal result"
    );
    assert!(
        !p.is_auth_failure(&file(
            "quote",
            jq_n("The report mentions Unauthorized access handling in the controller.")
        )),
        "broad word quoted in a real result"
    );
}

// ── the shell provider ─────────────────────────────────────────────────────

/// The prompt travels in a file: 200 KiB (over Linux's 128 KiB per
/// argument) with three trailing newlines reaches `ai_run` intact.
#[test]
fn shell_prompt_over_128k() {
    let tmp = tempfile::tempdir().unwrap();
    let stub_dir = tmp.path().join("script");
    let c = cfg(&format!("stub_dir={}\n", stub_dir.display()));
    let p = load_provider("script", Some(&dir()), &c, None).unwrap();
    let mut prompt: String = (0..200 * 1024)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    prompt.push_str("\n\n\n");
    let mut req = request(tmp.path());
    req.prompt = prompt.clone();
    // No responses/1: the script records the call, then returns 97.
    assert_eq!(p.run(&req).unwrap(), 97);
    let got = std::fs::read(stub_dir.join("calls/1.prompt")).unwrap();
    assert_eq!(got.len(), prompt.len());
    assert!(got == prompt.as_bytes(), "prompt altered");
    // The other arguments still arrive in place.
    assert_eq!(
        std::fs::read_to_string(stub_dir.join("calls/1.args")).unwrap(),
        "m1\n/w\n90\n"
    );
}

/// A prompt beginning with `-` or holding shell syntax is data.
#[test]
fn shell_prompt_is_data() {
    let tmp = tempfile::tempdir().unwrap();
    let stub_dir = tmp.path().join("script");
    let c = cfg(&format!("stub_dir={}\n", stub_dir.display()));
    let p = load_provider("script", Some(&dir()), &c, None).unwrap();
    let mut req = request(tmp.path());
    req.prompt = "-n $(touch x) `y` 'q\" \\\n".into();
    p.run(&req).unwrap();
    assert_eq!(
        std::fs::read_to_string(stub_dir.join("calls/1.prompt")).unwrap(),
        req.prompt
    );
}

/// Config keys are shell variables of `ai_run` (and of the other
/// functions), not environment variables of what it runs: bash's
/// `load_config` sources them unexported.
#[test]
fn shell_config_not_exported() {
    let d = sh_dir(
        "cfgseen",
        "ai_run() { printf '%s|%s%s' \"$default_runner\" \"$quote\" \"$syntax\" > \"$5\"; env > \"$6\"; }\n\
         ai_model_alias() { printf '%s\\n' \"$default_runner\"; }\n",
    );
    // A value holding a single quote and shell syntax stays one literal.
    let c = cfg("default_runner=r1\nquote=\"it's\"\nsyntax='$(x) `y` \"z\"'\n");
    let quoted = format!("{}{}", c.get("quote").unwrap(), c.get("syntax").unwrap());
    assert_eq!(quoted, "it's$(x) `y` \"z\"");
    let p = load_provider("cfgseen", Some(d.path()), &c, None).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let req = request(tmp.path());
    assert_eq!(p.run(&req).unwrap(), 0);
    assert_eq!(
        std::fs::read_to_string(&req.json_out).unwrap(),
        format!("r1|{quoted}")
    );
    let env = std::fs::read_to_string(&req.err_out).unwrap();
    assert!(
        !env.lines().any(|l| ["default_runner=", "quote=", "syntax="]
            .iter()
            .any(|k| l.starts_with(k))),
        "{env}"
    );
    assert_eq!(p.model_alias("x"), "r1");
}

/// A request variable wins over a config key of the same name, as in
/// bash, where `load_config` runs first and the later `export` wins. The
/// other functions still see the config's value.
#[test]
fn shell_request_env_beats_config() {
    let d = sh_dir(
        "envwins",
        "ai_run() { printf '%s' \"$AI_RUNNER\" > \"$5\"; env > \"$6\"; }\n\
         ai_model_alias() { printf '%s\\n' \"$AI_RUNNER\"; }\n",
    );
    let c = cfg("AI_RUNNER=from-config\nother=kept\n");
    let p = load_provider("envwins", Some(d.path()), &c, None).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(tmp.path());
    req.env = vec![("AI_RUNNER".to_owned(), "from-request".to_owned())];
    assert_eq!(p.run(&req).unwrap(), 0);
    assert_eq!(
        std::fs::read_to_string(&req.json_out).unwrap(),
        "from-request"
    );
    let env = std::fs::read_to_string(&req.err_out).unwrap();
    assert!(env.lines().any(|l| l == "AI_RUNNER=from-request"), "{env}");
    assert_eq!(p.model_alias("x"), "from-config");
}

/// `$(…)` drops NUL bytes as well as trailing newlines; the raw form keeps
/// what was printed.
#[test]
fn shell_captured_drops_nul() {
    let d = sh_dir(
        "nul",
        "ai_json_text() { printf 'a\\0b\\n\\0\\n\\n'; }\n\
         ai_model_alias() { printf 'm\\0x\\n'; }\n\
         ai_preamble_extra() { printf 'p\\0q\\n\\n'; }\n",
    );
    let p = load_provider("nul", Some(d.path()), &cfg(""), None).unwrap();
    let f = Path::new("/nonexistent");
    assert_eq!(p.json_text(f), "ab");
    assert_eq!(p.json_text_raw(f), b"a\0b\n\0\n\n");
    assert_eq!(p.model_alias("r"), "mx");
    assert_eq!(p.preamble_extra(f), "pq");
}

/// The temp files are gone after the call.
#[test]
fn shell_temp_files_removed() {
    let d = sh_dir(
        "where",
        "ai_run() { printf '%s\\n' \"${BASH_ARGV[*]}\" > \"$5\"; }\n",
    );
    let p = load_provider("where", Some(d.path()), &cfg("k=v\n"), None).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let req = request(tmp.path());
    p.run(&req).unwrap();
    // Every argument of the wrapper that is an absolute path into a temp
    // directory (not the captures, not the provider file) must be gone.
    let args = std::fs::read_to_string(&req.json_out).unwrap();
    let mut seen = 0;
    for a in args.split_whitespace() {
        let path = Path::new(a);
        if path.is_absolute()
            && !a.starts_with(&*tmp.path().to_string_lossy())
            && !a.starts_with(&*d.path().to_string_lossy())
            && a != "/w"
        {
            seen += 1;
            assert!(!path.exists(), "{a} left behind");
        }
    }
    assert!(seen >= 2, "no temp file seen in {args}");
}

const CHILD: &str = "AIU_TEST_STDERR_CHILD";

/// A provider writing to stderr during `ai_run` (outside its captures)
/// writes to the process stderr, and to neither capture. The body runs in
/// a child test process whose stderr is read.
#[test]
fn shell_provider_stderr_inherited() {
    if std::env::var_os(CHILD).is_some() {
        let d = sh_dir(
            "noisy",
            "ai_run() { echo PROVIDER-WARNING >&2; printf out > \"$5\"; printf err > \"$6\"; }\n\
             ai_json_text() { echo JSON-TEXT-WARNING >&2; }\n",
        );
        let p = load_provider("noisy", Some(d.path()), &cfg(""), None).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let req = request(tmp.path());
        assert_eq!(p.run(&req).unwrap(), 0);
        assert_eq!(std::fs::read_to_string(&req.json_out).unwrap(), "out");
        assert_eq!(std::fs::read_to_string(&req.err_out).unwrap(), "err");
        assert_eq!(p.json_text(&req.json_out), "");
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "shell_provider_stderr_inherited",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "child failed: {err}");
    assert!(err.contains("PROVIDER-WARNING\n"), "{err}");
    assert!(err.contains("JSON-TEXT-WARNING\n"), "{err}");
}
