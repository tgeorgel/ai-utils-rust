pub mod console;
pub mod env;
pub mod legacy;
pub mod run;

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

/// The application: console commands only. No routes, no database, no
/// `.env`, and an empty framework env: the caller's shell (`APP_*`, `LOG_*`,
/// `CACHE_*`, …) must not change a command's status or output, as bash's
/// scripts ignore those variables. Commands read what they need through
/// `env` and `legacy`.
pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .replace_env(Env::default())
        .with_commands(|commands, _| {
            commands.discover(env!("CARGO_CRATE_NAME"));
        })
}
