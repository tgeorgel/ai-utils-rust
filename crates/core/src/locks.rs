//! Exclusive locks on the bash tool's lock files, taken with `flock(2)` like
//! its `exec 9>"$LOCK_DIR/<name>.lock"; flock -w <sec> 9`, so a Rust holder
//! and a bash holder exclude each other.
//!
//! The file descriptor is opened close-on-exec: a child process (an agent
//! call) never inherits the lock, which bash has to arrange by hand (`9>&-`).

use crate::tree::Tree;
use rustix::fs::{FlockOperation, flock};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(50);

impl Tree {
    /// `.locks/inbox.lock`: shared by every runner, held for the claim only.
    pub fn inbox_lock(&self) -> PathBuf {
        self.locks().join("inbox.lock")
    }

    /// `.locks/<canonical>.lock`: shared by every runner, held for the whole
    /// run and its evaluation. Pass the `canonical_project` name.
    pub fn project_lock(&self, canonical: &str) -> PathBuf {
        let mut p = self.locks().into_os_string();
        p.push(format!("/{canonical}.lock"));
        PathBuf::from(p)
    }
}

/// A held lock, released when dropped (closing the descriptor).
#[derive(Debug)]
pub struct LockGuard {
    _file: File,
}

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("timed out waiting for the lock")]
    Timeout,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Opens (creating it and its directory) the lock file for writing.
fn open(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
}

fn try_on(file: &File) -> io::Result<bool> {
    match flock(file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(true),
        Err(e) if e == rustix::io::Errno::WOULDBLOCK => Ok(false),
        Err(e) if e == rustix::io::Errno::INTR => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Takes the lock, waiting up to `wait` (polled every 50 ms), like
/// `flock -w`. `Duration::ZERO` tries once.
pub fn lock_exclusive(path: &Path, wait: Duration) -> Result<LockGuard, LockError> {
    let file = open(path)?;
    // A wait too large to represent means "wait forever".
    let deadline = Instant::now().checked_add(wait);
    loop {
        if try_on(&file)? {
            return Ok(LockGuard { _file: file });
        }
        let pause = match deadline {
            Some(d) => {
                let now = Instant::now();
                if now >= d {
                    return Err(LockError::Timeout);
                }
                POLL.min(d - now)
            }
            None => POLL,
        };
        std::thread::sleep(pause);
    }
}

/// Takes the lock if it is free (`flock -n`): `None` when someone holds it.
pub fn try_lock(path: &Path) -> io::Result<Option<LockGuard>> {
    let file = open(path)?;
    Ok(try_on(&file)?.then_some(LockGuard { _file: file }))
}
