use std::process::ExitCode;

fn main() -> ExitCode {
    if let Some(home) = ai_app::legacy::home_from_process() {
        let _ = ai_app::ensure_config_dir(&home);
    }
    ai_app::configure().run()
}
