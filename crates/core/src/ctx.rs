//! Shared context handed to queue operations.

use crate::config::Config;
use crate::tree::Tree;
use std::path::PathBuf;

/// Everything a queue operation needs besides its own arguments.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub tree: Tree,
    pub cfg: Config,
    pub providers_dir: Option<PathBuf>,
    pub home: PathBuf,
}
