//! The one agent call `ai-propose`, `ai-ask` and `ai-history` share: an
//! empty temporary working directory, stdout and stderr captured to two
//! separate files (never merged), no call environment, no preamble extra,
//! and no cooldown marker written whatever the outcome. Each caller applies
//! its own check order to the result.

use crate::providers::{Provider, RunRequest};
use std::io;
use std::time::Duration;

/// What one call left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Oneshot {
    /// `ai_run`'s exit status, verbatim (`124` on timeout).
    pub rc: i32,
    /// `ai_is_auth_failure` on the stdout capture, or on the stderr one.
    pub auth: bool,
    /// `$(ai_json_text …)`: the answer, trailing newlines stripped.
    pub text: String,
    /// `ai_json_text … > file`: the answer's bytes as printed, for a caller
    /// that writes them to a file (`ai-propose`'s raw answer).
    pub raw: Vec<u8>,
}

/// Runs `prompt` on `provider` with `model` and `timeout`, in a fresh empty
/// directory that is removed afterwards. An error means the call could not
/// be set up (a temporary file or directory, or the provider process).
pub fn call(
    provider: &dyn Provider,
    prompt: String,
    model: String,
    timeout: Duration,
) -> io::Result<Oneshot> {
    let workdir = tempfile::tempdir()?;
    let json = tempfile::NamedTempFile::new()?;
    let errf = tempfile::NamedTempFile::new()?;
    let req = RunRequest {
        prompt,
        model,
        workdir: Some(workdir.path().to_path_buf()),
        timeout,
        json_out: json.path().to_path_buf(),
        err_out: errf.path().to_path_buf(),
        env: Vec::new(),
    };
    let rc = provider.run(&req)?;
    let auth = provider.is_auth_failure(json.path()) || provider.is_auth_failure(errf.path());
    let raw = provider.json_text_raw(json.path());
    let text = String::from_utf8_lossy(&raw)
        .trim_end_matches('\n')
        .to_owned();
    Ok(Oneshot {
        rc,
        auth,
        text,
        raw,
    })
}
