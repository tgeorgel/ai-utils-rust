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
