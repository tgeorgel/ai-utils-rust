use laravel::console::{Console, command};

/// Exit with CODE, printing --out on stdout and a status line on stderr.
#[command("probe:exit")]
async fn probe_exit(code: u8, #[arg(long)] out: Option<String>, console: &mut Console) -> u8 {
    if let Some(out) = out {
        console.line(out);
    }
    console.info(format!("probe exiting with {code}"));
    code
}

/// Same as probe:exit, under a dashed name (shim strategy check).
#[command("ai-task")]
async fn ai_task(console: &mut Console) -> u8 {
    console.line("dashed");
    0
}

/// Legacy ai-history flags, declared with clap (global -n/-v/-q clash check).
#[command("legacy:ai-history")]
async fn legacy_history(
    #[arg(long)] runner: Option<String>,
    console: &mut Console,
) -> u8 {
    console.line(format!("runner={runner:?}"));
    0
}

/// Raw passthrough: every argument after the name, untouched.
#[command("legacy:raw")]
async fn legacy_raw(
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)] args: Vec<String>,
    console: &mut Console,
) -> u8 {
    console.line(format!("{args:?}"));
    0
}

/// Write rows to SQLite inside a transaction-free loop (lock contention check).
#[command("probe:db")]
async fn probe_db(#[arg(long, default_value_t = 20)] rows: u32) -> laravel::Result<()> {
    use laravel::db;
    let pid = std::process::id().to_string();
    for i in 0..rows {
        let key = format!("probe-{pid}-{i}");
        db::query!("INSERT INTO cache (key, value, expiration) VALUES ({key}, {pid}, 0)")
            .insert()
            .await?;
    }
    Ok(())
}
