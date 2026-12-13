//! The only place in `app` that reads the process environment.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ai_core::config::{Config, config_path_from, tasks_dir_from};
use ai_core::ctx::Ctx;
use ai_core::tree::Tree;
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
}

impl LegacyEnv {
    /// Reads `AI_SCRIPT_DIR`, `HOME`, `TASKS_DIR`, `PATH` and `TMPDIR` through `get`.
    /// An empty `AI_SCRIPT_DIR` counts as unset; a missing `HOME` is `/`.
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
        let home = get("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Ok(LegacyEnv {
            script_dir,
            home,
            tasks_env: get("TASKS_DIR"),
            path: get("PATH"),
            tmp_env: get("TMPDIR"),
        })
    }

    pub fn from_process(script: &str) -> Result<LegacyEnv, String> {
        Self::from_vars(&|k| std::env::var_os(k), script)
    }

    /// Config beside the shim, providers beside the shim, the tree from
    /// `TASKS_DIR`, else the config's `tasks_dir`, else `<home>/tasks`.
    pub fn ctx(&self) -> Ctx {
        let cfg = Config::load_with_home(&self.script_dir.join("config"), &self.home);
        let tree = Tree::new(tasks_dir_from(self.tasks_env.clone(), &cfg, &self.home));
        Ctx {
            tree,
            cfg,
            providers_dir: Some(self.script_dir.join("providers")),
            home: self.home.clone(),
            cli_path: self.path.clone(),
        }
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

/// What a native command (`agent:ask`, …) reads: the layout under
/// `~/.config/ai-utils`, not a shim's directory.
#[derive(Debug, Clone)]
pub struct NativeEnv {
    pub home: PathBuf,
    /// `AI_UTILS_CONFIG`: the config file in place of the default.
    pub config_env: Option<OsString>,
    pub tasks_env: Option<OsString>,
    pub path: Option<OsString>,
}

impl NativeEnv {
    /// Reads `HOME`, `AI_UTILS_CONFIG`, `TASKS_DIR` and `PATH` through
    /// `get`. A missing `HOME` is `/`.
    pub fn from_vars(get: &dyn Fn(&str) -> Option<OsString>) -> NativeEnv {
        NativeEnv {
            home: get("HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/")),
            config_env: get("AI_UTILS_CONFIG"),
            tasks_env: get("TASKS_DIR"),
            path: get("PATH"),
        }
    }

    pub fn from_process() -> NativeEnv {
        Self::from_vars(&|k| std::env::var_os(k))
    }

    /// `$AI_UTILS_CONFIG`, else `~/.config/ai-utils/config`; the providers
    /// as core resolves them (`providers_dir` key, else
    /// `~/.config/ai-utils/providers`); the tree as for the legacy layout.
    pub fn ctx(&self) -> Ctx {
        let cfg = Config::load_with_home(
            &config_path_from(self.config_env.clone(), &self.home),
            &self.home,
        );
        let tree = Tree::new(tasks_dir_from(self.tasks_env.clone(), &cfg, &self.home));
        Ctx {
            tree,
            cfg,
            providers_dir: None,
            home: self.home.clone(),
            cli_path: self.path.clone(),
        }
    }

    /// `~/.config/ai-utils/agents`: the agents root when `agents_root` is
    /// unset.
    pub fn default_agents_root(&self) -> PathBuf {
        self.home.join(".config/ai-utils/agents")
    }
}

/// `HOME` when it is an absolute path, else `None`: the home under which
/// boot may create `~/.config/ai-utils`. An empty or relative `HOME` would
/// put it in the caller's cwd.
pub fn home_from_vars(get: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    get("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
}

pub fn home_from_process() -> Option<PathBuf> {
    home_from_vars(&|k| std::env::var_os(k))
}

/// `epoch` in the local zone, with the offset in force at that instant.
pub fn local_time(epoch: i64) -> DateTime<FixedOffset> {
    let utc = chrono::DateTime::from_timestamp(epoch, 0).unwrap_or_default();
    utc.with_timezone(&Local).fixed_offset()
}

pub fn now() -> DateTime<FixedOffset> {
    Local::now().fixed_offset()
}
