//! A scratch layout for the `legacy:*` commands, shared by the shim tests:
//! the shim's directory `app/` (scripts, `config`, `providers/`), `home/`,
//! `tasks/`, and `stub/` holding a stub `tmux` (and any other stub tool).
//! Every command it builds has the scratch `HOME` and `TASKS_DIR`, and the
//! stub `tmux` first on `PATH`: no test starts a tmux server.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

/// `AIU_BASHREF=1`: the differentials against the bash reference run.
pub fn bashref() -> bool {
    std::env::var("AIU_BASHREF").is_ok_and(|v| v == "1")
}

/// The repository's `reference/ai-utils` (read only: copy out of it).
pub fn reference() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../reference/ai-utils")
}

/// The committed `shims/<script>`.
pub fn shim_text(script: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../shims")
        .join(script);
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The six contract functions, each a no-op (`test_task_picker.py`).
pub fn noop_provider() -> String {
    [
        "ai_run",
        "ai_json_text",
        "ai_usage_table",
        "ai_is_auth_failure",
        "ai_model_alias",
        "ai_preamble_extra",
    ]
    .iter()
    .map(|f| format!("{f}() {{ :; }}\n"))
    .collect()
}

/// `test_task_picker.py`'s tmux, recording every call: `has-session` is
/// true only for `$ACTIVE_SESSION` (compared with its `-t` argument as
/// given, `=` included). Each call appends its argv to `$TMUX_CAPTURE`,
/// one word per line, then a `--` line.
pub const TMUX: &str = r#"#!/bin/bash
printf '%s\n' "$@" -- >> "$TMUX_CAPTURE"
if [ "$1" = has-session ]; then
    [ "$3" = "${ACTIVE_SESSION:-}" ]
fi
"#;

pub struct Scratch {
    pub dir: tempfile::TempDir,
}

impl Scratch {
    /// The layout with `config`, the stub `tmux`, and `scripts` installed
    /// in `app/` as their committed shims.
    pub fn new(scripts: &[&str], config: &str) -> Scratch {
        let s = Scratch::bare(config);
        for script in scripts {
            s.exe(&format!("app/{script}"), &shim_text(script));
        }
        s
    }

    /// The layout with `config` and the stub `tmux`; `app/` holds no script.
    pub fn bare(config: &str) -> Scratch {
        let s = Scratch {
            dir: tempfile::Builder::new()
                .prefix("aiu-scratch-")
                .tempdir()
                .unwrap(),
        };
        for d in ["app/providers", "home", "tasks", "stub"] {
            fs::create_dir_all(s.path(d)).unwrap();
        }
        s.put("app/config", config);
        s.exe("stub/tmux", TMUX);
        s
    }

    /// Bash's `scripts` and `lib.sh`, copied from the reference into `app/`.
    pub fn install_bash(&self, scripts: &[&str]) {
        for name in scripts.iter().copied().chain(["lib.sh"]) {
            let dest = self.path(&format!("app/{name}"));
            fs::copy(reference().join(name), &dest).unwrap();
            fs::set_permissions(&dest, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    /// `AI_SCRIPT_DIR` as the shim sets it: `app/`, realpath'd.
    pub fn script_dir(&self) -> PathBuf {
        fs::canonicalize(self.path("app")).unwrap()
    }

    pub fn tasks(&self) -> PathBuf {
        self.path("tasks")
    }

    pub fn put(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    pub fn exe(&self, rel: &str, text: &str) {
        self.put(rel, text);
        fs::set_permissions(self.path(rel), fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// What the stub `tmux` recorded, or `""`.
    pub fn tmux_capture(&self) -> String {
        fs::read_to_string(self.path("tmux.txt")).unwrap_or_default()
    }

    /// `script` with the scratch environment: `HOME`, `TASKS_DIR`, `TZ`,
    /// `TMUX_CAPTURE`, and `PATH` with `stub/`, then the built `ai`, first.
    /// The cwd is the scratch home.
    pub fn command(&self, script: &Path, args: &[&str]) -> Command {
        let bin = Path::new(env!("CARGO_BIN_EXE_ai")).parent().unwrap();
        let mut path = self.path("stub").into_os_string();
        path.push(":");
        path.push(bin);
        if let Some(p) = std::env::var_os("PATH") {
            path.push(":");
            path.push(p);
        }
        let mut cmd = Command::new(script);
        cmd.args(args)
            .env_clear()
            .env("HOME", self.path("home"))
            .env("TASKS_DIR", self.tasks())
            .env("TZ", "UTC")
            .env("TMUX_CAPTURE", self.path("tmux.txt"))
            .env("PATH", path)
            .current_dir(self.path("home"))
            .stdin(Stdio::null());
        cmd
    }

    /// `app/<script> args`.
    pub fn script(&self, script: &str, args: &[&str]) -> Command {
        self.command(&self.path(&format!("app/{script}")), args)
    }
}

const ETXTBSY: i32 = 26;

/// `cmd.output()`, retried on ETXTBSY (a parallel test may hold a freshly
/// written script open across its fork).
pub fn output(cmd: &mut Command) -> Output {
    for _ in 0..50 {
        match cmd.output() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            r => return r.expect("run"),
        }
    }
    panic!("ETXTBSY 50 times");
}

pub fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Every entry under `root`, relative, sorted: a directory as `d <path>`,
/// a file as `f <path>` then its contents.
pub fn listing(root: &Path) -> String {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else {
            return;
        };
        for entry in rd {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().display().to_string();
            if path.is_dir() && !path.is_symlink() {
                out.push(format!("d {rel}\n"));
                walk(root, &path, out);
            } else {
                let body = fs::read(&path).unwrap_or_default();
                out.push(format!("f {rel}\n{}", String::from_utf8_lossy(&body)));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out.concat()
}
