//! The `codex` runner, compiled: `reference/ai-utils/providers/codex.sh`
//! function for function, its quirks included
//! (`tests/provider_grok_codex_diff.rs` compares the two on Linux).
//!
//! - `ai_run`: `timeout <secs> codex exec --json --color never
//!   --skip-git-repo-check --dangerously-bypass-approvals-and-sandbox
//!   [--model M] [--cd W] -`, a plain command ([`cli::run`]); no `cd`, and
//!   `--cd` only for a workdir that is a directory. The prompt goes on
//!   stdin through a here-string, which appends one `\n`.
//! - `ai_json_text`: `jq -sr`, the last agent message of a completed turn.
//!   A stream that does not parse in full (a truncated last line) gives
//!   nothing.
//! - `ai_usage_table`: the last `turn.completed` usage, or the fallback row
//!   when jq fails; the cost is always `n/a`.
//! - `ai_is_auth_failure`: on a stream of event objects, only the `error`
//!   and `turn.failed` messages are scanned (an error raised by a later
//!   event drops them all: `|| errors=""`); on anything else, the whole
//!   file. Either way the text is bash's `$(…)` of it (NUL bytes dropped,
//!   so `4<NUL>01` reads `401`), scanned line by line.
//! - `usage_limit` (new, no bash counterpart): [`LIMIT`] in the `error` and
//!   `turn.failed` messages of the stdout capture (line by line when the
//!   stream does not parse in full, so a truncated stream keeps its errors;
//!   never anything else of it), or anywhere in plain stderr.
//! - `ai_model_alias`: echoed. `ai_preamble_extra`: empty.

use super::grep::{self, grep_ie};
use super::jq::{self, Emit, Error, Opts, Value};
use super::limit::{self, UsageLimit};
use super::programs::{jq_file, subst};
use super::{Provider, RunRequest, cli};
use chrono::{DateTime, FixedOffset};
use regex::bytes::Regex;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::LazyLock;
use std::time::SystemTime;

/// `ai_is_auth_failure`'s pattern, as written in `codex.sh`.
pub const AUTH: &str = "(^|[^0-9])401([^0-9]|$)|unauthorized|invalid.?api.?key|incorrect.?api.?key|missing.?api.?key|authentication (failed|required|error)|failed to (authenticate|refresh.*token)|refresh_token_(reused|expired|invalidated)|token.*(expired|revoked)|not (logged|signed) in|please.*(log in|login|sign in)|codex login";

/// The usage-limit wordings (unverified: no real capture shows one; see
/// [`limit`]). Matched like `grep -qiE`, line by line.
pub const LIMIT: &str = "usage limit|you(’|')ve hit your .*limit|rate limit reached";

static AUTH_RE: LazyLock<Regex> = LazyLock::new(|| grep_ie(AUTH));
static LIMIT_RE: LazyLock<Regex> = LazyLock::new(|| grep_ie(LIMIT));

const TABLE_HEAD: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read |\n|-------|-------|--------|------------|\n";
const FALLBACK_ROW: &[u8] = b"| (not reported) | n/a | n/a | n/a |";
/// `printf '**Total cost:** $%s\n' 'n/a'`
const COST: &str = "**Total cost:** $n/a\n";

const SLURP_RAW: Opts = Opts {
    slurp: true,
    raw: true,
    exit_status: false,
};
const SLURP_CHECK: Opts = Opts {
    slurp: true,
    raw: false,
    exit_status: true,
};

// ── the jq programs ────────────────────────────────────────────────────────

fn is_str(v: Option<&Value>, s: &str) -> bool {
    matches!(v, Some(Value::String(t)) if t == s)
}

/// The slurped array (`-s` always gives one).
fn events(doc: &Value) -> &[Value] {
    match doc {
        Value::Array(a) => a,
        _ => &[],
    }
}

/// `.p // "n/a"` inside an interpolation.
fn cell(v: &Value, key: &str) -> Result<String, Error> {
    Ok(jq::first_truthy(v, &[&[key]])?.map_or_else(|| "n/a".to_owned(), jq::interp))
}

/// ```jq
/// reduce .[] as $e ({text: "", complete: false};
///     if $e.type == "turn.started" then {text: "", complete: false}
///     elif $e.type == "item.completed" and $e.item.type == "agent_message"
///         then .text = ($e.item.text // "")
///     elif $e.type == "turn.completed" then .complete = true
///     elif $e.type == "turn.failed" then .complete = false
///     else . end)
/// | select(.complete) | .text | select(type == "string")
/// ```
fn final_text(doc: &Value, out: &mut Emit<'_>) -> Result<(), Error> {
    let empty = Value::String(String::new());
    let mut text = &empty;
    let mut complete = false;
    for e in events(doc) {
        let ty = jq::get(e, "type")?;
        if is_str(ty, "turn.started") {
            text = &empty;
            complete = false;
        } else if is_str(ty, "item.completed")
            && is_str(jq::path(e, &["item", "type"])?, "agent_message")
        {
            text = jq::first_truthy(e, &[&["item", "text"]])?.unwrap_or(&empty);
        } else if is_str(ty, "turn.completed") {
            complete = true;
        } else if is_str(ty, "turn.failed") {
            complete = false;
        }
    }
    if let (true, Value::String(s)) = (complete, text) {
        out.string(s);
    }
    Ok(())
}

/// ```jq
/// [.[] | select(.type == "turn.completed") | .usage] | last // {}
/// | "| (not reported) | \(.input_tokens // "n/a") | \(.output_tokens // "n/a") | \(.cached_input_tokens // "n/a") |"
/// ```
fn usage_row(doc: &Value, out: &mut Emit<'_>) -> Result<(), Error> {
    let mut last = None;
    for e in events(doc) {
        if is_str(jq::get(e, "type")?, "turn.completed") {
            last = Some(jq::get(e, "usage")?.unwrap_or(&Value::Null));
        }
    }
    let empty = Value::Object(Default::default());
    let u = last.filter(|v| jq::truthy(Some(v))).unwrap_or(&empty);
    out.string(&format!(
        "| (not reported) | {} | {} | {} |",
        cell(u, "input_tokens")?,
        cell(u, "output_tokens")?,
        cell(u, "cached_input_tokens")?
    ));
    Ok(())
}

/// `jq -se 'length > 0 and all(.[]; type == "object" and has("type"))'`
fn event_stream(doc: &Value, out: &mut Emit<'_>) -> Result<(), Error> {
    let a = events(doc);
    let all = a
        .iter()
        .all(|e| matches!(e, Value::Object(o) if o.contains_key("type")));
    out.value(&Value::Bool(!a.is_empty() && all));
    Ok(())
}

/// ```jq
/// .[] | if .type == "error" then .message
///     elif .type == "turn.failed" then .error.message
///     else empty end | strings
/// ```
fn error_messages(doc: &Value, out: &mut Emit<'_>) -> Result<(), Error> {
    for e in events(doc) {
        let ty = jq::get(e, "type")?;
        let msg = if is_str(ty, "error") {
            jq::get(e, "message")?
        } else if is_str(ty, "turn.failed") {
            jq::path(e, &["error", "message"])?
        } else {
            None
        };
        if let Some(Value::String(s)) = msg {
            out.string(s);
        }
    }
    Ok(())
}

/// The `error` and `turn.failed` messages of a capture, one per line: from
/// the whole stream when it parses as events, else from each line that
/// does on its own. Nothing else of the capture is ever read.
fn limit_messages(bytes: &[u8]) -> Vec<u8> {
    let messages = |b: &[u8]| {
        let ok = jq::run(b, SLURP_CHECK, event_stream).status == 0;
        let run = jq::run(b, SLURP_RAW, error_messages);
        if ok && run.status == 0 {
            run.stdout
        } else {
            Vec::new()
        }
    };
    if jq::run(bytes, SLURP_CHECK, event_stream).status == 0 {
        return messages(bytes);
    }
    bytes.split(|&c| c == b'\n').flat_map(messages).collect()
}

// ── the provider ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct Codex {
    cli_path: Option<OsString>,
}

impl Codex {
    /// `cli_path` is the `PATH` `timeout` and `codex` are looked up in
    /// (`None`: the process's).
    pub fn new(cli_path: Option<OsString>) -> Self {
        Codex { cli_path }
    }
}

impl Provider for Codex {
    fn name(&self) -> &str {
        "codex"
    }

    fn run(&self, req: &RunRequest) -> io::Result<i32> {
        let mut args: Vec<OsString> = [
            "exec",
            "--json",
            "--color",
            "never",
            "--skip-git-repo-check",
            "--dangerously-bypass-approvals-and-sandbox",
        ]
        .map(OsString::from)
        .to_vec();
        if !req.model.is_empty() {
            args.extend(["--model".into(), req.model.clone().into()]);
        }
        // A workdir that is not a directory is ignored, not fatal.
        if let Some(w) = req.workdir.as_deref()
            && !w.as_os_str().is_empty()
            && w.is_dir()
        {
            args.extend(["--cd".into(), w.as_os_str().to_owned()]);
        }
        args.push("-".into());
        // `<<< "$prompt"`
        let stdin = format!("{}\n", req.prompt);
        cli::run(
            "codex",
            &args,
            Some(stdin.as_bytes()),
            req,
            self.cli_path.as_deref(),
        )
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
        jq_file(bytes.as_deref(), SLURP_RAW, final_text).stdout
    }

    fn usage_table(&self, capture: &Path) -> String {
        let bytes = fs::read(capture).ok();
        let run = jq_file(bytes.as_deref(), SLURP_RAW, usage_row);
        let row = if run.status == 0 {
            subst(&run.stdout)
        } else {
            FALLBACK_ROW.to_vec()
        };
        let mut out = TABLE_HEAD.as_bytes().to_vec();
        out.extend(row);
        out.extend_from_slice(b"\n\n");
        out.extend_from_slice(COST.as_bytes());
        String::from_utf8_lossy(&out).into_owned()
    }

    fn is_auth_failure(&self, capture: &Path) -> bool {
        if !capture.is_file() {
            return false;
        }
        // Unreadable: jq and `cat` fail, `errors` is empty: no.
        let Ok(bytes) = fs::read(capture) else {
            return false;
        };
        let mut errors = if jq::run(&bytes, SLURP_CHECK, event_stream).status == 0 {
            let run = jq::run(&bytes, SLURP_RAW, error_messages);
            if run.status == 0 {
                subst(&run.stdout)
            } else {
                Vec::new()
            }
        } else {
            subst(&bytes)
        };
        // `printf '%s\n' "$errors" | grep -qiE …`
        errors.push(b'\n');
        grep::any_line(&errors, &AUTH_RE)
    }

    fn usage_limit(
        &self,
        json: &Path,
        err: &Path,
        now: SystemTime,
        local: &dyn Fn(i64) -> DateTime<FixedOffset>,
    ) -> Option<UsageLimit> {
        let from_json = || {
            let bytes = fs::read(json).ok().filter(|_| json.is_file())?;
            limit::text_hit(limit_messages(&bytes), &LIMIT_RE)
        };
        let text = from_json().or_else(|| limit::err_hit(err, &LIMIT_RE))?;
        Some(limit::limit_from(&text, now, local))
    }

    fn model_alias(&self, raw: &str) -> String {
        // `printf '%s\n' "${1:-}"` inside `$(…)`.
        raw.trim_end_matches('\n').to_owned()
    }

    fn preamble_extra(&self, _task_file: &Path) -> String {
        String::new()
    }
}
