//! A provider implemented by a bash file defining the six contract
//! functions. Each call sources the file in a fresh `bash` and runs one
//! function, with every config key exported as an environment variable
//! (bash `load_config` makes them shell variables of the caller), and for
//! `ai_run` the request's `env` on top.

use super::{CONTRACT_FUNCTIONS, LoadError, Provider, RunRequest};
use crate::config::Config;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[derive(Debug, Clone)]
pub struct ShellProvider {
    name: String,
    file: PathBuf,
    env: Vec<(String, String)>,
}

/// `$(...)`: trailing newlines removed.
fn captured(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout)
        .trim_end_matches('\n')
        .to_owned()
}

impl ShellProvider {
    /// Sources `file` once and checks the six functions exist, like bash
    /// `load_provider`.
    pub fn load(name: String, file: PathBuf, cfg: &Config) -> Result<Self, LoadError> {
        let p = ShellProvider {
            name,
            file,
            env: cfg
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        };
        let check = format!(
            r#"source "$1" >/dev/null || exit 3; for fn in {}; do declare -F "$fn" >/dev/null || {{ printf '%s' "$fn"; exit 4; }}; done"#,
            CONTRACT_FUNCTIONS.join(" ")
        );
        let out = p
            .command_raw(&check, &[])
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()
            .map_err(|_| LoadError::SourceFailed {
                runner: p.name.clone(),
                file: p.file.clone(),
            })?;
        match out.status.code() {
            Some(0) => Ok(p),
            Some(4) => {
                let missing = String::from_utf8_lossy(&out.stdout);
                let function = CONTRACT_FUNCTIONS
                    .into_iter()
                    .find(|f| *f == missing)
                    .unwrap_or("ai_run");
                Err(LoadError::MissingFunction {
                    runner: p.name,
                    function,
                })
            }
            _ => Err(LoadError::SourceFailed {
                runner: p.name,
                file: p.file,
            }),
        }
    }

    fn command_raw(&self, script: &str, args: &[&std::ffi::OsStr]) -> Command {
        let mut cmd = Command::new("bash");
        cmd.arg("-c")
            .arg(script)
            .arg("_")
            .arg(&self.file)
            .args(args);
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        cmd
    }

    /// `source <file>; <function> <args…>`.
    fn call(&self, function: &str, args: &[&std::ffi::OsStr]) -> Command {
        let mut all: Vec<&std::ffi::OsStr> = vec![function.as_ref()];
        all.extend_from_slice(args);
        let mut cmd = self.command_raw(r#"source "$1"; shift; "$@""#, &all);
        cmd.stdin(Stdio::null());
        cmd
    }

    fn output(&self, function: &str, args: &[&std::ffi::OsStr]) -> Option<Output> {
        self.call(function, args)
            .stderr(Stdio::inherit())
            .output()
            .ok()
    }
}

impl Provider for ShellProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn run(&self, req: &RunRequest) -> io::Result<i32> {
        let timeout = req.timeout.as_secs().to_string();
        let workdir = req.workdir.as_deref().unwrap_or(Path::new(""));
        let args: [&std::ffi::OsStr; 6] = [
            req.prompt.as_ref(),
            req.model.as_ref(),
            workdir.as_os_str(),
            timeout.as_ref(),
            req.json_out.as_os_str(),
            req.err_out.as_os_str(),
        ];
        let status = self
            .call("ai_run", &args)
            .envs(req.env.iter().map(|(k, v)| (k, v)))
            .status()?;
        Ok(exit_code(status))
    }

    fn json_text(&self, capture: &Path) -> String {
        self.output("ai_json_text", &[capture.as_os_str()])
            .map(|o| captured(&o))
            .unwrap_or_default()
    }

    fn json_text_raw(&self, capture: &Path) -> Vec<u8> {
        self.output("ai_json_text", &[capture.as_os_str()])
            .map(|o| o.stdout)
            .unwrap_or_default()
    }

    fn usage_table(&self, capture: &Path) -> String {
        let Ok(out) = tempfile::NamedTempFile::new() else {
            return String::new();
        };
        let _ = self.output(
            "ai_usage_table",
            &[capture.as_os_str(), out.path().as_os_str()],
        );
        std::fs::read(out.path())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    }

    fn is_auth_failure(&self, capture: &Path) -> bool {
        self.call("ai_is_auth_failure", &[capture.as_os_str()])
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn model_alias(&self, raw: &str) -> String {
        self.output("ai_model_alias", &[raw.as_ref()])
            .map(|o| captured(&o))
            .unwrap_or_default()
    }

    fn preamble_extra(&self, task_file: &Path) -> String {
        self.output("ai_preamble_extra", &[task_file.as_os_str()])
            .map(|o| captured(&o))
            .unwrap_or_default()
    }
}

/// The status bash would report: the exit code, or 128 + signal.
fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    status.code().unwrap_or(-1)
}
