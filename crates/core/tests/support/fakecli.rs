//! A fake vendor CLI for the compiled providers' `run` (Tasks 2–5).
//!
//! The script, configured only through its environment:
//! - with `FAKE_RECORD` set, writes to that directory `argv` (the arguments
//!   after `$0`, each followed by a NUL), `stdin` (all of it), `cwd`
//!   (`pwd -P`) and `env`: the environment it was started with, from
//!   `/proc/$$/environ` where there is one (Linux), else `env -0` (which
//!   shows bash's own `PWD`, `SHLVL` and `_`, not the ones it received);
//! - prints `$FAKE_STDOUT_FILE` on stdout and `$FAKE_STDERR_FILE` on stderr;
//! - with `FAKE_SIGNAL` set (a name such as `TERM`), kills itself with it;
//! - sleeps `$FAKE_SLEEP` seconds, then exits `$FAKE_RC` (default 0).

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const SCRIPT: &str = r#"#!/bin/bash
if [ -n "${FAKE_RECORD:-}" ]; then
    printf '%s\0' "$@" > "$FAKE_RECORD/argv"
    cat > "$FAKE_RECORD/stdin"
    pwd -P > "$FAKE_RECORD/cwd"
    if [ -r /proc/$$/environ ]; then
        cat /proc/$$/environ > "$FAKE_RECORD/env"
    else
        env -0 > "$FAKE_RECORD/env"
    fi
fi
[ -n "${FAKE_STDOUT_FILE:-}" ] && cat "$FAKE_STDOUT_FILE"
[ -n "${FAKE_STDERR_FILE:-}" ] && cat "$FAKE_STDERR_FILE" >&2
[ -n "${FAKE_SIGNAL:-}" ] && kill -s "$FAKE_SIGNAL" $$
sleep "${FAKE_SLEEP:-0}"
exit "${FAKE_RC:-0}"
"#;

/// Writes the fake CLI as `dir/name`, executable, and returns its path.
pub fn install(dir: &Path, name: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, SCRIPT).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// What one call left in a record directory; `None` for a file the fake
/// never wrote (it never ran).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub argv: Option<Vec<Vec<u8>>>,
    pub stdin: Option<Vec<u8>>,
    pub cwd: Option<Vec<u8>>,
    /// `env -0`, as a map, without the variables named in `mask`.
    pub env: Option<BTreeMap<Vec<u8>, Vec<u8>>>,
}

fn nul_split(b: &[u8]) -> Vec<Vec<u8>> {
    let mut parts: Vec<Vec<u8>> = b.split(|&c| c == 0).map(<[u8]>::to_vec).collect();
    if parts.last().is_some_and(Vec::is_empty) {
        parts.pop();
    }
    parts
}

/// Reads the record directory `dir`, dropping the environment variables
/// in `mask`.
pub fn read(dir: &Path, mask: &[&str]) -> Record {
    let file = |n: &str| fs::read(dir.join(n)).ok();
    Record {
        argv: file("argv").map(|b| nul_split(&b)),
        stdin: file("stdin"),
        cwd: file("cwd"),
        env: file("env").map(|b| {
            nul_split(&b)
                .into_iter()
                .filter_map(|kv| {
                    let eq = kv.iter().position(|&c| c == b'=')?;
                    let (k, v) = (kv[..eq].to_vec(), kv[eq + 1..].to_vec());
                    (!mask.iter().any(|m| m.as_bytes() == k.as_slice())).then_some((k, v))
                })
                .collect()
        }),
    }
}

/// The fake CLI configured by files instead of the environment, so a bash
/// script and an in-process Rust call run the SAME binary on equal terms
/// (neither side's environment reaches its configuration). Installed as
/// `bin/<name>`, a wrapper that `exec`s the fake above with:
/// - `FAKE_RECORD` = `<state>/rec/<n>`, `n` counting the calls from 1;
/// - `FAKE_STDOUT_FILE` / `FAKE_STDERR_FILE` = `<state>/stdout` /
///   `<state>/stderr` when they exist; `FAKE_RC` from `<state>/rc`.
pub struct Scripted {
    pub state: PathBuf,
}

/// Writes the wrapper `bin/name` and the fake `state/cli`.
pub fn install_scripted(bin: &Path, name: &str, state: &Path) -> Scripted {
    fs::create_dir_all(state.join("rec")).unwrap();
    let cli = install(state, "cli");
    let q = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', r"'\''"));
    let wrapper = format!(
        r#"#!/bin/bash
unset FAKE_RECORD FAKE_STDOUT_FILE FAKE_STDERR_FILE FAKE_RC FAKE_SLEEP FAKE_SIGNAL
s={state}
n=1; while [ -e "$s/rec/$n" ]; do n=$((n + 1)); done
mkdir -p "$s/rec/$n"
export FAKE_RECORD="$s/rec/$n"
[ -f "$s/stdout" ] && export FAKE_STDOUT_FILE="$s/stdout"
[ -f "$s/stderr" ] && export FAKE_STDERR_FILE="$s/stderr"
[ -f "$s/rc" ] && export FAKE_RC="$(cat "$s/rc")"
exec {cli} "$@"
"#,
        state = q(state),
        cli = q(&cli),
    );
    fs::create_dir_all(bin).unwrap();
    let path = bin.join(name);
    fs::write(&path, wrapper).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    Scripted {
        state: state.to_path_buf(),
    }
}

impl Scripted {
    /// What the next calls print and exit with (`None`: nothing).
    pub fn script(&self, stdout: Option<&[u8]>, stderr: Option<&[u8]>, rc: i32) {
        for (f, b) in [("stdout", stdout), ("stderr", stderr)] {
            let p = self.state.join(f);
            match b {
                Some(b) => fs::write(&p, b).unwrap(),
                None => {
                    let _ = fs::remove_file(&p);
                }
            }
        }
        fs::write(self.state.join("rc"), rc.to_string()).unwrap();
    }

    /// Every call recorded so far, in order (the environment dropped).
    pub fn records(&self) -> Vec<Record> {
        (1..)
            .map_while(|n| {
                let d = self.state.join(format!("rec/{n}"));
                d.is_dir().then(|| Record {
                    env: None,
                    ..read(&d, &[])
                })
            })
            .collect()
    }

    /// Forgets the recorded calls.
    pub fn clear(&self) {
        let rec = self.state.join("rec");
        fs::remove_dir_all(&rec).unwrap();
        fs::create_dir_all(&rec).unwrap();
    }
}

/// `jq -cn` of `test_ask.sh` / `test_history.sh`'s fake: one completed turn
/// answering `text`.
pub fn codex_answer(text: &str) -> Vec<u8> {
    format!(
        "{{\"type\":\"turn.started\"}}\n{{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":{}}}}}\n{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}\n",
        serde_json::to_string(text).unwrap()
    )
    .into_bytes()
}

/// Installs `app/providers/codex.sh` (the reference file) and the scripted
/// fake `bin/codex` (state in `script/vendor`, outside every compared
/// tree) in `fx`; sets `cli_path` to `<root>/bin:<process PATH>`, the
/// `PATH` bash's side gets from `Fixture::command`.
pub fn vendor_codex(
    fx: &super::launcher::Fixture,
    cli_path: &mut Option<std::ffi::OsString>,
) -> Scripted {
    let root = fx.root();
    let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../reference/ai-utils/providers/codex.sh");
    fs::copy(reference, root.join("app/providers/codex.sh")).unwrap();
    let s = install_scripted(&root.join("bin"), "codex", &root.join("script/vendor"));
    let mut path = root.join("bin").into_os_string();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());
    *cli_path = Some(path);
    s
}

/// The calls a vendor differential compares: argv with the value after
/// `--cd` (a fresh temp directory per call) read `<WORKDIR>`, and stdin.
/// The cwd is not compared: bash's is the script's, Rust's the test
/// process's (`core` never reads it).
pub fn vendor_calls(s: &Scripted) -> Vec<(Vec<String>, String)> {
    s.records()
        .into_iter()
        .map(|r| {
            let mut argv: Vec<String> = r
                .argv
                .unwrap_or_default()
                .iter()
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect();
            if let Some(i) = argv.iter().position(|a| a == "--cd")
                && let Some(w) = argv.get_mut(i + 1)
            {
                *w = "<WORKDIR>".to_owned();
            }
            let stdin = String::from_utf8_lossy(&r.stdin.unwrap_or_default()).into_owned();
            (argv, stdin)
        })
        .collect()
}
