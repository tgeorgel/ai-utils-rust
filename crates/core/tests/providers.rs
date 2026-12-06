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
    load_provider(name, Some(&dir()), &cfg(""))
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
    assert_eq!(load_provider("stub", None, &c).unwrap().name(), "stub");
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
    let p = load_provider("stub", Some(&dir()), &cfg("stub_rc=124\n")).unwrap();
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
    let p = load_provider("stub", Some(&dir()), &cfg("default_model=opus\n")).unwrap();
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
