//! Terminal and stream helpers for the legacy commands.

use std::io::{self, IsTerminal, Read, Write};

pub fn stdin_is_tty() -> bool {
    io::stdin().is_terminal()
}

pub fn stderr_is_tty() -> bool {
    io::stderr().is_terminal()
}

pub fn read_stdin() -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    io::stdin().lock().read_to_end(&mut buf)?;
    Ok(buf)
}

/// Flushes both output streams and returns `status` as the exit code.
pub fn finish(status: u8) -> u8 {
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    status
}
