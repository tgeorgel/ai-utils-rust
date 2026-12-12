//! A provider implemented by a bash file defining the six contract
//! functions. Each call runs one function in a fresh `bash` that first
//! sources the config, then the provider file, as bash's scripts do
//! (`load_config`, then `load_provider`).
//!
//! - **Config keys are shell variables, not exported.** They travel as
//!   `key='value'` lines (`'` written `'\''`) in a temp file the wrapper
//!   sources, so a provider function sees `$default_runner` and the
//!   programs it runs do not.
//! - **The prompt travels in a file**, read back with
//!   `prompt=$(cat "$f"; printf x); prompt=${prompt%x}` (trailing newlines
//!   kept), then passed as `ai_run`'s first argument. An argument or an
//!   environment variable would hit Linux's 128 KiB per-string limit, and
//!   stdin belongs to the CLI.
//! - Both files are mode 0600 inside a `tempfile::tempdir()`, removed when
//!   the call returns.
//! - **The provider's own stderr is the process stderr**, as in bash (the
//!   CLI's goes to the err capture, by the provider's own redirection).
//! - `ai_run` additionally gets the request's `env` as environment
//!   variables (what bash had exported when it called `ai_run`). A config
//!   key of the same name is left out of that call's config file: in bash,
//!   `load_config` runs first and the later `export` wins.
//! - **An optional seventh function**, `ai_usage_limit FILE` (not in
//!   [`CONTRACT_FUNCTIONS`]): exit 0 means a usage limit, its stdout the
//!   reset epoch or nothing. It is looked for once, at load; a file without
//!   it never reports a limit. It is asked about the stdout capture, then
//!   the stderr one.

use super::limit::{UsageLimit, effective_reset};
use super::{CONTRACT_FUNCTIONS, LoadError, Provider, RunRequest};
use crate::config::Config;
use chrono::{DateTime, FixedOffset};
use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The optional function a shell provider may define.
pub const LIMIT_FUNCTION: &str = "ai_usage_limit";

#[derive(Debug, Clone)]
pub struct ShellProvider {
    name: String,
    file: PathBuf,
    config: Vec<(String, String)>,
    /// The file defines [`LIMIT_FUNCTION`].
    has_limit: bool,
}

/// `$(...)`: NUL bytes dropped, trailing newlines removed.
fn captured(out: &Output) -> String {
    let bytes: Vec<u8> = out.stdout.iter().copied().filter(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes)
        .trim_end_matches('\n')
        .to_owned()
}

/// `'value'`, each `'` written `'\''`.
fn single_quoted(v: &str) -> String {
    format!("'{}'", v.replace('\'', r"'\''"))
}

/// Writes `bytes` to a new file `path`, mode 0600.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(bytes)
}

/// One call's temp directory: the config file, and the prompt file for
/// `ai_run`. Both go with the directory when it is dropped.
struct Scratch {
    dir: tempfile::TempDir,
}

impl Scratch {
    fn config(&self) -> PathBuf {
        self.dir.path().join("config")
    }
    fn prompt(&self) -> PathBuf {
        self.dir.path().join("prompt")
    }
}

impl ShellProvider {
    /// Sources `file` once and checks the six functions exist, like bash
    /// `load_provider`.
    pub fn load(name: String, file: PathBuf, cfg: &Config) -> Result<Self, LoadError> {
        let mut p = ShellProvider {
            name,
            file,
            config: cfg
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            has_limit: false,
        };
        let failed = || LoadError::SourceFailed {
            runner: p.name.clone(),
            file: p.file.clone(),
        };
        let check = format!(
            r#"source "$1"; source "$2" >/dev/null || exit 3; for fn in {}; do declare -F "$fn" >/dev/null || {{ printf '%s' "$fn"; exit 4; }}; done; if declare -F {LIMIT_FUNCTION} >/dev/null; then printf L; fi"#,
            CONTRACT_FUNCTIONS.join(" ")
        );
        let scratch = p.scratch(&[]).map_err(|_| failed())?;
        let out = p
            .command_raw(&scratch, &check, &[])
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()
            .map_err(|_| failed())?;
        drop(scratch);
        match out.status.code() {
            Some(0) => {
                p.has_limit = out.stdout == b"L";
                Ok(p)
            }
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

    /// A fresh temp directory holding the config file, without the keys
    /// named in `skip`.
    fn scratch(&self, skip: &[(String, String)]) -> io::Result<Scratch> {
        let s = Scratch {
            dir: tempfile::tempdir()?,
        };
        let text: String = self
            .config
            .iter()
            .filter(|(k, _)| !skip.iter().any(|(e, _)| e == k))
            .map(|(k, v)| format!("{k}={}\n", single_quoted(v)))
            .collect();
        write_private(&s.config(), text.as_bytes())?;
        Ok(s)
    }

    /// `bash -c <script> _ <config file> <provider file> <args…>`.
    fn command_raw(&self, scratch: &Scratch, script: &str, args: &[&OsStr]) -> Command {
        let mut cmd = Command::new("bash");
        cmd.arg("-c")
            .arg(script)
            .arg("_")
            .arg(scratch.config())
            .arg(&self.file)
            .args(args);
        cmd
    }

    /// `source <config>; source <file>; <function> <args…>`.
    fn call(&self, scratch: &Scratch, function: &str, args: &[&OsStr]) -> Command {
        let mut all: Vec<&OsStr> = vec![function.as_ref()];
        all.extend_from_slice(args);
        let mut cmd = self.command_raw(scratch, r#"source "$1"; source "$2"; shift 2; "$@""#, &all);
        cmd.stdin(Stdio::null());
        cmd
    }

    fn output(&self, function: &str, args: &[&OsStr]) -> Option<Output> {
        let scratch = self.scratch(&[]).ok()?;
        self.call(&scratch, function, args)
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
        // A request variable wins over a config key of the same name.
        let scratch = self.scratch(&req.env)?;
        write_private(&scratch.prompt(), req.prompt.as_bytes())?;
        let timeout = req.timeout.as_secs().to_string();
        let workdir = req.workdir.as_deref().unwrap_or(Path::new(""));
        let prompt_file = scratch.prompt();
        let args: [&OsStr; 6] = [
            prompt_file.as_os_str(),
            req.model.as_ref(),
            workdir.as_os_str(),
            timeout.as_ref(),
            req.json_out.as_os_str(),
            req.err_out.as_os_str(),
        ];
        let status = self
            .command_raw(
                &scratch,
                r#"source "$1"; source "$2"; prompt=$(cat "$3"; printf x); prompt=${prompt%x}; shift 3; ai_run "$prompt" "$@""#,
                &args,
            )
            .stdin(Stdio::null())
            .envs(req.env.iter().map(|(k, v)| (k, v)))
            .status()?;
        drop(scratch);
        Ok(super::cli::exit_code(status))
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
        let Ok(scratch) = self.scratch(&[]) else {
            return false;
        };
        self.call(&scratch, "ai_is_auth_failure", &[capture.as_os_str()])
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// `ai_usage_limit` on the stdout capture, then the stderr one; the
    /// first exit 0 is the limit, its stdout (trailing newlines removed)
    /// the reset epoch. Nothing, or not a number: no reset time.
    fn usage_limit(
        &self,
        json: &Path,
        err: &Path,
        now: SystemTime,
        _local: &dyn Fn(i64) -> DateTime<FixedOffset>,
    ) -> Option<UsageLimit> {
        if !self.has_limit {
            return None;
        }
        let out = [json, err].into_iter().find_map(|f| {
            self.output(LIMIT_FUNCTION, &[f.as_os_str()])
                .filter(|o| o.status.success())
        })?;
        let reset = captured(&out)
            .trim()
            .parse::<u64>()
            .ok()
            .map(|e| UNIX_EPOCH + Duration::from_secs(e));
        Some(UsageLimit {
            reset: effective_reset(reset, now),
        })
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
