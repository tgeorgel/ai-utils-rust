//! The `claude` runner, compiled: `reference/ai-utils/providers/claude.sh`
//! function for function, its quirks included (`tests/provider_claude_diff.rs`
//! compares the two on Linux).
//!
//! - `ai_run`: `cd` into the workdir only when it is a directory, then
//!   `timeout <secs> claude --dangerously-skip-permissions [--model M] -p
//!   PROMPT --output-format json` ([`cli::run_in`]).
//! - `ai_json_text`: `jq -r '.result // empty'`. A non-string `.result`
//!   prints as jq prints it; `false` is skipped like `null`.
//! - `ai_usage_table`: the `jq` programs and their `|| echo` fallbacks.
//! - `ai_is_auth_failure`: `strong` anywhere; `broad` only when `.result`
//!   is empty (an agent quoting a third party's 401 is not an auth failure).
//! - `usage_limit` (new, no bash counterpart): [`LIMIT`] on stderr, or on
//!   `.result` only when `.is_error` is `true` in a capture that parses.
//! - `ai_model_alias`: matched lowercased, echoed unchanged otherwise.
//! - `ai_preamble_extra`: two fixed paragraphs, and the `ultracode` line
//!   for a task file with a `## Workflow` line.
//!
//! Bash's `$(…)` drops NUL bytes and trailing newlines; where a function
//! substitutes jq's output ([`subst`]) so does this file, and so does
//! `json_text`, which bash's callers always read as `$(ai_json_text …)`.

use super::grep::{self, grep_ie};
use super::jq::{self, Emit, Error, Opts, Value};
use super::limit::{self, UsageLimit};
use super::programs::{field_or, field_or_empty, jq_file, or_na, subst, usage_check, usage_rows};
use super::{Provider, RunRequest, cli};
use chrono::{DateTime, FixedOffset};
use regex::bytes::Regex;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::LazyLock;
use std::time::SystemTime;

/// `ai_is_auth_failure`'s `strong` set, as written in `claude.sh`.
pub const STRONG: &str = "API Error: 401|please run .?claude login|run .?claude auth login|login reached its time limit|claude setup-token|OAuth token( has)? expired|OAuth token revoked|ANTHROPIC_API_KEY";
/// `ai_is_auth_failure`'s `broad` set, as written in `claude.sh`.
pub const BROAD: &str = "HTTP 401|status.?401|Invalid authentication|authentication (failed|error|required)|Failed to authenticate|not authenticated|Unauthorized|credentials? (expired|invalid|missing)";

/// The usage-limit wordings (unverified: no real capture shows one; see
/// [`limit`]). Matched like `grep -qiE`, line by line.
pub const LIMIT: &str = "usage limit reached|you(’|')ve hit your (session |weekly |usage )?limit|(5-hour|weekly|session) limit reached";

static STRONG_RE: LazyLock<Regex> = LazyLock::new(|| grep_ie(STRONG));
static BROAD_RE: LazyLock<Regex> = LazyLock::new(|| grep_ie(BROAD));
static LIMIT_RE: LazyLock<Regex> = LazyLock::new(|| grep_ie(LIMIT));
static WORKFLOW_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("(?-u)^## Workflow").expect("valid pattern"));

const PREAMBLE: &str = "After the ## Summary, always add a ## Tools Used section listing: (1) Agents: any agents from ~/.claude/agents/ that were invoked (list by name, or 'none'); (2) Skills: any skills that were invoked (list by name, or 'none'). Put ## Tools Used before ## Suggested Commit Message.\n\nBefore starting work, check whether any available skill (listed in the system-reminder) matches this task type and invoke the relevant one via the Skill tool.";
const WORKFLOW_LINE: &str = "ultracode: this task carries a ## Workflow section, so run it as a dynamic multi-agent workflow rather than solo.";

const TABLE_HEAD: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read | Cache Write | Cost |\n|-------|-------|--------|------------|-------------|------|\n";
const UNPARSEABLE: &str = "| (unparseable) | n/a | n/a | n/a | n/a | $n/a |\n";
const NONE_REPORTED: &str = "| (none reported) | n/a | n/a | n/a | n/a | $n/a |\n";
/// The `//` pairs of the usage row, between the model and the cost.
const COLUMNS: &[[&str; 2]] = &[
    ["inputTokens", "input_tokens"],
    ["outputTokens", "output_tokens"],
    ["cacheReadInputTokens", "cache_read_input_tokens"],
    ["cacheCreationInputTokens", "cache_creation_input_tokens"],
];

const RAW: Opts = Opts {
    slurp: false,
    raw: true,
    exit_status: false,
};

/// `.result` of each document whose `.is_error` is `true`, when it is a
/// string.
fn error_result(doc: &Value, out: &mut Emit<'_>) -> Result<(), Error> {
    if matches!(jq::get(doc, "is_error")?, Some(Value::Bool(true)))
        && let Some(Value::String(r)) = jq::get(doc, "result")?
    {
        out.string(r);
    }
    Ok(())
}

/// Something for each document whose `.is_error` is `true`.
fn error_flag(doc: &Value, out: &mut Emit<'_>) -> Result<(), Error> {
    if matches!(jq::get(doc, "is_error")?, Some(Value::Bool(true))) {
        out.string("1");
    }
    Ok(())
}

// ── the provider ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct Claude {
    cli_path: Option<OsString>,
}

impl Claude {
    /// `cli_path` is the `PATH` `timeout` and `claude` are looked up in
    /// (`None`: the process's).
    pub fn new(cli_path: Option<OsString>) -> Self {
        Claude { cli_path }
    }
}

impl Provider for Claude {
    fn name(&self) -> &str {
        "claude"
    }

    fn run(&self, req: &RunRequest) -> io::Result<i32> {
        let mut args: Vec<OsString> = vec!["--dangerously-skip-permissions".into()];
        if !req.model.is_empty() {
            args.extend(["--model".into(), req.model.clone().into()]);
        }
        args.extend([
            "-p".into(),
            req.prompt.clone().into(),
            "--output-format".into(),
            "json".into(),
        ]);
        // A workdir that is not a directory is ignored, not fatal.
        let cwd = req
            .workdir
            .as_deref()
            .filter(|w| !w.as_os_str().is_empty() && w.is_dir());
        cli::run_in(cwd, "claude", &args, None, req, self.cli_path.as_deref())
    }

    fn json_text(&self, capture: &Path) -> String {
        String::from_utf8_lossy(&subst(&self.json_text_raw(capture))).into_owned()
    }

    /// jq's stdout as it is: nothing when the file is not a regular file.
    fn json_text_raw(&self, capture: &Path) -> Vec<u8> {
        if !capture.is_file() {
            return Vec::new();
        }
        let bytes = fs::read(capture).ok();
        jq_file(bytes.as_deref(), RAW, field_or_empty("result")).stdout
    }

    fn usage_table(&self, capture: &Path) -> String {
        let bytes = fs::read(capture).ok();
        let b = bytes.as_deref();
        let mut out = TABLE_HEAD.as_bytes().to_vec();
        let check = Opts {
            exit_status: true,
            ..Opts::default()
        };
        if jq_file(b, check, usage_check).status == 0 {
            let rows = jq_file(b, RAW, usage_rows(COLUMNS));
            out.extend_from_slice(&rows.stdout);
            if rows.status != 0 {
                out.extend_from_slice(UNPARSEABLE.as_bytes());
            }
        } else {
            out.extend_from_slice(NONE_REPORTED.as_bytes());
        }
        out.extend_from_slice(b"\n**Total cost:** $");
        out.extend(or_na(jq_file(b, RAW, field_or("total_cost_usd", "n/a"))));
        out.extend_from_slice(b"\n\n**Turns:** ");
        out.extend(or_na(jq_file(b, RAW, field_or("num_turns", "n/a"))));
        out.push(b'\n');
        String::from_utf8_lossy(&out).into_owned()
    }

    fn is_auth_failure(&self, capture: &Path) -> bool {
        if !capture.is_file() {
            return false;
        }
        // Unreadable: both greps and jq fail, so no.
        let Ok(bytes) = fs::read(capture) else {
            return false;
        };
        if grep::any_line(&bytes, &STRONG_RE) {
            return true;
        }
        let result = jq::run(&bytes, RAW, field_or("result", ""));
        if !subst(&result.stdout).is_empty() {
            return false;
        }
        grep::any_line(&bytes, &BROAD_RE)
    }

    /// Not completed also when a document of the capture says
    /// `is_error: true`: the CLI's own error envelope, whatever its status.
    fn completed(&self, status: i32, json: &Path) -> bool {
        status == 0
            && !self.json_text(json).is_empty()
            && fs::read(json)
                .map(|b| jq::run(&b, RAW, error_flag).stdout.is_empty())
                .unwrap_or(true)
    }

    fn usage_limit(
        &self,
        json: &Path,
        err: &Path,
        now: SystemTime,
        local: &dyn Fn(i64) -> DateTime<FixedOffset>,
    ) -> Option<UsageLimit> {
        let text = limit::err_hit(err, &LIMIT_RE).or_else(|| {
            let bytes = fs::read(json).ok().filter(|_| json.is_file())?;
            let run = jq::run(&bytes, RAW, error_result);
            (run.status == 0)
                .then_some(run.stdout)
                .and_then(|t| limit::text_hit(t, &LIMIT_RE))
        })?;
        Some(limit::limit_from(&text, now, local))
    }

    fn model_alias(&self, raw: &str) -> String {
        match raw.to_ascii_lowercase().as_str() {
            "opus" | "" => "opus",
            "opus1m" => "claude-opus-5-5[1m]",
            "sonnet" => "sonnet",
            "haiku" => "haiku",
            "fable" => "fable",
            // `printf '%s\n' "$raw"` inside `$(…)`.
            _ => raw.trim_end_matches('\n'),
        }
        .to_owned()
    }

    fn preamble_extra(&self, task_file: &Path) -> String {
        let workflow = !task_file.as_os_str().is_empty()
            && task_file.is_file()
            && fs::read(task_file).is_ok_and(|b| grep::any_line(&b, &WORKFLOW_RE));
        if workflow {
            format!("{PREAMBLE}\n\n{WORKFLOW_LINE}")
        } else {
            PREAMBLE.to_owned()
        }
    }
}
