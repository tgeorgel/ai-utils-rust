//! `## Precondition` shell commands, run before a task may be claimed
//! (`precondition_lines` / `precondition_check` in `lib.sh`,
//! `refresh_preconditions` in `ai-task`).

use crate::ctx::Ctx;
use crate::notify::Notifier;
use crate::project::{canonical_project, project_working_dir_with_home};
use crate::queue::{inbox_by_age, task_stem};
use crate::taskfile::project_from_task;
use crate::tree::Tree;
use chrono::NaiveDateTime;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `[[:space:]]`.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

/// A line matching `^## Precondition[[:space:]]*$`.
fn is_heading(line: &str) -> bool {
    line.strip_prefix("## Precondition")
        .is_some_and(|r| r.chars().all(is_space))
}

/// True when some line is the `## Precondition` heading.
pub fn has_section(c: &str) -> bool {
    c.split('\n').any(is_heading)
}

/// The command lines of the section: blank (awk `NF == 0`) and `#` comment
/// lines skipped, ends at the next `## ` heading.
pub fn precondition_lines(c: &str) -> Vec<String> {
    let mut in_section = false;
    let mut out = Vec::new();
    for line in c.split('\n') {
        if is_heading(line) {
            in_section = true;
        } else if in_section {
            if line.starts_with("## ") {
                break;
            }
            let blank = line.chars().all(|c| matches!(c, ' ' | '\t' | '\n'));
            let comment = line.trim_start_matches(is_space).starts_with('#');
            if !blank && !comment {
                out.push(line.to_owned());
            }
        }
    }
    out
}

/// The first failing command of a task's precondition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub command: String,
    pub exit: i32,
    /// Seconds allowed, set when `exit` is 124 (bash tests only the status).
    pub timed_out_after: Option<u64>,
    /// Last five lines of stdout and stderr, merged.
    pub tail: Vec<String>,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "command: {}\nexit: {}", self.command, self.exit)?;
        if let Some(t) = self.timed_out_after {
            write!(f, " (timed out after {t}s)")?;
        }
        for l in &self.tail {
            write!(f, "\n{l}")?;
        }
        Ok(())
    }
}

struct Ran {
    exit: i32,
    output: Vec<u8>,
}

/// The timeout used when a caller passes 0: a check never runs unbounded.
pub const DEFAULT_TIMEOUT_SEC: u64 = 30;

/// Runs `bash -c line` in its own process group with stdin null and stdout
/// and stderr on one pipe. The deadline covers the command and the read of
/// its output: at the deadline the whole group is killed.
fn run_line(line: &str, wd: &Path, timeout_sec: u64) -> io::Result<Ran> {
    let (mut reader, writer) = io::pipe()?;
    let mut cmd = Command::new("bash");
    cmd.arg("-c")
        .arg(line)
        .current_dir(wd)
        .env("PWD", wd)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer);
    let mut child = cmd.spawn()?;
    drop(cmd); // closes our copies of the write end
    let gid = rustix::process::Pid::from_raw(child.id() as i32);
    let kill_group = || {
        if let Some(g) = gid {
            let _ = rustix::process::kill_process_group(g, rustix::process::Signal::KILL);
        }
    };

    let buf = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = mpsc::channel::<()>();
    let sink = Arc::clone(&buf);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = reader.read(&mut chunk) {
            if n == 0 {
                break;
            }
            sink.lock().unwrap().extend_from_slice(&chunk[..n]);
        }
        let _ = tx.send(());
    });

    let deadline = Instant::now() + Duration::from_secs(timeout_sec);
    let expired = || Instant::now() >= deadline;
    let mut status = None;
    while status.is_none() && !expired() {
        status = child.try_wait()?;
        if status.is_none() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let exit = match status {
        Some(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        None => {
            kill_group();
            let _ = child.wait();
            124
        }
    };
    // Wait for the output to end (a background child may hold the pipe),
    // then kill whatever is left of the group.
    if rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .is_err()
    {
        kill_group();
        let _ = rx.recv_timeout(Duration::from_millis(500));
    } else {
        kill_group();
    }
    let output = buf.lock().unwrap().clone();
    Ok(Ran { exit, output })
}

/// `precondition_check`: `Ok` when every command passes (or the section is
/// absent). Commands run in the project's working directory, else `home`.
/// A `timeout_sec` of 0 means [`DEFAULT_TIMEOUT_SEC`], never no limit.
pub fn precondition_check(
    tree: &Tree,
    task: &Path,
    timeout_sec: u64,
    home: &Path,
) -> Result<(), Failure> {
    let timeout_sec = match timeout_sec {
        0 => DEFAULT_TIMEOUT_SEC,
        n => n,
    };
    let content = fs::read(task)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let proj = project_from_task(&content);
    let wd = (!proj.is_empty())
        .then(|| canonical_project(tree, &proj))
        .flatten()
        .and_then(|p| project_working_dir_with_home(tree, &p, home))
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| home.to_path_buf());
    for line in precondition_lines(&content) {
        let Ok(ran) = run_line(&line, &wd, timeout_sec) else {
            return Err(Failure {
                command: line,
                exit: 127,
                timed_out_after: None,
                tail: Vec::new(),
            });
        };
        if ran.exit != 0 {
            let text = String::from_utf8_lossy(&ran.output);
            let text = text.trim_end_matches('\n');
            let lines: Vec<&str> = if text.is_empty() {
                Vec::new()
            } else {
                text.split('\n').collect()
            };
            let tail = lines[lines.len().saturating_sub(5)..]
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
            return Err(Failure {
                command: line,
                exit: ran.exit,
                timed_out_after: (ran.exit == 124).then_some(timeout_sec),
                tail,
            });
        }
    }
    Ok(())
}

/// `sed -n 's/^<key>: //p'` over a report, joined by newlines.
fn field(report: &str, key: &str) -> String {
    let prefix = format!("{key}: ");
    report
        .split('\n')
        .filter_map(|l| l.strip_prefix(&prefix))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `refresh_preconditions`: one status file per waiting task in `dir`.
/// `filter(task, content)` says whether the picker could take the task now
/// (dependency met, runner matching); other tasks are not checked.
pub fn refresh_preconditions(
    ctx: &Ctx,
    dir: &Path,
    notify: Option<&dyn Notifier>,
    now: NaiveDateTime,
    filter: &dyn Fn(&Path, &str) -> bool,
    out: &mut dyn Write,
) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    for e in fs::read_dir(dir)?.filter_map(Result::ok) {
        let name = e.file_name();
        if name.to_string_lossy().starts_with('.')
            || !fs::metadata(e.path()).is_ok_and(|m| m.is_file())
        {
            continue;
        }
        let mut inbox_name = name.clone();
        inbox_name.push(".md");
        if !fs::metadata(ctx.tree.inbox().join(inbox_name)).is_ok_and(|m| m.is_file()) {
            let _ = fs::remove_file(e.path());
        }
    }
    let stamp = now.format("%Y-%m-%d %H:%M").to_string();
    for f in inbox_by_age(&ctx.tree) {
        let Ok(bytes) = fs::read(&f) else { continue };
        let content = String::from_utf8_lossy(&bytes).into_owned();
        if !has_section(&content) || !filter(&f, &content) {
            continue;
        }
        // The picker reads the marker under the same raw name.
        let stem = task_stem(&f);
        let raw = stem.as_bytes();
        let name = stem.to_string_lossy();
        let marker = dir.join(&stem);
        let timeout = ctx.cfg.precondition_timeout_sec();
        match precondition_check(&ctx.tree, &f, timeout, &ctx.home) {
            Ok(()) => {
                if marker.is_file() {
                    let _ = fs::remove_file(&marker);
                    out.write_all(b"Precondition met, task claimable again: ")?;
                    out.write_all(raw)?;
                    out.write_all(b"\n")?;
                }
            }
            Err(failure) => {
                let report = failure.to_string();
                let since = fs::read(&marker)
                    .ok()
                    .and_then(|b| {
                        String::from_utf8_lossy(&b)
                            .split('\n')
                            .find_map(|l| l.strip_prefix("since: ").map(str::to_owned))
                    })
                    .unwrap_or_default();
                let first = if since.is_empty() { &stamp } else { &since };
                let mut tmp = tempfile::Builder::new().prefix(".tmp.").tempfile_in(dir)?;
                write!(tmp, "since: {first}\nchecked: {stamp}\n{report}\n")?;
                tmp.persist(&marker).map_err(|e| e.error)?;
                out.write_all(b"Waiting on precondition: ")?;
                out.write_all(raw)?;
                writeln!(out, " ({})", field(&report, "exit"))?;
                if since.is_empty()
                    && let Some(n) = notify
                {
                    n.critical(
                        "ai-task: Waiting on Precondition",
                        &format!(
                            "{name} will not be claimed until its ## Precondition passes. Failed: {}",
                            field(&report, "command")
                        ),
                    );
                }
            }
        }
    }
    Ok(())
}
