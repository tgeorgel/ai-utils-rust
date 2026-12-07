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

/// `reference/ai-utils/ai-scheduled`.
pub fn ai_scheduled_source() -> String {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/ai-scheduled");
    std::fs::read_to_string(path).expect("read reference ai-scheduled")
}

/// The definitions of `names` cut out of a bash source, in that order, so a
/// test can source them next to `lib.sh` without running the script: from
/// the line starting `name() {` (any spaces before the `{`) through the next line starting `}`, or that
/// line alone when it closes its own body (`name() { …; }`). Each name must
/// be defined exactly once.
pub fn cut_functions(src: &str, names: &[&str]) -> String {
    let lines: Vec<&str> = src.split_inclusive('\n').collect();
    let mut out = String::new();
    for name in names {
        let open = format!("{name}()");
        let starts: Vec<usize> = (0..lines.len())
            .filter(|&i| {
                lines[i]
                    .strip_prefix(&open)
                    .is_some_and(|rest| rest.trim_start_matches(' ').starts_with('{'))
            })
            .collect();
        assert_eq!(starts.len(), 1, "{name}: defined {} times", starts.len());
        let first = starts[0];
        let last = if lines[first].trim_end().ends_with('}') {
            first
        } else {
            (first + 1..lines.len())
                .find(|&i| lines[i].starts_with('}'))
                .unwrap_or_else(|| panic!("{name}: no closing }}"))
        };
        for line in &lines[first..=last] {
            out.push_str(line);
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// The double-quoted assignment `<name>="…"` in `src`, the n-th one.
pub fn assigned(src: &str, name: &str, n: usize) -> String {
    let open = format!("{name}=\"");
    let mut from = 0;
    for _ in 0..=n {
        from += src[from..].find(&open).unwrap_or_else(|| panic!("{name}")) + open.len();
    }
    let len = src[from..].find('"').unwrap();
    let raw = &src[from..from + len];
    assert!(!raw.contains(['\\', '`']), "{raw}");
    raw.to_owned()
}

/// Joins `pieces` with `$<name>` between them: the bash text they were
/// split from.
pub fn joined(pieces: &[&str], names: &[&str]) -> String {
    assert_eq!(pieces.len(), names.len() + 1);
    let mut out = pieces[0].to_owned();
    for (n, p) in names.iter().zip(&pieces[1..]) {
        out.push('$');
        out.push_str(n);
        out.push_str(p);
    }
    out
}

/// The Python program of `ai-propose`'s `edit_engine`: the body of its
/// `python3 -I - "$@" <<'PY'` heredoc, from the line after that one to the
/// line `PY` (excluded).
pub fn propose_engine_py() -> String {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/ai-propose");
    let src = std::fs::read_to_string(path).expect("read reference ai-propose");
    let open = "    python3 -I - \"$@\" <<'PY'\n";
    assert_eq!(src.matches(open).count(), 1, "edit_engine heredoc moved");
    let body = &src[src.find(open).unwrap() + open.len()..];
    let end = body.find("\nPY\n").expect("heredoc end");
    format!("{}\n", &body[..end])
}
