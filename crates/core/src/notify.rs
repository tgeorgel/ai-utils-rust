//! Desktop notifications.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Sends desktop notifications: bash `notify -u critical ...` and plain
/// `notify ...`.
pub trait Notifier {
    fn critical(&self, title: &str, body: &str);
    fn normal(&self, title: &str, body: &str);
}

/// `notify-send [-u critical] <title> <body>`, only when it is on `PATH`;
/// failures ignored.
pub struct NotifySend;

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn notify_send(args: &[&str]) {
    let Some(bin) = find_on_path("notify-send") else {
        return;
    };
    let _ = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

impl Notifier for NotifySend {
    fn critical(&self, title: &str, body: &str) {
        notify_send(&["-u", "critical", title, body]);
    }
    fn normal(&self, title: &str, body: &str) {
        notify_send(&[title, body]);
    }
}
