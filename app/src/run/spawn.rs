//! Starting a claimed task's run: bash's tmux line, or a detached child.

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use ai_core::brief::launch::{BriefLaunch, BriefSpawner};
use ai_core::picker::Sessions;
use ai_core::queue::task_name;
use ai_core::sweep::{Claimed, Spawner};
use ai_core::tree::Tree;

use super::detached;

/// bash's launch (l.1686): `tmux new-session -d -s <session> bash -lc
/// "TASKS_DIR=<q> <self> --run <q> --runner <q>"`.
pub struct TmuxSpawner {
    /// `SELF_BIN`: [`crate::legacy::LegacyEnv::self_bin`].
    pub self_bin: PathBuf,
    /// `$TASKS_DIR` as typed: the tmux server has its own environment, so
    /// the tree is passed on the line.
    pub tasks_dir: OsString,
}

/// bash's line for `bash -lc`: `TASKS_DIR=<q> <self> --run <q> --runner <q>`.
fn tmux_line(tasks_dir: &OsStr, self_bin: &Path, file: &Path, runner: &str) -> Vec<u8> {
    let mut line = b"TASKS_DIR=".to_vec();
    shell_word(&mut line, tasks_dir.as_bytes());
    line.push(b' ');
    shell_word(&mut line, self_bin.as_os_str().as_bytes());
    line.extend_from_slice(b" --run ");
    shell_word(&mut line, file.as_os_str().as_bytes());
    line.extend_from_slice(b" --runner ");
    shell_word(&mut line, runner.as_bytes());
    line
}

/// `tmux new-session -d -s <session> bash -lc <line>`. tmux's status, as
/// bash's `set -e` reads it: anything but 0 is an error. tmux prints its
/// own message to the inherited stderr.
fn tmux_new_session(session: &str, line: &[u8]) -> io::Result<()> {
    let status = Command::new("tmux")
        .args(["new-session", "-d", "-s", session, "bash", "-lc"])
        .arg(OsStr::from_bytes(line))
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("tmux {status}")))
    }
}

impl Spawner for TmuxSpawner {
    fn spawn(&self, claimed: &Claimed) -> io::Result<()> {
        let line = tmux_line(
            &self.tasks_dir,
            &self.self_bin,
            &claimed.task_file,
            &claimed.runner,
        );
        tmux_new_session(&claimed.session, &line)
    }
}

/// bash's brief launch: the same tmux line, running `ai-brief --run`.
pub struct TmuxBriefSpawner {
    /// `SELF_BIN` for `ai-brief`: [`crate::legacy::LegacyEnv::self_bin`].
    pub self_bin: PathBuf,
    /// `$TASKS_DIR` as typed.
    pub tasks_dir: OsString,
}

impl BriefSpawner for TmuxBriefSpawner {
    fn spawn(&self, l: &BriefLaunch) -> io::Result<()> {
        let line = tmux_line(&self.tasks_dir, &self.self_bin, &l.brief_file, &l.runner);
        tmux_new_session(&l.session, &line)
    }

    /// bash's `BRIEF_BIN` check (`[ -x ]`): an executable regular file.
    fn ready(&self, err: &mut dyn Write) -> Result<(), u8> {
        let ok = std::fs::metadata(&self.self_bin)
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            && rustix::fs::access(&self.self_bin, rustix::fs::Access::EXEC_OK).is_ok();
        if ok {
            return Ok(());
        }
        let mut msg = b"ai-brief not found or not executable: ".to_vec();
        msg.extend_from_slice(self.self_bin.as_os_str().as_bytes());
        msg.push(b'\n');
        let _ = err.write_all(&msg);
        Err(1)
    }
}

/// One word for `bash -lc`: bare when every byte is in
/// `[A-Za-z0-9_./:=@%+,-]` and the word is not empty, as `printf %q` leaves
/// it; else single-quoted, a `'` written `'\''`. An unsafe word's bytes
/// differ from `printf %q`'s; bash reads the same word back.
fn shell_word(line: &mut Vec<u8>, word: &[u8]) {
    let safe = |b: &u8| b.is_ascii_alphanumeric() || b"_./:=@%+,-".contains(b);
    if !word.is_empty() && word.iter().all(safe) {
        line.extend_from_slice(word);
        return;
    }
    line.push(b'\'');
    for &b in word {
        if b == b'\'' {
            line.extend_from_slice(b"'\\''");
        } else {
            line.push(b);
        }
    }
    line.push(b'\'');
}

/// The native run: `<exe> task:exec <file> --runner <runner>` in its own
/// session, `TASKS_DIR=<tree>`, stdin `/dev/null`, output appended to
/// `<tree>/cron.log` when it exists, else `/dev/null`.
pub struct SetsidSpawner {
    /// The `ai` binary.
    pub exe: PathBuf,
    pub tree: PathBuf,
    /// The last child's pid, for [`Spawner::announce`].
    pid: Cell<Option<u32>>,
}

impl SetsidSpawner {
    pub fn new(exe: PathBuf, tree: PathBuf) -> SetsidSpawner {
        SetsidSpawner {
            exe,
            tree,
            pid: Cell::new(None),
        }
    }
}

impl Spawner for SetsidSpawner {
    fn spawn(&self, claimed: &Claimed) -> io::Result<()> {
        // Not waited for: the sweep exits right after, and init reaps the
        // run.
        let child = detached(&self.exe, &self.tree)?
            .arg("task:exec")
            .arg(&claimed.task_file)
            .arg("--runner")
            .arg(&claimed.runner)
            .spawn()?;
        self.pid.set(Some(child.id()));
        Ok(())
    }

    fn announce(&self, claimed: &Claimed, done_dir: &Path, out: &mut dyn Write) {
        let name = task_name(&claimed.task_file);
        let pid = self
            .pid
            .get()
            .map_or_else(|| "?".to_owned(), |p| p.to_string());
        let _ = writeln!(
            out,
            "Task '{name}' started (pid {pid}, runner: {}).",
            claimed.runner
        );
        let _ = writeln!(out, "Result  : {}/*_{name}.md", done_dir.display());
    }
}

/// The native `brief:decompose`: `<exe> brief:decompose --run <file>
/// --runner <runner>` in its own session, as [`SetsidSpawner`] runs a task.
pub struct SetsidBriefSpawner {
    /// The `ai` binary.
    pub exe: PathBuf,
    pub tree: PathBuf,
    /// The last child's pid, for [`BriefSpawner::announce`].
    pid: Cell<Option<u32>>,
}

impl SetsidBriefSpawner {
    pub fn new(exe: PathBuf, tree: PathBuf) -> SetsidBriefSpawner {
        SetsidBriefSpawner {
            exe,
            tree,
            pid: Cell::new(None),
        }
    }
}

impl BriefSpawner for SetsidBriefSpawner {
    fn spawn(&self, l: &BriefLaunch) -> io::Result<()> {
        let child = detached(&self.exe, &self.tree)?
            .arg("brief:decompose")
            .arg("--run")
            .arg(&l.brief_file)
            .arg("--runner")
            .arg(&l.runner)
            .spawn()?;
        self.pid.set(Some(child.id()));
        Ok(())
    }

    fn announce(
        &self,
        l: &BriefLaunch,
        name: &OsStr,
        stamp: &str,
        tree: &Tree,
        out: &mut dyn Write,
    ) {
        let pid = self
            .pid
            .get()
            .map_or_else(|| "?".to_owned(), |p| p.to_string());
        let mut head = b"Decomposing '".to_vec();
        head.extend_from_slice(name.as_bytes());
        head.extend_from_slice(format!("' (pid {pid}, runner: {}).\n", l.runner).as_bytes());
        let _ = out.write_all(&head);
        let _ = writeln!(out, "Tasks will be stamped: ## Runner {stamp}");
        let _ = writeln!(
            out,
            "Result  : {review}/ (review it, then move what you want into {gate}/)",
            gate = tree.inbox().display(),
            review = tree.backlog_review().display(),
        );
    }

    fn list_hint(&self, _out: &mut dyn Write) {}
}

/// No session is ever live: the native sweep's check when `tmux` is not on
/// `PATH`.
pub struct NoSessions;

impl Sessions for NoSessions {
    fn is_live(&self, _session: &str) -> bool {
        false
    }
}
