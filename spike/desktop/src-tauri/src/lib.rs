use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_notification::NotificationExt;

struct Sidecar(Mutex<Vec<Child>>);

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).unwrap_or(8765)
}

fn wait_for(port: u16, within: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < within {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let base = app.path().resource_dir()?.join("app");
            let exe_dir = std::env::current_exe()?.parent().unwrap().to_path_buf();
            let port = free_port();
            let pty_port = free_port();
            let home = std::env::var("HOME").unwrap_or_default();
            std::fs::create_dir_all(format!("{home}/.config/ai-utils-spike"))?;
            // Every setting comes from here: a bundled .env is not reliable (dropped from the .app).
            let env: Vec<(&str, String)> = vec![
                ("APP_BASE_PATH", base.display().to_string()),
                ("APP_URL", format!("http://127.0.0.1:{port}")),
                ("SERVER_PORT", port.to_string()),
                ("SESSION_DRIVER", "cookie".into()),
                ("DB_CONNECTION", "sqlite".into()),
                ("DATABASE_URL", format!("sqlite://{home}/.config/ai-utils-spike/app.sqlite?mode=rwc")),
                ("BROADCAST_CONNECTION", "reverb".into()),
                ("REVERB_APP_ID", "spike".into()),
                ("REVERB_APP_KEY", "spike-key".into()),
                ("REVERB_APP_SECRET", "spike-secret".into()),
                ("REVERB_HOST", "127.0.0.1".into()),
                ("REVERB_PORT", "8781".into()),
                ("REVERB_SERVER_HOST", "127.0.0.1".into()),
                ("REVERB_SERVER_PORT", "8781".into()),
                ("PTY_PORT", pty_port.to_string()),
            ];
            let spawn = |args: &[&str]| Command::new(exe_dir.join("spike")).args(args).envs(env.clone()).spawn();
            let children = vec![
                spawn(&[])?,
                spawn(&["reverb:start"])?,
                spawn(&["spike:pty", "--port", &pty_port.to_string()])?,
            ];
            app.manage(Sidecar(Mutex::new(children)));
            let ready = wait_for(port, Duration::from_secs(10));
            eprintln!("sidecar on {port}, ready={ready}, base={}", base.display());
            let url = format!("http://127.0.0.1:{port}/chat").parse()?;
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title("ai-utils spike")
                .inner_size(900.0, 700.0)
                .build()?;
            let term_url = format!("http://127.0.0.1:{port}/term").parse()?;
            WebviewWindowBuilder::new(app, "term", WebviewUrl::External(term_url))
                .title("ai-utils spike terminal")
                .inner_size(800.0, 500.0)
                .build()?;
            let sent = app.notification().builder().title("ai-utils spike").body("Server ready").show();
            eprintln!("notification: {sent:?}");
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            for mut child in handle.state::<Sidecar>().0.lock().unwrap().drain(..) {
                let _ = child.kill();
                let _ = child.wait();
            }
            eprintln!("sidecars killed");
        }
    });
}
