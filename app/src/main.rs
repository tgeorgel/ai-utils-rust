use std::process::ExitCode;

fn main() -> ExitCode {
    if let Some(home) = ai_app::env::home_from_process() {
        let _ = ai_app::ensure_config_dir(&home);
    }
    ai_app::configure().run()
}
