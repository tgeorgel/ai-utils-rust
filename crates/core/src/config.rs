//! `key=value` configuration, read without ever running a shell.
//!
//! The bash tool `source`s its config file. This loader accepts the subset
//! that file actually uses (comments, blanks, `key=value`, quotes, `$HOME`,
//! `${HOME}`, a leading `~/`) and ignores anything else with a warning.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Parsed configuration.
///
/// Defaults are the ones the bash scripts apply before `load_config`, then
/// as `${key:-$DEFAULT}`: an empty value means the default. All scripts agree.
///
/// | key                        | default                  | read by                         |
/// |----------------------------|--------------------------|---------------------------------|
/// | `default_runner`           | unset                    | ai-task, ai-eval, ai-brief, …   |
/// | `default_model`            | unset                    | ai-task, ai-eval, ai-brief, ai-propose |
/// | `max_retries`              | 3                        | ai-task                         |
/// | `auth_cooldown_min`        | 30                       | ai-task, ai-brief, ai-scheduled, ai-propose, dtask |
/// | `task_timeout_min`         | 45                       | ai-task                         |
/// | `project_lock_wait_min`    | 60                       | ai-task                         |
/// | `precondition_timeout_sec` | 30                       | ai-task                         |
/// | `review_proposals`         | 1 (on only when `1`)     | ai-task                         |
/// | `suggest_enabled`          | 1 (on only when `1`)     | ai-task                         |
/// | `suggest_max`              | 3                        | ai-task                         |
/// | `test_timeout_min`         | 20                       | ai-eval                         |
/// | `eval_timeout_min`         | `task_timeout_min`, else 45 | ai-eval                      |
/// | `eval_runner`              | unset                    | ai-eval, ai-task                |
/// | `eval_model`               | unset                    | ai-eval                         |
/// | `brief_timeout_min`        | 45                       | ai-brief                        |
/// | `propose_timeout_min`      | 10                       | ai-propose                      |
/// | `scheduled_enabled`        | 1 (off only when `0`)    | ai-scheduled                    |
/// | `scheduled_timeout_min`    | 30                       | ai-scheduled                    |
/// | `plan_ahead_max`           | 5                        | ai-scheduled                    |
/// | `agent_memory_lines`       | 40 (also when `0` or non-numeric) | ai-scheduled, lib.sh   |
/// | `brain_root`               | `$HOME/Brain`            | ai-scheduled, dtask             |
/// | `agents_root`              | unset                    | ai-agent, dtask                 |
/// | `agent_mail_to`            | unset                    | ai-scheduled                    |
/// | `agent_mail_reply_to`      | unset                    | ai-scheduled (via `get`)        |
/// | `agent_mail_cmd`           | `s-nail`                 | ai-scheduled (via `get`)        |
/// | `agent_messages_max`       | 3                        | ai-scheduled (via `get`)        |
/// | `agent_briefs_max`         | 2                        | ai-scheduled (via `get`)        |
/// | `history_runner`/`_model`, `ask_runner`/`_model` | unset | ai-history, ai-ask (via `get`) |
///
/// A non-numeric value for a numeric key falls back to its default here;
/// bash has no defined behaviour for it (its arithmetic fails at use).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    values: BTreeMap<String, String>,
    pub warnings: Vec<String>,
    /// Home used for `$HOME` expansion and home-relative defaults.
    home: PathBuf,
}

impl Config {
    /// Reads `path`, expanding `$HOME` from the environment. A missing file
    /// gives the defaults and no warning.
    pub fn load(path: &Path) -> Config {
        Self::load_with_home(path, &home_dir())
    }

    /// Like [`Config::load`] with an explicit home directory.
    pub fn load_with_home(path: &Path, home: &Path) -> Config {
        match std::fs::read(path) {
            Ok(bytes) => Self::parse(&String::from_utf8_lossy(&bytes), home),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::parse("", home),
            Err(e) => {
                let w = format!("config: cannot read {}: {e}", path.display());
                eprintln!("{w}");
                Config {
                    warnings: vec![w],
                    ..Self::parse("", home)
                }
            }
        }
    }

    /// Parses config text. Every line not understood is reported on stderr
    /// and in `warnings`, and ignored.
    pub fn parse(text: &str, home: &Path) -> Config {
        let mut cfg = Config {
            home: home.to_path_buf(),
            ..Config::default()
        };
        for (i, line) in text.lines().enumerate() {
            match parse_line(line, home) {
                Line::Skip => {}
                Line::Set(k, v) => {
                    cfg.values.insert(k, v);
                }
                Line::Bad => {
                    let w = format!("config:{}: not understood, ignored", i + 1);
                    eprintln!("{w}");
                    cfg.warnings.push(w);
                }
            }
        }
        cfg
    }

    /// The raw value of `key`, as written (after quote removal and expansion).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// Every key and value, sorted by key.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// `${key:-}`: `None` when unset or empty.
    fn non_empty(&self, key: &str) -> Option<&str> {
        self.get(key).filter(|v| !v.is_empty())
    }

    fn string(&self, key: &str) -> Option<String> {
        self.non_empty(key).map(str::to_owned)
    }

    fn number<T: std::str::FromStr>(&self, key: &str, default: T) -> T {
        self.non_empty(key)
            .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }

    pub fn default_runner(&self) -> Option<String> {
        self.string("default_runner")
    }
    pub fn default_model(&self) -> Option<String> {
        self.string("default_model")
    }
    pub fn eval_runner(&self) -> Option<String> {
        self.string("eval_runner")
    }
    pub fn eval_model(&self) -> Option<String> {
        self.string("eval_model")
    }
    pub fn agent_mail_to(&self) -> Option<String> {
        self.string("agent_mail_to")
    }
    pub fn max_retries(&self) -> u32 {
        self.number("max_retries", 3)
    }
    pub fn auth_cooldown_min(&self) -> u64 {
        self.number("auth_cooldown_min", 30)
    }
    pub fn task_timeout_min(&self) -> u64 {
        self.number("task_timeout_min", 45)
    }
    /// `${eval_timeout_min:-${task_timeout_min:-45}}`.
    pub fn eval_timeout_min(&self) -> u64 {
        let fallback = self.task_timeout_min();
        self.number("eval_timeout_min", fallback)
    }
    pub fn project_lock_wait_min(&self) -> u64 {
        self.number("project_lock_wait_min", 60)
    }
    /// `${test_timeout_min:-20}` (ai-eval), as written: the minutes the
    /// timeout report prints.
    pub fn test_timeout_min_raw(&self) -> &str {
        self.non_empty("test_timeout_min").unwrap_or("20")
    }
    /// `min_to_sec "${test_timeout_min:-20}"` (ai-eval): fractional minutes
    /// allowed, never under one second.
    pub fn test_timeout_sec(&self) -> u64 {
        min_to_sec(self.test_timeout_min_raw())
    }
    /// `min_to_sec "${eval_timeout_min:-${task_timeout_min:-45}}"` (ai-eval),
    /// on the raw values.
    pub fn eval_timeout_sec(&self) -> u64 {
        let raw = self
            .non_empty("eval_timeout_min")
            .or_else(|| self.non_empty("task_timeout_min"))
            .unwrap_or("45");
        min_to_sec(raw)
    }
    /// `case ... in ''|*[!0-9]*|0) PRECONDITION_TIMEOUT_SEC=30`: never 0,
    /// which would mean no limit. `00` also reads as 30 (bash keeps it).
    pub fn precondition_timeout_sec(&self) -> u64 {
        match self.number("precondition_timeout_sec", 30) {
            0 => 30,
            n => n,
        }
    }
    /// Quirk: on only for exactly `1` (`[ "$REVIEW_PROPOSALS" = 1 ]`).
    pub fn review_proposals(&self) -> bool {
        self.non_empty("review_proposals").unwrap_or("1") == "1"
    }
    pub fn propose_timeout_min(&self) -> u64 {
        self.number("propose_timeout_min", 10)
    }
    /// Quirk: on only for exactly `1` (`[ "$SUGGEST_ENABLED" = "1" ]`).
    pub fn suggest_enabled(&self) -> bool {
        self.non_empty("suggest_enabled").unwrap_or("1") == "1"
    }
    /// `${suggest_max:-3}`, as written: the suggester puts it in its prompt
    /// and compares with `[ -ge ]`, so it is never parsed here.
    pub fn suggest_max_raw(&self) -> &str {
        self.non_empty("suggest_max").unwrap_or("3")
    }
    pub fn brief_timeout_min(&self) -> u64 {
        self.number("brief_timeout_min", 45)
    }
    /// Quirk: off only for exactly `0` (`[ "$SCHEDULED_ENABLED" = "0" ]`).
    pub fn scheduled_enabled(&self) -> bool {
        self.non_empty("scheduled_enabled").unwrap_or("1") != "0"
    }
    pub fn scheduled_timeout_min(&self) -> u64 {
        self.number("scheduled_timeout_min", 30)
    }
    /// `${scheduled_timeout_min:-30}`, as written: ai-scheduled prints it
    /// in its log lines.
    pub fn scheduled_timeout_min_raw(&self) -> &str {
        self.non_empty("scheduled_timeout_min").unwrap_or("30")
    }
    pub fn plan_ahead_max(&self) -> u32 {
        self.number("plan_ahead_max", 5)
    }
    /// `${plan_ahead_max:-5}`, as written: the planner puts it in its prompt
    /// and compares with `[ -ge ]`, so it is never parsed here.
    pub fn plan_ahead_max_raw(&self) -> &str {
        self.non_empty("plan_ahead_max").unwrap_or("5")
    }
    /// `0` and non-numeric values mean 40, like ai-scheduled and lib.sh.
    pub fn agent_memory_lines(&self) -> u32 {
        match self.number("agent_memory_lines", 40) {
            0 => 40,
            n => n,
        }
    }
    /// Used verbatim when set (no existence fallback; see `agents_dir`).
    pub fn agents_root(&self) -> Option<PathBuf> {
        self.non_empty("agents_root").map(PathBuf::from)
    }
    /// `${brain_root:-$HOME/Brain}`.
    pub fn brain_root(&self) -> PathBuf {
        self.non_empty("brain_root")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.home.join("Brain"))
    }
}

/// `$AI_UTILS_CONFIG`, else `~/.config/ai-utils/config`.
pub fn config_path() -> PathBuf {
    config_path_from(std::env::var_os("AI_UTILS_CONFIG"), &home_dir())
}

/// [`config_path`] with the environment value and home passed in.
pub fn config_path_from(env: Option<OsString>, home: &Path) -> PathBuf {
    match env.filter(|v| !v.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => home.join(".config/ai-utils/config"),
    }
}

/// `$TASKS_DIR`, else the `tasks_dir` key, else `~/tasks`.
pub fn tasks_dir(cfg: &Config) -> PathBuf {
    tasks_dir_from(std::env::var_os("TASKS_DIR"), cfg, &home_dir())
}

/// [`tasks_dir`] with the environment value and home passed in.
pub fn tasks_dir_from(env: Option<OsString>, cfg: &Config, home: &Path) -> PathBuf {
    if let Some(p) = env.filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    cfg.non_empty("tasks_dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("tasks"))
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir)
        .unwrap_or_default()
}

enum Line {
    Skip,
    Set(String, String),
    Bad,
}

fn parse_line(line: &str, home: &Path) -> Line {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Line::Skip;
    }
    let Some((key, raw)) = line.split_once('=') else {
        return Line::Bad;
    };
    if !is_key(key) {
        return Line::Bad;
    }
    match parse_value(raw, &home.to_string_lossy()) {
        Some(v) => Line::Set(key.to_owned(), v),
        None => Line::Bad,
    }
}

fn is_key(k: &str) -> bool {
    let mut b = k.bytes();
    matches!(b.next(), Some(c) if c == b'_' || c.is_ascii_alphabetic())
        && b.all(|c| c == b'_' || c.is_ascii_alphanumeric())
}

/// Only an empty rest or a `# comment` may follow a value.
fn rest_ok(rest: &str) -> bool {
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with('#')
}

fn parse_value(raw: &str, home: &str) -> Option<String> {
    if let Some(body) = raw.strip_prefix('\'') {
        let (v, rest) = body.split_once('\'')?;
        return rest_ok(rest).then(|| v.to_owned());
    }
    if let Some(body) = raw.strip_prefix('"') {
        let (v, rest) = body.split_once('"')?;
        if !rest_ok(rest) || v.contains(['\\', '`']) {
            return None;
        }
        return expand_home(v, home);
    }
    // Unquoted: one word, optionally followed by a comment.
    let end = raw.find(char::is_whitespace).unwrap_or(raw.len());
    let (word, rest) = raw.split_at(end);
    if !rest_ok(rest) || word.contains(['`', '"', '\'', '\\', ';', '&', '|', '<', '>', '(', ')']) {
        return None;
    }
    let word = if word == "~" {
        home.to_owned()
    } else if let Some(tail) = word.strip_prefix("~/") {
        format!("{home}/{tail}")
    } else {
        word.to_owned()
    };
    expand_home(&word, home)
}

/// Expands `$HOME` and `${HOME}`; any other `$` makes the value not understood.
fn expand_home(v: &str, home: &str) -> Option<String> {
    let mut out = String::with_capacity(v.len());
    let mut rest = v;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        if let Some(r) = after.strip_prefix("${HOME}") {
            rest = r;
        } else if let Some(r) = after.strip_prefix("$HOME")
            && !r.starts_with(|c: char| c == '_' || c.is_ascii_alphanumeric())
        {
            rest = r;
        } else {
            return None;
        }
        out.push_str(home);
    }
    out.push_str(rest);
    Some(out)
}

/// ai-eval's `min_to_sec`:
/// `awk -v m="$1" 'BEGIN { s = int(m * 60); if (s < 1) s = 1; ... }'`.
pub fn min_to_sec(raw: &str) -> u64 {
    let secs = (awk_number(raw) * 60.0).trunc();
    if secs < 1.0 { 1 } else { secs as u64 }
}

/// awk's string-to-number conversion: the longest leading decimal number
/// (after blanks; sign, digits, fraction, exponent), else 0.
fn awk_number(s: &str) -> f64 {
    let b = s
        .trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r'])
        .as_bytes();
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let start = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let mut end = digits(start);
    if b.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if !b[start..end].iter().any(u8::is_ascii_digit) {
        return 0.0;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        let exp_end = digits(end + 1 + sign);
        if exp_end > end + 1 + sign {
            end = exp_end;
        }
    }
    std::str::from_utf8(&b[..end])
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(0.0)
}
