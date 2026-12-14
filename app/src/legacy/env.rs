//! The shim's environment. With `crate::env`, the only place in `app` that
//! reads the process environment.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ai_core::config::{Config, tasks_dir_from};
use ai_core::ctx::Ctx;
use ai_core::eval::WorktreeInputs;
use chrono::{DateTime, FixedOffset, Local};

/// What the shim hands to a `legacy:*` command, as bash's scripts see it.
#[derive(Debug, Clone)]
pub struct LegacyEnv {
    /// The shim's directory, already realpath'd by the shim; used as given.
    pub script_dir: PathBuf,
    pub home: PathBuf,
    pub tasks_env: Option<OsString>,
    pub path: Option<OsString>,
    /// `TMPDIR`, where bash's `mktemp` creates its files.
    pub tmp_env: Option<OsString>,
    /// `AI_RUNNER`, which `ai-task` exports to `ai-eval`.
    pub ai_runner_env: Option<OsString>,
    /// `AI_WORKTREE`, `AI_MAIN_WORKDIR`, `AI_CONTAINER_PATH`: an isolated
    /// run's worktree, exported to `ai-eval`.
    pub worktree_env: Option<OsString>,
    pub main_workdir_env: Option<OsString>,
    pub container_path_env: Option<OsString>,
}

impl LegacyEnv {
    /// Reads `AI_SCRIPT_DIR`, `HOME`, `TASKS_DIR`, `PATH`, `TMPDIR`,
    /// `AI_RUNNER` and the worktree triple through `get`. An empty
    /// `AI_SCRIPT_DIR` counts as unset; a missing `HOME` is `/`.
    pub fn from_vars(
        get: &dyn Fn(&str) -> Option<OsString>,
        script: &str,
    ) -> Result<LegacyEnv, String> {
        let script_dir = get("AI_SCRIPT_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                format!("ai: legacy:{script} must be run through its shim (AI_SCRIPT_DIR unset)")
            })?;
        Ok(LegacyEnv {
            script_dir,
            home: crate::env::home_or_root(get),
            tasks_env: get("TASKS_DIR"),
            path: get("PATH"),
            tmp_env: get("TMPDIR"),
            ai_runner_env: get("AI_RUNNER"),
            worktree_env: get("AI_WORKTREE"),
            main_workdir_env: get("AI_MAIN_WORKDIR"),
            container_path_env: get("AI_CONTAINER_PATH"),
        })
    }

    pub fn from_process(script: &str) -> Result<LegacyEnv, String> {
        Self::from_vars(&|k| std::env::var_os(k), script)
    }

    /// Config beside the shim, providers beside the shim, the tree from
    /// `TASKS_DIR`, else the config's `tasks_dir`, else `<home>/tasks`.
    pub fn ctx(&self) -> Ctx {
        crate::env::ctx(
            &self.script_dir.join("config"),
            Some(self.script_dir.join("providers")),
            &self.home,
            self.tasks_env.clone(),
            self.path.clone(),
        )
    }

    /// `<home>/.local/bin:<PATH>`: bash `ai-scheduled`'s exported `PATH`
    /// (D6).
    pub fn jobs_path(&self) -> OsString {
        crate::env::jobs_path(&self.home, self.path.as_ref())
    }

    /// [`ctx`](Self::ctx) with `cli_path` set to [`jobs_path`](Self::jobs_path).
    pub fn ctx_for_jobs(&self) -> Ctx {
        Ctx {
            cli_path: Some(self.jobs_path()),
            ..self.ctx()
        }
    }

    /// `$AI_RUNNER` (lossy); `None` when unset or empty, as `${AI_RUNNER:-}`
    /// tests it.
    pub fn ai_runner(&self) -> Option<String> {
        self.ai_runner_env
            .as_ref()
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string_lossy().into_owned())
    }

    /// The worktree `ai-eval` grades in: `None` when `AI_WORKTREE` is unset
    /// or empty (`${AI_WORKTREE:-}`). An unset `AI_MAIN_WORKDIR` or
    /// `AI_CONTAINER_PATH` is empty, which core refuses or ignores as bash
    /// does.
    pub fn worktree_inputs(&self) -> Option<WorktreeInputs> {
        let worktree = self.worktree_env.as_ref().filter(|v| !v.is_empty())?;
        Some(WorktreeInputs {
            worktree: PathBuf::from(worktree),
            main_workdir: PathBuf::from(self.main_workdir_env.clone().unwrap_or_default()),
            container_path: self
                .container_path_env
                .as_ref()
                .map(|v| v.to_string_lossy().into_owned())
                .unwrap_or_default(),
        })
    }

    pub fn default_agents_root(&self) -> PathBuf {
        self.script_dir.join("agents")
    }

    /// `$HOME/bin/<script>` when it is executable, else
    /// `<script_dir>/<script>` (bash's `SELF_BIN`, l.1669).
    pub fn self_bin(&self, script: &str) -> PathBuf {
        let home_bin = self.home.join("bin").join(script);
        if is_executable(&home_bin) {
            home_bin
        } else {
            self.script_dir.join(script)
        }
    }

    /// The grader bash runs: `$HOME/bin/ai-eval`, else
    /// `<script_dir>/ai-eval` (`EVAL_BIN`, l.1007).
    pub fn eval_bin(&self) -> PathBuf {
        self.self_bin("ai-eval")
    }

    /// `<script_dir>/ai-propose` only, as `launch_proposal` looks it up.
    pub fn propose_bin(&self) -> PathBuf {
        self.script_dir.join("ai-propose")
    }

    /// Where `mktemp` puts a file: `$TMPDIR`, else `/tmp` when it is unset
    /// or empty.
    pub fn tmp_dir(&self) -> PathBuf {
        self.tmp_env
            .as_ref()
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
    }

    /// bash's `$TASKS_DIR` once `lib.sh` has set it: the variable verbatim
    /// when set and non-empty, else the tree the config or `HOME` gives.
    /// Not canonicalised: the tmux line hands it on as typed.
    pub fn tasks_dir_as_typed(&self) -> OsString {
        let cfg = Config::load_with_home(&self.script_dir.join("config"), &self.home);
        tasks_dir_from(self.tasks_env.clone(), &cfg, &self.home).into_os_string()
    }
}

/// `path` from the current directory when it is relative, as bash's `[ -f
/// "$arg" ]` reads it; lexical, no link resolved. `core` never reads the
/// cwd, so a typed task argument is made absolute here.
pub fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// bash's `[ -x path ]`: `access(2)` with `X_OK`, so root sees any
/// execute bit, as bash does. `access` checks the real ids where bash
/// checks the effective ones; they differ only under setuid.
pub(crate) fn is_executable(path: &Path) -> bool {
    rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
}

/// `epoch` in the local zone, with the offset in force at that instant.
pub fn local_time(epoch: i64) -> DateTime<FixedOffset> {
    let utc = chrono::DateTime::from_timestamp(epoch, 0).unwrap_or_default();
    utc.with_timezone(&Local).fixed_offset()
}

pub fn now() -> DateTime<FixedOffset> {
    Local::now().fixed_offset()
}
