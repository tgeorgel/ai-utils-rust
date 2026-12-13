//! Starting a claimed task's run: bash's tmux line, or a detached child.

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use ai_core::picker::Sessions;
use ai_core::queue::task_name;
use ai_core::sweep::{Claimed, Spawner};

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

impl TmuxSpawner {
    /// The command `bash -lc` runs.
    fn line(&self, claimed: &Claimed) -> Vec<u8> {
        let mut line = b"TASKS_DIR=".to_vec();
        shell_word(&mut line, self.tasks_dir.as_bytes());
        line.push(b' ');
        shell_word(&mut line, self.self_bin.as_os_str().as_bytes());
        line.extend_from_slice(b" --run ");
        shell_word(&mut line, claimed.task_file.as_os_str().as_bytes());
        line.extend_from_slice(b" --runner ");
        shell_word(&mut line, claimed.runner.as_bytes());
        line
    }
}

impl Spawner for TmuxSpawner {
    /// tmux's status, as bash's `set -e` reads it: anything but 0 is an
    /// error. tmux prints its own message to the inherited stderr.
    fn spawn(&self, claimed: &Claimed) -> io::Result<()> {
        let status = Command::new("tmux")
            .args(["new-session", "-d", "-s", &claimed.session, "bash", "-lc"])
            .arg(OsStr::from_bytes(&self.line(claimed)))
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("tmux {status}")))
        }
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

/// No session is ever live: the native sweep's check when `tmux` is not on
/// `PATH`.
pub struct NoSessions;

impl Sessions for NoSessions {
    fn is_live(&self, _session: &str) -> bool {
        false
    }
}
