//! The process environment. With `legacy/env.rs`, the only place in `app`
//! that reads it: the native layout here, the shim's in `legacy`, and the
//! helpers both share.

mod native;

pub use native::NativeEnv;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ai_core::config::{Config, tasks_dir_from};
use ai_core::ctx::Ctx;
use ai_core::tree::Tree;

/// `HOME` through `get`; a missing or empty one is `/`.
pub(crate) fn home_or_root(get: &dyn Fn(&str) -> Option<OsString>) -> PathBuf {
    get("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The context of a command: the config at `config`, the tree from
/// `TASKS_DIR`, else the config's `tasks_dir`, else `<home>/tasks`.
/// `providers_dir` `None` lets core resolve it (`providers_dir` key, else
/// `~/.config/ai-utils/providers`).
pub(crate) fn ctx(
    config: &Path,
    providers_dir: Option<PathBuf>,
    home: &Path,
    tasks_env: Option<OsString>,
    path: Option<OsString>,
) -> Ctx {
    let cfg = Config::load_with_home(config, home);
    let tree = Tree::new(tasks_dir_from(tasks_env, &cfg, home));
    Ctx {
        tree,
        cfg,
        providers_dir,
        home: home.to_path_buf(),
        cli_path: path,
    }
}

/// `<home>/.local/bin`, then `:<path>` when `path` is set and non-empty:
/// bash `ai-scheduled`'s `export PATH="$HOME/.local/bin:$PATH"`, spelled
/// as core's call `PATH` (D6).
pub(crate) fn jobs_path(home: &Path, path: Option<&OsString>) -> OsString {
    let mut p = home.join(".local/bin").into_os_string();
    if let Some(rest) = path.filter(|r| !r.is_empty()) {
        p.push(":");
        p.push(rest);
    }
    p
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
