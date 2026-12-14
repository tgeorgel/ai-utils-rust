//! The production side of a run: how a claimed task is started (a tmux
//! session or a detached `setsid` child), who grades it (the `ai-eval`
//! executable), and how a proposal is launched. Core's traits, the
//! processes behind them.

mod grade;
mod propose;
mod signals;
mod spawn;

pub use grade::ExecGrader;
pub use propose::{ExecProposalLauncher, NoProposals};
pub use signals::{RunGuard, checkpoint, descendants, install_run_guard};
pub use spawn::{NoSessions, SetsidBriefSpawner, SetsidSpawner, TmuxBriefSpawner, TmuxSpawner};

use std::fs::File;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// bash's `TASKS_DIR="$TASKS_DIR" setsid "$bin" … </dev/null >>"$out" 2>&1 &`
/// (`launch_proposal`), arguments to add: a new session (so no signal to the
/// caller's group reaches it), stdin `/dev/null`, stdout and stderr appended
/// to `<tree>/cron.log` when it is a file, else `/dev/null`.
///
/// The lock files are opened close-on-exec, so the child holds none
/// (bash closes fds 7–9 by hand).
fn detached(bin: &Path, tree: &Path) -> io::Result<Command> {
    let log = tree.join("cron.log");
    let out = if log.is_file() {
        File::options().append(true).open(&log)?
    } else {
        File::options().write(true).open("/dev/null")?
    };
    let err = out.try_clone()?;
    let mut command = Command::new(bin);
    command
        .env("TASKS_DIR", tree)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    // SAFETY: `setsid(2)` is async-signal-safe, and the closure touches no
    // memory of the parent: it is sound between fork and exec.
    unsafe {
        command.pre_exec(|| rustix::process::setsid().map(drop).map_err(io::Error::from));
    }
    Ok(command)
}
