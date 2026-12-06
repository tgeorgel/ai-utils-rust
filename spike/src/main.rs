use std::process::ExitCode;

// mimalloc handles a server's many small, short-lived allocations across threads faster than the system allocator...
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    // cron/launchd/Tauri start us elsewhere; Laravel reads .env from the cwd.
    if let Some(base) = std::env::var_os("APP_BASE_PATH") {
        let _ = std::env::set_current_dir(base);
    }
    app::configure().run()
}
