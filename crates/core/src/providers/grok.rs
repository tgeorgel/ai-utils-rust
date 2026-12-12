//! The `grok` runner, compiled: `reference/ai-utils/providers/grok.sh`
//! function for function, its quirks included
//! (`tests/provider_grok_codex_diff.rs` compares the two on Linux).
//!
//! - `ai_run`: `timeout <secs> grok -p PROMPT --always-approve [--model M]
//!   [--cwd W] --output-format json`, a plain command ([`cli::run`]); no
//!   `cd`, and `--cwd` only for a workdir that is a directory.
//! - `ai_json_text`: `jq -r '.text // empty'`.
//! - `ai_usage_table`: the `jq` programs and their `|| echo` fallbacks; the
//!   `**Session:**` line only when `jq -e '.sessionId // .session_id'`
//!   succeeds.
//! - `ai_is_auth_failure`: `strong` anywhere; `broad` only when `.result`
//!   is empty. The envelope test reads `.result`, not grok's own `.text`
//!   (a quirk of the file, reproduced): a completed grok capture whose text
//!   quotes a third party's 401 still matches `broad`. jq is assumed
//!   installed (the file's `command -v jq`).
//! - `usage_limit` (new, no bash counterpart): [`LIMIT`] on stderr, or in
//!   the JSON capture only when it parses and its `.text` is empty. Unlike
//!   the auth check, a completed `.text` quoting a limit is never one.
//! - `ai_model_alias`: `build`, case-sensitive; anything else echoed.
//! - `ai_preamble_extra`: empty.

use super::grep::{self, grep_ie};
use super::jq::{self, Emit, Error, Opts, Value};
use super::limit::{self, UsageLimit};
use super::programs::{
    field_or, field_or_empty, fields_or, jq_file, or_na, subst, usage_check, usage_rows,
};
use super::{Provider, RunRequest, cli};
use chrono::{DateTime, FixedOffset};
use regex::bytes::Regex;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::LazyLock;
use std::time::SystemTime;

/// `ai_is_auth_failure`'s `strong` set, as written in `grok.sh`.
pub const STRONG: &str = "API Error: 401|XAI_API_KEY|couldn.?t (start|create) session";
/// `ai_is_auth_failure`'s `broad` set, as written in `grok.sh`.
pub const BROAD: &str = "HTTP 401|status.?401|Invalid authentication|authentication (failed|error|required)|Failed to authenticate|not authenticated|Unauthorized|OAuth token|invalid.?api.?key|missing.?api.?key|auth.*(expired|invalid)";

/// The usage-limit wordings (unverified: no real capture shows one; see
/// [`limit`]). Matched like `grep -qiE`, line by line.
pub const LIMIT: &str = "usage limit|rate.?limit(ed| exceeded| reached)|(^|[^0-9])429([^0-9]|$)";

static STRONG_RE: LazyLock<Regex> = LazyLock::new(|| grep_ie(STRONG));
static BROAD_RE: LazyLock<Regex> = LazyLock::new(|| grep_ie(BROAD));
static LIMIT_RE: LazyLock<Regex> = LazyLock::new(|| grep_ie(LIMIT));

const TABLE_HEAD: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read | Cost |\n|-------|-------|--------|------------|------|\n";
const UNPARSEABLE: &str = "| (unparseable) | n/a | n/a | n/a | $n/a |\n";
const NONE_REPORTED: &str = "| (none reported) | n/a | n/a | n/a | $n/a |\n";
/// The `//` pairs of the usage row, between the model and the cost.
const COLUMNS: &[[&str; 2]] = &[
    ["inputTokens", "input_tokens"],
    ["outputTokens", "output_tokens"],
    ["cacheReadInputTokens", "cache_read_input_tokens"],
];

const RAW: Opts = Opts {
    slurp: false,
    raw: true,
    exit_status: false,
};
const CHECK: Opts = Opts {
    slurp: false,
    raw: false,
    exit_status: true,
};

/// `jq -e '.sessionId // .session_id'`: the last alternative is output as
/// it is, falsy or not.
fn session_check(doc: &Value, out: &mut Emit<'_>) -> Result<(), Error> {
    match jq::first_truthy(doc, &[&["sessionId"]])? {
        Some(v) => out.value(v),
        None => out.value(jq::get(doc, "session_id")?.unwrap_or(&Value::Null)),
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct Grok {
    cli_path: Option<OsString>,
}

impl Grok {
    /// `cli_path` is the `PATH` `timeout` and `grok` are looked up in
    /// (`None`: the process's).
    pub fn new(cli_path: Option<OsString>) -> Self {
        Grok { cli_path }
    }
}

impl Provider for Grok {
    fn name(&self) -> &str {
        "grok"
    }

    fn run(&self, req: &RunRequest) -> io::Result<i32> {
        let mut args: Vec<OsString> = vec![
            "-p".into(),
            req.prompt.clone().into(),
            "--always-approve".into(),
        ];
        if !req.model.is_empty() {
            args.extend(["--model".into(), req.model.clone().into()]);
        }
        // A workdir that is not a directory is ignored, not fatal.
        if let Some(w) = req.workdir.as_deref()
            && !w.as_os_str().is_empty()
            && w.is_dir()
        {
            args.extend(["--cwd".into(), w.as_os_str().to_owned()]);
        }
        args.extend(["--output-format".into(), "json".into()]);
        cli::run("grok", &args, None, req, self.cli_path.as_deref())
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
        jq_file(bytes.as_deref(), RAW, field_or_empty("text")).stdout
    }

    fn usage_table(&self, capture: &Path) -> String {
        let bytes = fs::read(capture).ok();
        let b = bytes.as_deref();
        let mut out = TABLE_HEAD.as_bytes().to_vec();
        if jq_file(b, CHECK, usage_check).status == 0 {
            let rows = jq_file(b, RAW, usage_rows(COLUMNS));
            out.extend_from_slice(&rows.stdout);
            if rows.status != 0 {
                out.extend_from_slice(UNPARSEABLE.as_bytes());
            }
        } else {
            out.extend_from_slice(NONE_REPORTED.as_bytes());
        }
        out.extend_from_slice(b"\n**Total cost:** $");
        let cost = fields_or(&["total_cost_usd", "totalCostUSD"], "n/a");
        out.extend(or_na(jq_file(b, RAW, cost)));
        out.push(b'\n');
        if jq_file(b, CHECK, session_check).status == 0 {
            out.extend_from_slice(b"\n**Session:** ");
            let session = fields_or(&["sessionId", "session_id"], "n/a");
            out.extend(or_na(jq_file(b, RAW, session)));
            out.push(b'\n');
        }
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

    fn usage_limit(
        &self,
        json: &Path,
        err: &Path,
        now: SystemTime,
        local: &dyn Fn(i64) -> DateTime<FixedOffset>,
    ) -> Option<UsageLimit> {
        let text = limit::err_hit(err, &LIMIT_RE).or_else(|| {
            let bytes = fs::read(json).ok().filter(|_| json.is_file())?;
            let text = jq::run(&bytes, RAW, field_or_empty("text"));
            (text.status == 0 && subst(&text.stdout).is_empty())
                .then_some(bytes)
                .and_then(|b| limit::text_hit(b, &LIMIT_RE))
        })?;
        Some(limit::limit_from(&text, now, local))
    }

    fn model_alias(&self, raw: &str) -> String {
        match raw {
            "" => "",
            "build" => "grok-build",
            // `printf '%s\n' "$raw"` inside `$(…)`.
            _ => raw.trim_end_matches('\n'),
        }
        .to_owned()
    }

    fn preamble_extra(&self, _task_file: &Path) -> String {
        String::new()
    }
}
