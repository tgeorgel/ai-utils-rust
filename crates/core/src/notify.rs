//! Desktop notifications.

use std::ffi::{OsStr, OsString};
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

/// [`NotifySend`] with `notify-send` looked up on `path` instead of the
/// process `PATH`: `ai-scheduled`'s, which its `export PATH=` prefixes.
pub struct NotifySendOn {
    pub path: OsString,
}

fn find_on_path(name: &str, path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path).map(|d| d.join(name)).find(|p| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// `notify-send args`, looked up on `path` (`None`: the process `PATH`),
/// which a given `path` also becomes in its environment, as bash's export.
fn notify_send(path: Option<&OsStr>, args: &[&str]) {
    // Only `NotifySend` (`None`) reads the process `PATH`.
    let Some(lookup) = path
        .map(OsStr::to_os_string)
        .or_else(|| std::env::var_os("PATH"))
    else {
        return;
    };
    let Some(bin) = find_on_path("notify-send", &lookup) else {
        return;
    };
    let mut cmd = Command::new(bin);
    if let Some(p) = path {
        cmd.env("PATH", p);
    }
    let _ = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

impl Notifier for NotifySend {
    fn critical(&self, title: &str, body: &str) {
        notify_send(None, &["-u", "critical", title, body]);
    }
    fn normal(&self, title: &str, body: &str) {
        notify_send(None, &[title, body]);
    }
}

impl Notifier for NotifySendOn {
    fn critical(&self, title: &str, body: &str) {
        notify_send(Some(&self.path), &["-u", "critical", title, body]);
    }
    fn normal(&self, title: &str, body: &str) {
        notify_send(Some(&self.path), &[title, body]);
    }
}
