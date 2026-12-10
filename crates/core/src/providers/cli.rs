//! Runs a vendor CLI the way the provider files' `ai_run` does, in one of
//! two forms:
//!
//! ```bash
//! # run_in (claude.sh): a subshell that may cd, then execs
//! ( [cd "$workdir" || exit 126]
//!   exec timeout "$timeout_sec" <program> <args…> ) > "$json_out" 2> "$err_out"
//! # run (grok.sh, codex.sh): a plain command, [stdin from a here-string]
//! timeout "$timeout_sec" <program> <args…> > "$json_out" 2> "$err_out" [<<< …]
//! ```
//!
//! What bash does at each step, measured in `rust:1.99` (bash 5.2, GNU
//! coreutils `timeout`), and reproduced here:
//!
//! - **Captures** are opened `json_out` first, then `err_out`, created and
//!   truncated. A failed open is status 1 with bash's message on the
//!   process stderr (the capture it names was not opened), and nothing
//!   runs; when `err_out` fails, `json_out` is already truncated. Bash
//!   writes `<file>: line <n>: <path>: <error>`; here the message is
//!   `<path>: <error>`.
//! - **`cd`** (`run_in` only) failing (no search permission) is status 126
//!   with `cd: <dir>: <error>` in the err capture. Bash prefixes it with
//!   the sourced file and line.
//! - **`timeout` not on the path**: status 127, in the err capture
//!   `exec: timeout: not found` (`run_in`) or `timeout: command not found`
//!   (`run`); bash prefixes both as above.
//! - **`timeout` not runnable**: 126. An argument over Linux's 128 KiB
//!   per-string limit (`E2BIG`) is one: bash writes
//!   `<path of timeout>: Argument list too long`, and after an `exec`
//!   (`run_in`) then, from its own follow-up check,
//!   `<path of timeout>: Success`; here the lines name `timeout`.
//! - **The CLI** missing or not executable is `timeout`'s own 127 or 126,
//!   its message in the err capture. A timeout is 124. A CLI killed by a
//!   signal makes `timeout` re-raise it, and bash's `$?` is 128 + n
//!   (bash's job notice, `Terminated`, `Killed …`, goes to the caller's
//!   stderr; it is not reproduced).
//!
//! `timeout` gets no `-k`: a CLI that ignores TERM is waited for, as in
//! bash. The environment is the process's, then `PATH` from `cli_path`,
//! then the request's `env`, then, after a `cd` into an absolute
//! directory, `PWD` as bash's `cd` sets it (`OLDPWD`, the caller's cwd,
//! is not set: `core` never reads the cwd). stdin is the given bytes, or `/dev/null`
//! (as `ShellProvider` gives bash; bash itself would pass its caller's).

use super::RunRequest;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

/// `timeout <secs> <program> <args…>` as a plain command (not `exec`ed),
/// stdout to `req.json_out`, stderr to `req.err_out`, in the current
/// directory. `cli_path` is the `PATH` both `timeout` and the CLI are
/// looked up in (`None`: the process's). `Ok` is bash's `$?`; `Err` only
/// when the child cannot be waited for or the err capture cannot be
/// written.
pub fn run(
    program: &str,
    args: &[OsString],
    stdin: Option<&[u8]>,
    req: &RunRequest,
    cli_path: Option<&OsStr>,
) -> io::Result<i32> {
    spawn(false, None, program, args, stdin, req, cli_path)
}

/// [`run`]'s command `exec`ed in a subshell, in `cwd` (bash's
/// `cd "$workdir" || exit 126` before the `exec`).
pub fn run_in(
    cwd: Option<&Path>,
    program: &str,
    args: &[OsString],
    stdin: Option<&[u8]>,
    req: &RunRequest,
    cli_path: Option<&OsStr>,
) -> io::Result<i32> {
    spawn(true, cwd, program, args, stdin, req, cli_path)
}

fn spawn(
    exec: bool,
    cwd: Option<&Path>,
    program: &str,
    args: &[OsString],
    stdin: Option<&[u8]>,
    req: &RunRequest,
    cli_path: Option<&OsStr>,
) -> io::Result<i32> {
    let Some(json) = open(&req.json_out) else {
        return Ok(1);
    };
    let Some(mut err) = open(&req.err_out) else {
        return Ok(1);
    };
    if let Some(dir) = cwd
        && let Err(e) = rustix::fs::access(dir, rustix::fs::Access::EXEC_OK)
    {
        writeln!(err, "cd: {}: {}", dir.display(), strerror(&e.into()))?;
        return Ok(126);
    }

    let mut cmd = Command::new("timeout");
    cmd.arg(req.timeout.as_secs().to_string())
        .arg(program)
        .args(args);
    if let Some(p) = cli_path {
        cmd.env("PATH", p);
    }
    cmd.envs(req.env.iter().map(|(k, v)| (k, v)));
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
        // bash's `cd` exports the logical directory as `PWD`; for a
        // relative one that needs the cwd, which `core` never reads.
        if dir.is_absolute() {
            cmd.env("PWD", logical(dir));
        }
    }
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(json)
    .stderr(err.try_clone()?);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            err.write_all(if exec {
                &b"exec: timeout: not found\n"[..]
            } else {
                &b"timeout: command not found\n"[..]
            })?;
            return Ok(127);
        }
        Err(e) => {
            writeln!(err, "timeout: {}", strerror(&e))?;
            if exec && e.raw_os_error() == Some(rustix::io::Errno::TOOBIG.raw_os_error()) {
                writeln!(err, "timeout: Success")?;
            }
            return Ok(126);
        }
    };
    drop(err);
    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // A CLI that exits without reading its stdin is not an error.
        if let Err(e) = pipe.write_all(bytes)
            && e.kind() != io::ErrorKind::BrokenPipe
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    }
    Ok(exit_code(child.wait()?))
}

/// An absolute path as bash's `cd` writes it to `PWD`: `.`, empty
/// components and a trailing `/` dropped, `..` removing the component
/// before it; exactly two leading slashes stay two, as in bash.
fn logical(dir: &Path) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let b = dir.as_os_str().as_bytes();
    let two = b.starts_with(b"//") && !b.starts_with(b"///");
    let mut out = PathBuf::from("/");
    for c in dir.components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    if two {
        let mut doubled = OsString::from("/");
        doubled.push(out);
        return doubled.into();
    }
    out
}

/// Creates or truncates a capture; on failure prints bash's message on
/// the process stderr.
fn open(path: &Path) -> Option<File> {
    File::create(path)
        .map_err(|e| eprintln!("{}: {}", path.display(), strerror(&e)))
        .ok()
}

/// The C library's text for an OS error, without Rust's ` (os error N)`.
fn strerror(e: &io::Error) -> String {
    let s = e.to_string();
    match (e.raw_os_error(), s.rfind(" (os error ")) {
        (Some(_), Some(i)) => s[..i].to_owned(),
        _ => s,
    }
}

/// The status bash reports: the exit code, or 128 + the signal.
pub(crate) fn exit_code(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    match status.signal() {
        Some(sig) => 128 + sig,
        None => status.code().unwrap_or(-1),
    }
}
