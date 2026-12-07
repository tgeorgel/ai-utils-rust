/// Spike only: start a detached Task-4 run (`spike:launch tauri-run --ticks 60`).
pub async fn store() -> laravel::Result<String> {
    let out = std::process::Command::new(std::env::current_exe()?)
        .args(["spike:launch", "tauri-run", "--ticks", "60"])
        .output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
