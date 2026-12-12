//! The provider abstraction: the six-function contract of the bash tool
//! (`reference/ai-utils/providers/CONTRACT.md`) as a trait.
//!
//! This is the only module tree allowed to name a vendor.

pub mod claude;
pub mod cli;
pub mod codex;
pub mod grep;
pub mod grok;
/// The jq subset the compiled providers read captures with. Public only so
/// `tests/jq_diff.rs` can reach it.
#[doc(hidden)]
pub mod jq;
pub mod limit;
pub(crate) mod programs;
pub mod shell;
pub mod stub;

use crate::config::Config;
use chrono::{DateTime, FixedOffset};
use limit::UsageLimit;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// One headless agent call (`ai_run PROMPT MODEL_ID WORKDIR TIMEOUT_SEC JSON_OUT ERR_OUT`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRequest {
    pub prompt: String,
    /// Empty means the provider's default model.
    pub model: String,
    /// `None` means "do not set one" (passed to a shell provider as `""`).
    pub workdir: Option<PathBuf>,
    pub timeout: Duration,
    /// Raw stdout of the CLI. Never merged with `err_out`.
    pub json_out: PathBuf,
    /// Raw stderr of the CLI.
    pub err_out: PathBuf,
    /// Environment variables the call gets on top of the provider's own:
    /// what bash had exported when it called `ai_run` (an isolated run's
    /// `AI_WORKTREE` triple, the grader's `AI_RUNNER`). Empty for a shared
    /// project's work call.
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    pub streaming: bool,
    pub resume: bool,
    pub input: bool,
}

pub trait Provider: Send + Sync {
    fn name(&self) -> &str;
    /// The CLI's exit status verbatim, including `124` on timeout.
    fn run(&self, req: &RunRequest) -> io::Result<i32>;
    /// The response text; empty is normal. Trailing newlines are stripped,
    /// as bash's `$(ai_json_text …)` strips them.
    fn json_text(&self, capture: &Path) -> String;
    /// `ai_json_text` printed as it is, not inside `$(...)`: the bytes bash
    /// appends to the report of an auth failure. The default is the text
    /// plus one newline, nothing when the text is empty; every compiled
    /// provider overrides it with jq's output as it is.
    fn json_text_raw(&self, capture: &Path) -> Vec<u8> {
        let text = self.json_text(capture);
        if text.is_empty() {
            Vec::new()
        } else {
            format!("{text}\n").into_bytes()
        }
    }
    /// A `## Token Usage` fragment.
    fn usage_table(&self, capture: &Path) -> String;
    fn is_auth_failure(&self, capture: &Path) -> bool;
    /// Whether a call that ended with `status` and wrote `json` completed:
    /// only a call that did not can be at its usage limit
    /// ([`limit::call_limit`]). Default: status 0 and a non-empty
    /// [`Provider::json_text`]. A provider whose CLI reports an error in
    /// its JSON at status 0 overrides it.
    fn completed(&self, status: i32, json: &Path) -> bool {
        status == 0 && !self.json_text(json).is_empty()
    }
    /// A usage limit the CLI reported in `json` (stdout) or `err` (stderr),
    /// read from a CLI-level error only, never from agent prose in a
    /// completed result. The reset is [`limit::parse_reset`]'s, against
    /// `now` and `local`. Call sites ask through [`limit::call_limit`],
    /// which asks only for a call that did not complete, after
    /// `is_auth_failure` (an auth hit wins). The default (a provider that
    /// cannot tell): `None`.
    fn usage_limit(
        &self,
        json: &Path,
        err: &Path,
        now: SystemTime,
        local: &dyn Fn(i64) -> DateTime<FixedOffset>,
    ) -> Option<UsageLimit> {
        let _ = (json, err, now, local);
        None
    }
    fn model_alias(&self, raw: &str) -> String;
    /// Appended to the shared preamble; the task file is read only.
    fn preamble_extra(&self, task_file: &Path) -> String;
    fn capabilities(&self) -> Caps {
        Caps {
            streaming: false,
            resume: false,
            input: false,
        }
    }
}

/// Why a runner cannot be used. Messages are bash `load_provider`'s.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("load_provider: no runner given")]
    Empty,
    #[error("load_provider: invalid runner name '{0}' (expected [a-z0-9_-]+)")]
    InvalidName(String),
    #[error(
        "load_provider: unknown runner '{runner}' (no providers/{runner}.sh under {})",
        base.display()
    )]
    Unknown { runner: String, base: PathBuf },
    #[error(
        "load_provider: provider '{runner}' does not define {function} (broken provider, refusing to run)"
    )]
    MissingFunction {
        runner: String,
        function: &'static str,
    },
    #[error("load_provider: failed to source provider for runner '{runner}' ({})", file.display())]
    SourceFailed { runner: String, file: PathBuf },
}

/// The legacy project-file heading naming an instruction file, read by
/// `project::project_instructions` after `## Instructions`. Project metadata,
/// not a provider selection; it lives here because it carries a vendor name.
pub const LEGACY_INSTRUCTIONS_HEADING: &str = "CLAUDE.md";

/// The six functions a shell provider must define, in bash's check order.
pub const CONTRACT_FUNCTIONS: [&str; 6] = [
    "ai_run",
    "ai_json_text",
    "ai_usage_table",
    "ai_is_auth_failure",
    "ai_model_alias",
    "ai_preamble_extra",
];

/// Resolves a runner name to a provider. The name is normalised like bash
/// (whitespace removed, lowercased) and must be `[a-z0-9_-]+`. Resolution:
/// a compiled provider of that name (`claude`, `grok`, `codex`, whatever
/// the providers directory holds), which looks its CLI up on `cli_path`
/// (`None`: the process `PATH`); else `<providers_dir>/<name>.sh`, where
/// the directory is the argument, else the `providers_dir` config key, else
/// `~/.config/ai-utils/providers`. Never falls back to another runner.
pub fn load_provider(
    name: &str,
    providers_dir: Option<&Path>,
    cfg: &Config,
    cli_path: Option<&OsStr>,
) -> Result<Box<dyn Provider>, LoadError> {
    let runner: String = name
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if runner.is_empty() {
        return Err(LoadError::Empty);
    }
    let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-';
    if !runner.chars().all(valid) {
        return Err(LoadError::InvalidName(runner));
    }
    let cli = || cli_path.map(OsStr::to_os_string);
    match runner.as_str() {
        "claude" => return Ok(Box::new(claude::Claude::new(cli()))),
        "grok" => return Ok(Box::new(grok::Grok::new(cli()))),
        "codex" => return Ok(Box::new(codex::Codex::new(cli()))),
        _ => {}
    }
    let dir = match providers_dir {
        Some(d) => d.to_path_buf(),
        None => match cfg.get("providers_dir").filter(|v| !v.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".config/ai-utils/providers"),
        },
    };
    let file = dir.join(format!("{runner}.sh"));
    if !file.is_file() {
        // bash prints `$base`, the parent of the providers directory.
        let base = dir.parent().map(Path::to_path_buf).unwrap_or_default();
        return Err(LoadError::Unknown { runner, base });
    }
    Ok(Box::new(shell::ShellProvider::load(runner, file, cfg)?))
}
