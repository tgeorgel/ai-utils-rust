//! Shared context handed to queue operations.

use crate::config::Config;
use crate::tree::Tree;
use std::ffi::OsString;
use std::path::PathBuf;

/// Everything a queue operation needs besides its own arguments.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub tree: Tree,
    pub cfg: Config,
    pub providers_dir: Option<PathBuf>,
    pub home: PathBuf,
    /// The `PATH` a compiled provider looks up `timeout` and its vendor
    /// CLI in; `None` is the process's. Set by the console commands from
    /// the process `PATH`; tests put a fake CLI first.
    pub cli_path: Option<OsString>,
}
