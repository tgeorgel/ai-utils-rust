//! Shared test support, included with `mod support;`.
#![allow(dead_code)]

pub mod scratch;

use std::path::Path;
use std::process::Command;

/// The built `ai` binary, with an empty environment except a scratch `HOME`
/// and `TASKS_DIR`, and the test's own `PATH`. Its cwd is the scratch `HOME`,
/// so anything the framework would drop in the cwd shows up there too.
pub fn ai(home: &Path, tasks: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ai"));
    command
        .env_clear()
        .env("HOME", home)
        .env("TASKS_DIR", tasks)
        .current_dir(home);
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    command
}
