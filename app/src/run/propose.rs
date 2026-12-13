//! Launching `ai-propose` for a task grading just moved to `review/`.

use std::path::PathBuf;

use ai_core::run::ProposalLauncher;

use super::detached;
use crate::legacy::is_executable;

/// bash's `launch_proposal` (l.144): `<bin> <task>` when `bin` is
/// executable, detached in its own session, with `TASKS_DIR` and, for an
/// isolated run, the worktree variables. Any failure is ignored: a
/// proposal changes nothing about the task's outcome.
pub struct ExecProposalLauncher {
    /// [`crate::legacy::LegacyEnv::propose_bin`].
    pub bin: PathBuf,
    pub tree: PathBuf,
    /// What bash has exported by then (`AI_WORKTREE` and friends).
    pub worktree_env: Vec<(String, String)>,
}

impl ProposalLauncher for ExecProposalLauncher {
    fn launch(&self, task_name: &str) {
        if !is_executable(&self.bin) {
            return;
        }
        let Ok(mut command) = detached(&self.bin, &self.tree) else {
            return;
        };
        // Not waited for: the run exits right after, and init reaps the
        // proposal.
        let _ = command
            .arg(task_name)
            .envs(self.worktree_env.iter().map(|(k, v)| (k, v)))
            .spawn();
    }
}

/// Launches nothing: `task:exec` until `review:propose` exists.
pub struct NoProposals;

impl ProposalLauncher for NoProposals {
    fn launch(&self, _task_name: &str) {}
}
