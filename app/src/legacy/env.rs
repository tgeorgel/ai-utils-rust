//! The only place in `app` that reads the process environment.

use std::ffi::OsString;
use std::path::PathBuf;

use ai_core::config::{Config, tasks_dir_from};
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
}

impl LegacyEnv {
    /// Reads `AI_SCRIPT_DIR`, `HOME`, `TASKS_DIR` and `PATH` through `get`.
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
}

/// `epoch` in the local zone, with the offset in force at that instant.
pub fn local_time(epoch: i64) -> DateTime<FixedOffset> {
    let utc = chrono::DateTime::from_timestamp(epoch, 0).unwrap_or_default();
    utc.with_timezone(&Local).fixed_offset()
}

pub fn now() -> DateTime<FixedOffset> {
    Local::now().fixed_offset()
}
