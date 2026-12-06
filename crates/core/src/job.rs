//! Scheduled-job readers and schedules, mirroring `lib.sh` l.220–330
//! (`runner_from_job`, `agent_from_job`, `permission_from_job`,
//! `schedule_period_sec`) and l.1520–1590 (`is_due`, `stamp_job_run`).

use crate::taskfile::field;
use crate::tree::Tree;
use chrono::{DateTime, Datelike, TimeZone, Weekday};
use std::io;
use std::path::{Path, PathBuf};

fn read_lossy(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// awk `$1` (spaces and tabs) of a `field_from_task` value.
fn first_token(v: &str) -> &str {
    v.split([' ', '\t']).find(|s| !s.is_empty()).unwrap_or("")
}

/// `runner_from_job`: the `## Runner` field (either spelling), first token,
/// lowercased; empty or `any` means `default_runner`; `None` when that is
/// unset too.
pub fn runner_from_job(c: &str, default_runner: Option<&str>) -> Option<String> {
    let raw = first_token(&field(c, "Runner")).to_ascii_lowercase();
    let raw = if raw.is_empty() || raw == "any" {
        default_runner.unwrap_or("").to_owned()
    } else {
        raw
    };
    (!raw.is_empty()).then_some(raw)
}

/// `None` when the file cannot be read (bash returns 1).
pub fn runner_from_job_file(path: &Path, default_runner: Option<&str>) -> Option<String> {
    runner_from_job(&read_lossy(path)?, default_runner)
}

/// `agent_from_job`: the `## Agent` field's first token, lowercased, reduced
/// to `[a-z0-9-]`. `None` means a plain job, not an agent routine.
pub fn agent_from_job(c: &str) -> Option<String> {
    let agent: String = first_token(&field(c, "Agent"))
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
        .collect();
    (!agent.is_empty()).then_some(agent)
}

pub fn agent_from_job_file(path: &Path) -> Option<String> {
    agent_from_job(&read_lossy(path)?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Read,
    Propose,
    Act,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Read => "read",
            Permission::Propose => "propose",
            Permission::Act => "act",
        }
    }
}

/// A `## Permission` value that is not `read`, `propose` or `act`, or a job
/// file that cannot be read. Always a hard skip, never a default.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid permission: {0:?}")]
pub struct InvalidPermission(pub String);

/// `permission_from_job`: absent or empty means `Propose` (the one place
/// that default lives).
pub fn permission_from_job(c: &str) -> Result<Permission, InvalidPermission> {
    let raw = first_token(&field(c, "Permission")).to_ascii_lowercase();
    match raw.as_str() {
        "" | "propose" => Ok(Permission::Propose),
        "read" => Ok(Permission::Read),
        "act" => Ok(Permission::Act),
        _ => Err(InvalidPermission(raw)),
    }
}

/// An unreadable file is an error, not `Propose`.
pub fn permission_from_job_file(path: &Path) -> Result<Permission, InvalidPermission> {
    let c = read_lossy(path).ok_or_else(|| InvalidPermission(String::new()))?;
    permission_from_job(&c)
}

/// A job's `## Schedule`: interval since the last run, not a cron expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schedule {
    Daily,
    Weekly,
    WeeklyOn(Weekday),
    Monthly,
    EveryHours(u32),
}

impl Schedule {
    /// The grammar `is_due` accepts: `daily`, `weekly`, `weekly-mon`…`weekly-sun`,
    /// `monthly`, `every:<N>h` with `N` all digits and > 0. Case-sensitive.
    pub fn parse(s: &str) -> Option<Schedule> {
        Some(match s {
            "daily" => Schedule::Daily,
            "weekly" => Schedule::Weekly,
            "monthly" => Schedule::Monthly,
            "weekly-mon" => Schedule::WeeklyOn(Weekday::Mon),
            "weekly-tue" => Schedule::WeeklyOn(Weekday::Tue),
            "weekly-wed" => Schedule::WeeklyOn(Weekday::Wed),
            "weekly-thu" => Schedule::WeeklyOn(Weekday::Thu),
            "weekly-fri" => Schedule::WeeklyOn(Weekday::Fri),
            "weekly-sat" => Schedule::WeeklyOn(Weekday::Sat),
            "weekly-sun" => Schedule::WeeklyOn(Weekday::Sun),
            _ => {
                let n = s.strip_prefix("every:")?.strip_suffix('h')?;
                if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                match n.parse::<u32>().ok()? {
                    0 => return None,
                    n => Schedule::EveryHours(n),
                }
            }
        })
    }

    /// `schedule_period_sec`: one period in seconds. `monthly` is 31 days.
    pub fn period_sec(&self) -> u64 {
        match self {
            Schedule::Daily => 86_400,
            Schedule::Weekly | Schedule::WeeklyOn(_) => 604_800,
            Schedule::Monthly => 2_678_400,
            Schedule::EveryHours(n) => u64::from(*n) * 3_600,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Due,
    NotDue,
}

/// A schedule outside the grammar (bash `is_due` status 2).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid schedule: {0:?}")]
pub struct InvalidSchedule(pub String);

/// `is_due`. The schedule is validated before the state is looked at, so a
/// typo on a never-run job is an error, not "due". Calendar comparisons
/// (`weekly-<day>`, `monthly`) use `now`'s time zone.
pub fn is_due<Tz: TimeZone>(
    schedule: &str,
    last_run: Option<i64>,
    now: DateTime<Tz>,
) -> Result<Due, InvalidSchedule> {
    let sched = Schedule::parse(schedule).ok_or_else(|| InvalidSchedule(schedule.to_owned()))?;
    let Some(last) = last_run else {
        return Ok(Due::Due);
    };
    let elapsed = now.timestamp().saturating_sub(last);
    let last_local = now.timezone().timestamp_opt(last, 0).single();
    let due = match sched {
        // ~23h, so cron jitter cannot push a daily job to every other day.
        Schedule::Daily => elapsed >= 82_800,
        Schedule::Weekly => elapsed >= 601_200,
        Schedule::WeeklyOn(day) => {
            now.weekday() == day && last_local.is_none_or(|l| l.date_naive() != now.date_naive())
        }
        Schedule::Monthly => {
            let other_month =
                last_local.is_none_or(|l| (l.year(), l.month()) != (now.year(), now.month()));
            other_month || elapsed >= 2_419_200
        }
        Schedule::EveryHours(n) => elapsed >= i64::from(n) * 3_600,
    };
    Ok(if due { Due::Due } else { Due::NotDue })
}

/// `<sched_state>/<slug>.run`, concatenated like bash.
fn run_file(tree: &Tree, slug: &str) -> PathBuf {
    let mut p = tree.sched_state().into_os_string();
    p.push(format!("/{slug}.run"));
    PathBuf::from(p)
}

/// The last dispatch, in epoch seconds: the digits of the first line of
/// `<slug>.run` (`head -n1 | tr -dc 0-9`). `None` when absent or digitless
/// (and when the digits overflow `i64`).
pub fn read_last_run(tree: &Tree, slug: &str) -> Option<i64> {
    let bytes = std::fs::read(run_file(tree, slug)).ok()?;
    let first = bytes.split(|&b| b == b'\n').next().unwrap_or(&[]);
    let digits: String = first
        .iter()
        .filter(|b| b.is_ascii_digit())
        .map(|&b| b as char)
        .collect();
    digits.parse().ok()
}

/// `stamp_job_run`: writes `<epoch>\n` to `<slug>.run`, creating the state
/// directory. Only for a dispatch that actually happened.
pub fn stamp_job_run<Tz: TimeZone>(tree: &Tree, slug: &str, now: DateTime<Tz>) -> io::Result<()> {
    if slug.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty job slug",
        ));
    }
    std::fs::create_dir_all(tree.sched_state())?;
    std::fs::write(run_file(tree, slug), format!("{}\n", now.timestamp()))
}
