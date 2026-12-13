//! `ai-eval`'s `## Test Command` phase (bash l.202–285).
//!
//! The section is what `awk '/^## Test Command/{found=1; next} found &&
//! /^## /{exit} found{print}'` prints. Bash reads it with
//! `while IFS= read -r line; do … done < <(awk …)`, so every command started
//! inside the loop has that pipe as its stdin: a command that reads stdin
//! consumes the section lines after it. That is reproduced with one real
//! pipe, read here a byte at a time as bash's `read` does on a pipe.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use super::{EvalCode, Evaluation};

/// How the test phase ended when it does not end the evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tests {
    /// No `## Test Command` section, or nothing in it ran.
    NoneRan,
    /// At least one command ran and every one exited 0.
    Passed,
}

/// Whether some line of `text` starts with `prefix` (`grep -q "^prefix"`).
pub(crate) fn has_line_prefix(text: &[u8], prefix: &[u8]) -> bool {
    text.split(|&b| b == b'\n').any(|l| l.starts_with(prefix))
}

/// The awk section: every line after a `## Test Command…` line up to the
/// next `## ` line, each with a `\n`. A later `## Test Command…` line is
/// skipped, not an end.
pub(crate) fn section(text: &[u8]) -> Vec<u8> {
    let body = text.strip_suffix(b"\n").unwrap_or(text);
    let mut out = Vec::new();
    let mut found = false;
    for line in body.split(|&b| b == b'\n') {
        if line.starts_with(b"## Test Command") {
            found = true;
        } else if found && line.starts_with(b"## ") {
            break;
        } else if found {
            out.extend_from_slice(line);
            out.push(b'\n');
        }
    }
    out
}

/// `${s// }` is empty: only spaces count as blank.
fn blank(s: &[u8]) -> bool {
    s.iter().all(|&b| b == b' ')
}

/// One line as `IFS= read -r line || [ -n "$line" ]` reads it from a pipe,
/// one byte at a time so nothing past the newline is taken from the commands
/// that share the pipe. `None` at end of input. NUL bytes are dropped.
fn read_line(r: &mut impl Read) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match r.read(&mut byte) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Ok(0) | Err(_) => return (!line.is_empty()).then_some(line),
            Ok(_) if byte[0] == b'\n' => return Some(line),
            Ok(_) if byte[0] == 0 => {}
            Ok(_) => line.push(byte[0]),
        }
    }
}

/// How each test command is started.
pub(crate) struct TestEnv<'a> {
    pub timeout_sec: u64,
    /// The configured minutes as written, for the timeout report.
    pub timeout_min: &'a str,
    /// bash's `AI_RUNNER`, which the commands inherit from `ai-eval`.
    pub ai_runner: Option<&'a str>,
    /// The variables `ai-eval` inherited from its caller.
    pub env: &'a [(String, String)],
    /// The worktree each command starts from (`( cd "$WORKTREE" && … )`),
    /// or none: `ai-eval`'s own directory.
    pub cwd: Option<&'a Path>,
    /// Called after each command's wait.
    pub checkpoint: &'a dyn Fn(),
}

/// `timeout <sec> bash -c <cmd> >> capture 2>&1`, from `env.cwd` when
/// set: the exit status, or `128 + signal` when killed by one.
fn run_one(cmd: &[u8], env: &TestEnv, capture: &File, stdin: Stdio) -> i32 {
    if let Some(dir) = env.cwd
        && !dir.is_dir()
    {
        // `cd` fails inside the subshell: status 1, its message captured.
        let _ = writeln!(
            &*capture,
            "ai-eval: cd: {}: No such file or directory",
            dir.display()
        );
        return 1;
    }
    let spawned = (|| {
        let mut c = Command::new("timeout");
        if let Some(dir) = env.cwd {
            // `cd` exports the logical directory as `PWD`, which the
            // command's `pwd` then prints.
            c.current_dir(dir);
            if let Some(pwd) = logical_pwd(dir) {
                c.env("PWD", pwd);
            }
        }
        // bash: the commands see ai-eval's AI_RUNNER, or none.
        match env.ai_runner {
            Some(r) => c.env("AI_RUNNER", r),
            None => c.env_remove("AI_RUNNER"),
        };
        c.envs(env.env.iter().map(|(k, v)| (k, v)));
        c.arg(env.timeout_sec.to_string())
            .arg("bash")
            .arg("-c")
            .arg(OsStr::from_bytes(cmd))
            .stdin(stdin)
            .stdout(capture.try_clone()?)
            .stderr(capture.try_clone()?)
            .status()
    })();
    match spawned {
        Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        Err(e) => {
            // bash: "<script>: line N: timeout: command not found", status 127.
            let _ = writeln!(&*capture, "ai-eval: timeout: {e}");
            127
        }
    }
}

/// The `PWD` bash's `cd <dir>` sets for an absolute `dir`: `.` and empty
/// components dropped, `..` removing the one before it. `None` for a
/// relative `dir`, whose `PWD` depends on a directory `core` never reads.
fn logical_pwd(dir: &Path) -> Option<PathBuf> {
    if !dir.is_absolute() {
        return None;
    }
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
    Some(out)
}

/// `$(cat "$TEST_TMP")`: NULs dropped, trailing newlines stripped.
fn captured(capture: &mut File) -> String {
    let mut bytes = Vec::new();
    let _ = capture.seek(SeekFrom::Start(0));
    let _ = capture.read_to_end(&mut bytes);
    bytes.retain(|&b| b != 0);
    while bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn timed_out_report(timeout_min: &str, cmd: &[u8], output: &str) -> String {
    format!(
        "## Test Results\n\nCommand timed out after {timeout_min}m (verdict inconclusive):\n```\n{}\n```\n\nPartial output:\n```\n{output}\n```\n",
        String::from_utf8_lossy(cmd)
    )
}

fn failed_report(exit: i32, cmd: &[u8], output: &str) -> String {
    format!(
        "## Test Results\n\nCommand failed (exit {exit}):\n```\n{}\n```\n\nOutput:\n```\n{output}\n```\n\nVERDICT: FAIL\n",
        String::from_utf8_lossy(cmd)
    )
}

/// Runs the task's `## Test Command` section. `Err` ends the evaluation:
/// a failing command (`Fail` with the report) or a timeout (`TestTimeout`).
pub(crate) fn run_tests(
    task: &[u8],
    env: &TestEnv,
    err: &mut dyn Write,
) -> Result<Tests, Evaluation> {
    if !has_line_prefix(task, b"## Test Command") {
        return Ok(Tests::NoneRan);
    }
    let mut capture = match tempfile::tempfile() {
        Ok(f) => f,
        Err(e) => {
            // bash: `TEST_TMP=$(mktemp)` fails under `set -e`: exit 1.
            let _ = writeln!(err, "ai-eval: mktemp: {e}");
            return Err(Evaluation {
                code: EvalCode::Fail,
                report: None,
                limit: None,
            });
        }
    };

    let (mut reader, writer) = io::pipe().map_err(|e| {
        let _ = writeln!(err, "ai-eval: pipe: {e}");
        Evaluation {
            code: EvalCode::Fail,
            report: None,
            limit: None,
        }
    })?;
    let section = section(task);
    // Detached, like bash's process substitution, which it never waits
    // for: a background command still holding the pipe cannot hang us.
    std::thread::spawn(move || {
        let mut writer = writer;
        let _ = writer.write_all(&section);
    });

    let mut ran = false;
    let mut acc: Vec<u8> = Vec::new();
    let mut failed: Option<(i32, Vec<u8>)> = None;
    let mut timed_out: Option<Vec<u8>> = None;
    while let Some(line) = read_line(&mut reader) {
        if line.starts_with(b"```") || line.starts_with(b"~~~") {
            continue;
        }
        if let Some(head) = line.strip_suffix(b"\\") {
            acc.extend_from_slice(head);
            continue;
        }
        let mut cmd = std::mem::take(&mut acc);
        cmd.extend_from_slice(&line);
        if blank(&cmd) {
            continue;
        }
        ran = true;
        let stdin = reader
            .try_clone()
            .map_or_else(|_| Stdio::null(), Stdio::from);
        let status = run_one(&cmd, env, &capture, stdin);
        (env.checkpoint)();
        match status {
            0 => {}
            124 => {
                timed_out = Some(cmd);
                break;
            }
            code => {
                failed = Some((code, cmd));
                break;
            }
        }
    }
    // Ends the feeder's write if the loop stopped early.
    drop(reader);

    // The leftover of a section ending in a backslash runs outside the
    // loop's redirect, so with ai-eval's own stdin.
    if timed_out.is_none() && failed.is_none() && !blank(&acc) {
        ran = true;
        let status = run_one(&acc, env, &capture, Stdio::inherit());
        (env.checkpoint)();
        match status {
            0 => {}
            124 => timed_out = Some(acc),
            code => failed = Some((code, acc)),
        }
    }

    if let Some(cmd) = timed_out {
        let output = captured(&mut capture);
        return Err(Evaluation {
            code: EvalCode::TestTimeout,
            report: Some(timed_out_report(env.timeout_min, &cmd, &output)),
            limit: None,
        });
    }
    if let Some((code, cmd)) = failed {
        let output = captured(&mut capture);
        return Err(Evaluation {
            code: EvalCode::Fail,
            report: Some(failed_report(code, &cmd, &output)),
            limit: None,
        });
    }
    Ok(if ran { Tests::Passed } else { Tests::NoneRan })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_matches_awk() {
        let t = b"# t\n## Test Command\na\n### x\n## Test Commands\nb\n## Next\nc\n";
        assert_eq!(section(t), b"a\n### x\nb\n");
        // A last line without a newline gets one; CR is kept.
        assert_eq!(section(b"## Test Command\r\na\r\nb"), b"a\r\nb\n");
        assert_eq!(section(b"no section\n"), b"");
        assert_eq!(section(b""), b"");
        assert_eq!(section(b"## Test Command\n\n\n"), b"\n\n");
    }

    #[test]
    fn line_prefix_is_grep_anchor() {
        assert!(has_line_prefix(
            b"x\n## Test Commandos\n",
            b"## Test Command"
        ));
        assert!(!has_line_prefix(b" ## Test Command\n", b"## Test Command"));
    }

    #[test]
    fn read_line_is_bash_read() {
        let mut r: &[u8] = b"a\0b\n\nlast";
        assert_eq!(read_line(&mut r).unwrap(), b"ab");
        assert_eq!(read_line(&mut r).unwrap(), b"");
        assert_eq!(read_line(&mut r).unwrap(), b"last");
        assert_eq!(read_line(&mut r), None);
    }

    #[test]
    fn logical_pwd_is_cds() {
        let p = |s: &str| logical_pwd(Path::new(s)).map(|p| p.display().to_string());
        assert_eq!(p("/a/b/"), Some("/a/b".into()));
        assert_eq!(p("/a//./b/../c"), Some("/a/c".into()));
        assert_eq!(p("/.."), Some("/".into()));
        assert_eq!(p("rel/x"), None);
    }

    #[test]
    fn blank_is_spaces_only() {
        assert!(blank(b""));
        assert!(blank(b"   "));
        assert!(!blank(b"\t"));
        assert!(!blank(b" \r"));
    }

    #[test]
    fn reports_match_bash_printf() {
        assert_eq!(
            failed_report(3, b"exit 3", "x"),
            "## Test Results\n\nCommand failed (exit 3):\n```\nexit 3\n```\n\nOutput:\n```\nx\n```\n\nVERDICT: FAIL\n"
        );
        assert_eq!(
            timed_out_report("0.5", b"sleep 9", ""),
            "## Test Results\n\nCommand timed out after 0.5m (verdict inconclusive):\n```\nsleep 9\n```\n\nPartial output:\n```\n\n```\n"
        );
    }
}
