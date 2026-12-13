use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    if let Some(home) = std::env::var_os("HOME") {
        let _ = ai_app::ensure_config_dir(Path::new(&home));
    }
    ai_app::configure().run()
}
