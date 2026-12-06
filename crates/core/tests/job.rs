use ai_core::job::*;
use ai_core::tree::Tree;
use chrono::{DateTime, FixedOffset, TimeZone, Weekday};

fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<FixedOffset> {
    FixedOffset::east_opt(3600)
        .unwrap()
        .with_ymd_and_hms(y, m, d, h, min, 0)
        .unwrap()
}

fn due(schedule: &str, last: Option<i64>, now: DateTime<FixedOffset>) -> Due {
    is_due(schedule, last, now).unwrap()
}

#[test]
fn runner_from_job_inline_and_default() {
    assert_eq!(
        runner_from_job("## Runner:  CODEX  \n", None).as_deref(),
        Some("codex")
    );
    assert_eq!(
        runner_from_job("## Runner\nGrok extra\n", None).as_deref(),
        Some("grok")
    );
    assert_eq!(
        runner_from_job("## Runner: any\n", Some("dflt")).as_deref(),
        Some("dflt")
    );
    assert_eq!(runner_from_job("# none\n", None), None);
}

#[test]
fn permission_absent_is_propose() {
    assert_eq!(permission_from_job("# job\n"), Ok(Permission::Propose));
    assert_eq!(
        permission_from_job("## Permission:\n"),
        Ok(Permission::Propose)
    );
}

#[test]
fn permission_unknown_is_error() {
    assert!(permission_from_job("## Permission: admin\n").is_err());
}

#[test]
fn permission_case_and_first_token() {
    assert_eq!(
        permission_from_job("## Permission: ACT now\n"),
        Ok(Permission::Act)
    );
    assert_eq!(
        permission_from_job("## Permission\nRead\n"),
        Ok(Permission::Read)
    );
}

#[test]
fn permission_unreadable_file_is_error() {
    assert!(permission_from_job_file(std::path::Path::new("/nonexistent/aiu.md")).is_err());
}

#[test]
fn agent_sanitised() {
    assert_eq!(
        agent_from_job("## Agent: Sales_Bot!\n").as_deref(),
        Some("salesbot")
    );
    assert_eq!(
        agent_from_job("## Agent\nMy Agent\n").as_deref(),
        Some("my")
    );
    assert_eq!(agent_from_job("## Agent: !!!\n"), None);
    assert_eq!(agent_from_job("# none\n"), None);
}

#[test]
fn schedule_grammar() {
    for bad in [
        "every:0h",
        "every:h",
        "every:2",
        "hourly",
        "every:6hh",
        "Daily",
        "",
        "weekly-xyz",
    ] {
        assert_eq!(Schedule::parse(bad), None, "{bad:?}");
    }
    assert_eq!(Schedule::parse("every:6h"), Some(Schedule::EveryHours(6)));
    assert_eq!(Schedule::parse("every:06h"), Some(Schedule::EveryHours(6)));
    assert_eq!(
        Schedule::parse("weekly-mon"),
        Some(Schedule::WeeklyOn(Weekday::Mon))
    );
    assert_eq!(
        Schedule::parse("weekly-sun"),
        Some(Schedule::WeeklyOn(Weekday::Sun))
    );
    let p = |s| Schedule::parse(s).unwrap().period_sec();
    assert_eq!(p("daily"), 86_400);
    assert_eq!(p("weekly"), 604_800);
    assert_eq!(p("weekly-fri"), 604_800);
    assert_eq!(p("monthly"), 2_678_400);
    assert_eq!(p("every:6h"), 21_600);
}

#[test]
fn is_due_thresholds() {
    let now = at(2026, 12, 15, 12, 0);
    let t = now.timestamp();
    assert_eq!(due("daily", None, now), Due::Due);
    assert_eq!(due("daily", Some(t - 82_799), now), Due::NotDue);
    assert_eq!(due("daily", Some(t - 82_800), now), Due::Due);
    assert_eq!(due("weekly", Some(t - 601_199), now), Due::NotDue);
    assert_eq!(due("weekly", Some(t - 601_200), now), Due::Due);
    assert_eq!(due("every:6h", Some(t - 21_599), now), Due::NotDue);
    assert_eq!(due("every:6h", Some(t - 21_600), now), Due::Due);
    // monthly: same month and under 28 days → not due.
    assert_eq!(
        due("monthly", Some(at(2026, 12, 1, 0, 0).timestamp()), now),
        Due::NotDue
    );
    // month changed, even one minute ago → due.
    let jan = at(2027, 1, 1, 0, 1);
    assert_eq!(
        due("monthly", Some(at(2026, 12, 31, 23, 59).timestamp()), jan),
        Due::Due
    );
    // same month but 28 days elapsed → due.
    let late = at(2026, 12, 31, 12, 0);
    assert_eq!(
        due("monthly", Some(late.timestamp() - 2_419_200), late),
        Due::Due
    );
    assert_eq!(
        due("monthly", Some(late.timestamp() - 2_419_199), late),
        Due::NotDue
    );
}

#[test]
fn clock_skew_future_stamp_is_not_due() {
    let now = at(2026, 12, 15, 12, 0);
    assert_eq!(due("daily", Some(now.timestamp() + 10), now), Due::NotDue);
}

#[test]
fn is_due_weekday() {
    let monday = at(2026, 12, 7, 9, 0);
    assert_eq!(monday.format("%u").to_string(), "1");
    let prev_monday = at(2026, 11, 30, 9, 0).timestamp();
    assert_eq!(due("weekly-mon", Some(prev_monday), monday), Due::Due);
    assert_eq!(
        due(
            "weekly-mon",
            Some(at(2026, 12, 7, 0, 5).timestamp()),
            monday
        ),
        Due::NotDue
    );
    let tuesday = at(2026, 12, 8, 9, 0);
    assert_eq!(due("weekly-mon", Some(prev_monday), tuesday), Due::NotDue);
    assert_eq!(
        due("weekly-mon", None, tuesday),
        Due::Due,
        "never run is due any day"
    );
}

#[test]
fn is_due_accepts_local_time() {
    assert_eq!(is_due("daily", None, chrono::Local::now()), Ok(Due::Due));
}

#[test]
fn invalid_checked_before_state() {
    let now = at(2026, 12, 15, 12, 0);
    assert!(is_due("hourly", None, now).is_err());
    assert!(is_due("every:0h", None, now).is_err());
}

#[test]
fn last_run_and_stamp() {
    let dir = tempfile::tempdir().unwrap();
    let tree = Tree::new(dir.path());
    assert_eq!(read_last_run(&tree, "job"), None);
    let now = at(2026, 12, 15, 12, 0);
    stamp_job_run(&tree, "job", now).unwrap();
    let file = tree.sched_state().join("job.run");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{}\n", now.timestamp())
    );
    assert_eq!(read_last_run(&tree, "job"), Some(now.timestamp()));
    // head -n1 | tr -dc 0-9: only the first line, only its digits.
    std::fs::write(&file, "17x96\r\n123\n").unwrap();
    assert_eq!(read_last_run(&tree, "job"), Some(1796));
    std::fs::write(&file, "abc\n123\n").unwrap();
    assert_eq!(read_last_run(&tree, "job"), None);
    assert!(stamp_job_run(&tree, "", now).is_err());
}
