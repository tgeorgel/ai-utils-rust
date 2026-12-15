//! What a native command (`agent:*`, `task:*`) reads: the layout under
//! `~/.config/ai-utils`, not a shim's directory.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use ai_core::config::{Config, config_path_from};
use ai_core::ctx::Ctx;

use crate::legacy::is_executable;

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
            home: super::home_or_root(get),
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
        super::ctx(
            &config_path_from(self.config_env.clone(), &self.home),
            None,
            &self.home,
            self.tasks_env.clone(),
            self.path.clone(),
        )
    }

    /// `<home>/.local/bin:<PATH>`: where `jobs:run` looks `notify-send` up
    /// (D6), the `PATH` core gives its calls.
    pub fn jobs_path(&self) -> OsString {
        ai_core::scheduled::jobs_path(&self.home, self.path.as_deref())
    }

    /// `~/.config/ai-utils/agents`: the agents root when `agents_root` is
    /// unset.
    pub fn default_agents_root(&self) -> PathBuf {
        self.home.join(".config/ai-utils/agents")
    }

    /// D7: a relative `agents_root` from the config, refused by the
    /// native `agent:*` commands (the binary does not depend on its cwd).
    /// The text to print, with status 1; `None` when the key is unset,
    /// empty or absolute.
    pub fn agents_root_error(&self) -> Option<String> {
        let cfg = Config::load_with_home(
            &config_path_from(self.config_env.clone(), &self.home),
            &self.home,
        );
        let root = cfg.get("agents_root").filter(|v| !v.is_empty())?;
        (!Path::new(root).is_absolute())
            .then(|| format!("agents_root must be an absolute path: {root}"))
    }

    /// The running `ai` binary: what a native sweep starts `task:exec` with.
    pub fn exe(&self) -> io::Result<PathBuf> {
        std::env::current_exe()
    }

    /// An executable file `name` in a directory of `PATH`.
    pub fn on_path(&self, name: &str) -> bool {
        self.path.as_ref().is_some_and(|path| {
            std::env::split_paths(path).any(|dir| {
                let p = dir.join(name);
                p.is_file() && is_executable(&p)
            })
        })
    }
}
