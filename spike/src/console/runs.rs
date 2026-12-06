use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Stdio;

use laravel::console::{Console, command};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

fn run_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".config/ai-utils-spike/run")
}

/// Start `spike:exec ID` detached (new session, no terminal) and return at once.
#[command("spike:launch")]
async fn launch(id: String, #[arg(long, default_value_t = 3)] ticks: u32, console: &mut Console) -> laravel::Result<u8> {
    let dir = run_dir();
    std::fs::create_dir_all(&dir)?;
    let out = std::fs::File::create(dir.join(format!("{id}.out")))?;
    let err = std::fs::File::create(dir.join(format!("{id}.err")))?;
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.args(["spike:exec", &id, "--ticks", &ticks.to_string()])
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    // SAFETY: setsid is async-signal-safe and touches no Rust state.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    console.line(child.id().to_string());
    Ok(0)
}

/// Run the stand-in agent, log its lines as events, obey `stop` on the socket.
#[command("spike:exec")]
async fn exec(id: String, #[arg(long, default_value_t = 3)] ticks: u32) -> laravel::Result<u8> {
    let dir = run_dir();
    std::fs::create_dir_all(&dir)?;
    let sock = dir.join(format!("{id}.sock"));
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock)?;
    let script = format!(r#"for i in $(seq 1 {ticks}); do echo "{{\"n\":$i}}"; sleep 1; done"#);
    let mut child = tokio::process::Command::new("bash")
        .args(["-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
    let mut events = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(format!("{id}.events.jsonl")))
        .await?;
    let code = loop {
        tokio::select! {
            line = lines.next_line() => match line? {
                Some(l) => { events.write_all(format!("{l}\n").as_bytes()).await?; events.flush().await?; }
                None => break child.wait().await?.code().unwrap_or(1) as u8,
            },
            conn = listener.accept() => {
                let (stream, _) = conn?;
                let mut cmd = String::new();
                BufReader::new(stream).read_line(&mut cmd).await?;
                if cmd.trim() == "stop" {
                    child.kill().await?;
                    events.write_all(b"{\"stopped\":true}\n").await?;
                    break 0;
                }
            }
        }
    };
    let _ = std::fs::remove_file(&sock);
    Ok(code)
}
