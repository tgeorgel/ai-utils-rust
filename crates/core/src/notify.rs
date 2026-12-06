//! Desktop notifications.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Sends critical notifications.
pub trait Notifier {
    fn critical(&self, title: &str, body: &str);
}

/// `notify-send -u critical`, only when it is on `PATH`; failures ignored.
pub struct NotifySend;

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

impl Notifier for NotifySend {
    fn critical(&self, title: &str, body: &str) {
        let Some(bin) = find_on_path("notify-send") else {
            return;
        };
        let _ = Command::new(bin)
            .args(["-u", "critical", title, body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}
