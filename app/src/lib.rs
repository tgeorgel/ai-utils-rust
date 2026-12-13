pub mod console;
pub mod legacy;

use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use laravel::Application;
use laravel::config::Env;
use laravel::foundation::ApplicationBuilder;

/// Create `<home>/.config/ai-utils` with mode 0700 when it is absent.
/// An existing directory keeps its mode.
pub fn ensure_config_dir(home: &Path) -> io::Result<PathBuf> {
    let dir = home.join(".config").join("ai-utils");
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    Ok(dir)
}

/// The application: console commands only. No routes, no database, and no
/// `.env`: the environment is the process's own, never a file in the cwd.
pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .replace_env(process_env())
        .with_commands(|commands, _| {
            commands.discover(env!("CARGO_CRATE_NAME"));
        })
}

/// The process's environment alone. The framework's default also reads
/// `./.env`, and these commands run in the caller's directories. Variables
/// that are not UTF-8 are skipped, as the framework skips them.
fn process_env() -> Env {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}
