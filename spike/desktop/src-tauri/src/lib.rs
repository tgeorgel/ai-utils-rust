use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_notification::NotificationExt;

struct Sidecar(Mutex<Option<Child>>);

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
            let child = Command::new(exe_dir.join("spike"))
                .env("APP_BASE_PATH", &base)
                .env("SERVER_PORT", port.to_string())
                .env("APP_URL", format!("http://127.0.0.1:{port}"))
                .spawn()?;
            app.manage(Sidecar(Mutex::new(Some(child))));
            let ready = wait_for(port, Duration::from_secs(10));
            eprintln!("sidecar on {port}, ready={ready}, base={}", base.display());
            let url = format!("http://127.0.0.1:{port}/chat").parse()?;
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title("ai-utils spike")
                .inner_size(900.0, 700.0)
                .build()?;
            let sent = app.notification().builder().title("ai-utils spike").body("Server ready").show();
            eprintln!("notification: {sent:?}");
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            if let Some(mut child) = handle.state::<Sidecar>().0.lock().unwrap().take() {
                let _ = child.kill();
                let _ = child.wait();
                eprintln!("sidecar killed");
            }
        }
    });
}
