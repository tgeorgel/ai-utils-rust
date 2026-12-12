//! The usage-limit pause (new in the Rust port; bash has no counterpart).
//!
//! A runner whose vendor CLI reports a usage limit is paused through the
//! **same** marker as an auth failure (`.auth-cooldown-<runner>`), so bash's
//! `find -mmin -N` and `dtask`'s "left" wait too. The marker's mtime is set
//! to `reset − auth_cooldown_min`: the cooldown then ends at the reset. With
//! no reset time, the mtime is now, which is a plain cooldown.
//!
//! - The reset comes from the limit text ([`parse_reset`]). Anything that
//!   cannot be read gives `None`, the plain cooldown.
//! - A reset more than [`MAX_AHEAD`] ahead is clamped. A reset in the past
//!   is a plain cooldown ([`effective_reset`], which every caller goes
//!   through, so the message and the marker never disagree).
//! - The marker carries one content line, `usage-limit <epoch>\n` or
//!   `usage-limit -\n`. bash never reads it. An auth pause truncates the
//!   marker, so it is never mistaken for a limit.
//!
//! The patterns that detect a limit are one table per provider, in each
//! provider's file. They come from vendor error pages, not from a real
//! capture. A missed limit reads as today's ordinary failure.
//!
//! Every call site asks through [`call_limit`], which reports a limit only
//! for a call that did not complete ([`super::Provider::completed`]):
//! a CLI that logs a recovered rate limit and then answers has done the
//! work, and its answer is kept.

use super::Provider;
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use regex::Regex;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A runner's usage limit, as a provider reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageLimit {
    /// When the vendor says the limit resets; `None`: not given or not
    /// readable.
    pub reset: Option<SystemTime>,
}

/// The furthest ahead a reset is believed: 8 days.
pub const MAX_AHEAD: Duration = Duration::from_secs(8 * 86_400);

/// The local time of an epoch, as `AskDeps::local_time` gives it.
pub type LocalTime<'a> = &'a dyn Fn(i64) -> DateTime<FixedOffset>;

fn epoch_of(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs_f64().ceil() as i64),
    }
}

fn at_epoch(e: i64) -> SystemTime {
    if e >= 0 {
        UNIX_EPOCH + Duration::from_secs(e as u64)
    } else {
        UNIX_EPOCH - Duration::from_secs(e.unsigned_abs())
    }
}

/// The reset a pause uses: whole seconds, clamped to `now + MAX_AHEAD`;
/// `None` when there is none or it is not after `now`.
pub fn effective_reset(reset: Option<SystemTime>, now: SystemTime) -> Option<SystemTime> {
    effective_epoch(epoch_of(reset?), epoch_of(now)).map(at_epoch)
}

fn effective_epoch(r: i64, now: i64) -> Option<i64> {
    (r > now).then(|| r.min(now.saturating_add(MAX_AHEAD.as_secs() as i64)))
}

/// The effective reset of an epoch a provider printed (the stub's
/// `STUB-LIMIT` line, a shell provider's `ai_usage_limit`): decimal
/// seconds, anything else is no reset. A number too large for a time
/// (up to `u64::MAX`) is a reset far ahead, so it gets the
/// [`MAX_AHEAD`] clamp like any other; it never panics.
pub(crate) fn printed_reset(text: &str, now: SystemTime) -> Option<SystemTime> {
    let e = text.trim().parse::<u64>().ok()?;
    let e = i64::try_from(e).unwrap_or(i64::MAX);
    effective_epoch(e, epoch_of(now)).map(at_epoch)
}

/// The usage limit of a finished call, the one rule every site uses: only
/// a call that did not complete ([`Provider::completed`]: by default a
/// non-zero `status` or an empty `json_text`; for claude also an
/// `is_error: true` envelope) can be at its limit; then the provider's own
/// detection ([`Provider::usage_limit`]) decides. Auth is checked before
/// this, by the caller.
pub fn call_limit(
    p: &(impl Provider + ?Sized),
    status: i32,
    json: &Path,
    err: &Path,
    now: SystemTime,
    local: LocalTime,
) -> Option<UsageLimit> {
    if p.completed(status, json) {
        return None;
    }
    p.usage_limit(json, err, now, local)
}

/// The marker's content line for a limit with `reset` (already effective).
pub fn marker_line(reset: Option<SystemTime>) -> String {
    match reset {
        Some(r) => format!("usage-limit {}\n", epoch_of(r)),
        None => "usage-limit -\n".to_owned(),
    }
}

/// `YYYY-MM-DD HH:MM` in local time: when a paused runner resumes.
pub fn local_minute(t: SystemTime, local: LocalTime) -> String {
    local(epoch_of(t)).format("%Y-%m-%d %H:%M").to_string()
}

/// `HH:MM` in local time.
pub fn local_hhmm(t: SystemTime, local: LocalTime) -> String {
    local(epoch_of(t)).format("%H:%M").to_string()
}

/// The parenthesis of `ai-ask`/`ai-history`/`ai-propose`'s line:
/// `resets HH:MM` or `no reset time given`.
pub fn resets_note(limit: &UsageLimit, local: LocalTime) -> String {
    match limit.reset {
        Some(r) => format!("resets {}", local_hhmm(r, local)),
        None => "no reset time given".to_owned(),
    }
}

/// Pauses a runner through its cooldown marker, created if missing.
///
/// - `None` (an auth failure): the content is truncated, the mtime is
///   `now`.
/// - `Some(limit)`: the content is [`marker_line`] of the effective
///   reset; the mtime is `reset − cooldown`, or `now` with no reset.
///
/// A marker that is a directory only gets its mtime set, as `touch` does.
pub fn pause_runner(
    marker: &Path,
    limit: Option<&UsageLimit>,
    now: SystemTime,
    cooldown: Duration,
) -> io::Result<()> {
    let reset = limit.and_then(|l| effective_reset(l.reset, now));
    let mtime = reset.and_then(|r| r.checked_sub(cooldown)).unwrap_or(now);
    let file = match OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(marker)
    {
        Ok(mut f) => {
            if limit.is_some() {
                f.write_all(marker_line(reset).as_bytes())?;
            }
            f
        }
        Err(_) if marker.is_dir() => File::open(marker)?,
        Err(e) => return Err(e),
    };
    file.set_modified(mtime)
}

// ── detection helpers ──────────────────────────────────────────────────────

/// The err capture's bytes when it is a regular file some line of which
/// matches `re` (`grep -qiE`, see [`super::grep`]).
pub(crate) fn err_hit(err: &Path, re: &regex::bytes::Regex) -> Option<Vec<u8>> {
    if !err.is_file() {
        return None;
    }
    let bytes = std::fs::read(err).ok()?;
    super::grep::any_line(&bytes, re).then_some(bytes)
}

/// `text` when some line of it matches `re`.
pub(crate) fn text_hit(text: Vec<u8>, re: &regex::bytes::Regex) -> Option<Vec<u8>> {
    super::grep::any_line(&text, re).then_some(text)
}

/// The limit a matching text gives: its reset, if it says one.
pub(crate) fn limit_from(text: &[u8], now: SystemTime, local: LocalTime) -> UsageLimit {
    UsageLimit {
        reset: parse_reset(&String::from_utf8_lossy(text), now, local),
    }
}

// ── the reset ──────────────────────────────────────────────────────────────

static EPOCH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)limit[^\n]*?\|([0-9]{10})(?:[^0-9]|$)").unwrap());
static RESETS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bresets\s+([0-9]{1,2})(?::([0-9]{2}))?\s?(am|pm)\b").unwrap()
});
static AT_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)try again at ([a-z]{3})[a-z]*\.? ([0-9]{1,2})(?:st|nd|rd|th)?, ([0-9]{4}),? ([0-9]{1,2}):([0-9]{2}) ?(am|pm)\b",
    )
    .unwrap()
});
static AT_TIME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)try again at ([0-9]{1,2}):([0-9]{2}) ?(am|pm)\b").unwrap());
static IN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)try again in\s+(?:([0-9]+)\s*days?\b)?[\s,]*(?:(?:and\s+)?([0-9]+)\s*(?:hours?|hrs?)\b)?[\s,]*(?:(?:and\s+)?([0-9]+)\s*(?:minutes?|mins?)\b)?",
    )
    .unwrap()
});

/// `h` (1–12) and `am`/`pm` as a 24-hour hour.
fn hour24(h: u32, ampm: &str) -> Option<u32> {
    if !(1..=12).contains(&h) {
        return None;
    }
    let pm = ampm.eq_ignore_ascii_case("pm");
    Some(match (h, pm) {
        (12, false) => 0,
        (12, true) => 12,
        (h, false) => h,
        (h, true) => h + 12,
    })
}

/// The epoch of a local wall-clock time, in two passes: the offset at
/// `now`, then the offset at that first guess, so a time across a DST
/// change lands right.
fn resolve_local(wall: NaiveDateTime, now: i64, local: LocalTime) -> i64 {
    let as_utc = wall.and_utc().timestamp();
    let first = as_utc - i64::from(local(now).offset().local_minus_utc());
    as_utc - i64::from(local(first).offset().local_minus_utc())
}

/// The next `time` of day in local time, at or after `now`.
fn next_wall(time: NaiveTime, now: i64, local: LocalTime) -> Option<i64> {
    let today = local(now).date_naive();
    let t = resolve_local(today.and_time(time), now, local);
    if t >= now {
        return Some(t);
    }
    Some(resolve_local(today.succ_opt()?.and_time(time), now, local))
}

fn month(name: &str) -> Option<u32> {
    let m = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let lower = name.to_ascii_lowercase();
    m.iter().position(|&x| x == lower).map(|i| i as u32 + 1)
}

fn num(c: Option<regex::Match<'_>>) -> Option<u32> {
    c.and_then(|m| m.as_str().parse().ok())
}

/// The reset time a limit text gives, already [`effective_reset`]. The
/// first of these that matches wins:
///
/// - `|<10-digit epoch>` after the word `limit`;
/// - `resets <h>[:<mm>](am|pm)` (a zone after it is ignored): the next
///   such local time, at or after `now`;
/// - `try again at <Mon> <d>[st|nd|rd|th], <yyyy> <h>:<mm> (AM|PM)`, then
///   `try again at <h>:<mm> (AM|PM)` (the next such local time);
/// - `try again in [N day(s)] [N hour(s)] [N minute(s)]`.
///
/// Anything else is `None`, the plain cooldown.
pub fn parse_reset(text: &str, now: SystemTime, local: LocalTime) -> Option<SystemTime> {
    let now_s = epoch_of(now);
    let found = parse_epoch(text, now_s, local)?;
    effective_reset(Some(at_epoch(found)), now)
}

fn parse_epoch(text: &str, now: i64, local: LocalTime) -> Option<i64> {
    if let Some(c) = EPOCH_RE.captures(text) {
        return c[1].parse().ok();
    }
    if let Some(c) = RESETS_RE.captures(text) {
        let h = hour24(num(c.get(1))?, &c[3])?;
        let m = num(c.get(2)).unwrap_or(0);
        return next_wall(NaiveTime::from_hms_opt(h, m, 0)?, now, local);
    }
    if let Some(c) = AT_DATE_RE.captures(text) {
        let date = NaiveDate::from_ymd_opt(num(c.get(3))? as i32, month(&c[1])?, num(c.get(2))?)?;
        let h = hour24(num(c.get(4))?, &c[6])?;
        let time = NaiveTime::from_hms_opt(h, num(c.get(5))?, 0)?;
        return Some(resolve_local(date.and_time(time), now, local));
    }
    if let Some(c) = AT_TIME_RE.captures(text) {
        let h = hour24(num(c.get(1))?, &c[3])?;
        return next_wall(NaiveTime::from_hms_opt(h, num(c.get(2))?, 0)?, now, local);
    }
    if let Some(c) = IN_RE.captures(text) {
        let parts = [(1, 86_400), (2, 3_600), (3, 60)];
        let mut secs: Option<i64> = None;
        for (i, unit) in parts {
            if let Some(n) = c.get(i).and_then(|m| m.as_str().parse::<i64>().ok()) {
                secs = Some(secs.unwrap_or(0).saturating_add(n.saturating_mul(unit)));
            }
        }
        return Some(now.saturating_add(secs?));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;

    #[test]
    fn hour24_edges() {
        assert_eq!(hour24(12, "am"), Some(0));
        assert_eq!(hour24(12, "PM"), Some(12));
        assert_eq!(hour24(1, "pm"), Some(13));
        assert_eq!(hour24(13, "pm"), None);
        assert_eq!(hour24(0, "am"), None);
    }

    #[test]
    fn local_date_uses_year() {
        let local = |e: i64| DateTime::from_timestamp(e, 0).unwrap().fixed_offset();
        let t = at_epoch(0);
        assert_eq!(local_minute(t, &local), "1970-01-01 00:00");
        assert_eq!(local(0).year(), 1970);
    }
}
