//! Calls functions of the bash reference (`reference/ai-utils/lib.sh`).

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BashOut {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
}

/// True when differential tests against the bash reference should run.
pub fn enabled() -> bool {
    std::env::var("AIU_BASHREF").is_ok_and(|v| v == "1")
}

fn lib_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/lib.sh")
}

/// What bash `ai-brief`'s PREAMBLE says after the real event name in its
/// "NEVER grep a multi-word phrase" example (also quoted in a comment).
const EXAMPLE_TAIL: &str = " Christmas Party";
/// The occurrences of `<word> Christmas Party` in `ai-brief`.
const EXAMPLE_COUNT: usize = 2;
/// The word `brief::prompt` carries in place of the real name.
pub const EXAMPLE_WORD: &str = "Acme";

/// `reference/ai-utils/ai-brief` as every test compares Rust against it:
/// the text and the fixture copy (`launcher::Fixture`) both come from here.
///
/// One deliberate departure is applied: the public repo carries no real
/// event name, so the word before each " Christmas Party" (letters only,
/// found by pattern so the name never appears here) becomes `EXAMPLE_WORD`
/// (roadmap, "Phase 1b-4: deliberate departures from bash"). Substituting
/// it on the bash side keeps every other byte under the parity tests.
pub fn ai_brief_source() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/ai-brief");
    let src = std::fs::read_to_string(path).expect("read reference ai-brief");
    let mut parts = src.split(EXAMPLE_TAIL).collect::<Vec<_>>();
    assert_eq!(parts.len() - 1, EXAMPLE_COUNT, "the example name moved");
    let last = parts.pop().unwrap();
    let mut out = String::with_capacity(src.len());
    for part in parts {
        let head = part.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        assert!(head.len() < part.len(), "no word before{EXAMPLE_TAIL}");
        assert!(head.ends_with(['\'', '`']), "unquoted example: {head:?}");
        out.push_str(head);
        out.push_str(EXAMPLE_WORD);
        out.push_str(EXAMPLE_TAIL);
    }
    out.push_str(last);
    out
}

fn fresh_tasks_dir() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "aiu-bashref-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("create temp TASKS_DIR");
    dir
}

/// Runs `func args...` after sourcing `lib.sh`, with a cleared environment
/// (only `PATH`, `HOME` and `env`). `TASKS_DIR` defaults to a fresh temp dir
/// unless supplied in `env`.
pub fn call(func: &str, args: &[&str], env: &[(&str, &str)]) -> BashOut {
    let lib = lib_path();
    let tasks_dir = (!env.iter().any(|(k, _)| *k == "TASKS_DIR")).then(fresh_tasks_dir);

    let mut cmd = Command::new("bash");
    cmd.args(["-c", r#"source "$AIU_LIB"; "$@""#, "_", func])
        .args(args)
        .env_clear()
        .env("AIU_LIB", &lib);
    for key in ["PATH", "HOME"] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    if let Some(dir) = &tasks_dir {
        cmd.env("TASKS_DIR", dir);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }

    let out = cmd.output().expect("run bash");
    if let Some(dir) = tasks_dir {
        let _ = std::fs::remove_dir_all(dir);
    }
    BashOut {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        status: out.status.code().unwrap_or(-1),
    }
}
