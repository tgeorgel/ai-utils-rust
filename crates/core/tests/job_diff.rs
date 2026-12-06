//! Job readers and schedules == bash `lib.sh`.
#[macro_use]
mod support;

use ai_core::job::*;
use ai_core::tree::Tree;
use std::path::{Path, PathBuf};
use support::bashref::call;

fn fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/jobs");
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    v.sort();
    v
}

#[test]
fn job_readers_match_bash() {
    bashref_test!();
    for f in fixtures() {
        let p = f.to_str().unwrap();
        let name = f.file_name().unwrap().to_string_lossy().into_owned();

        let out = call("runner_from_job", &[p], &[("default_runner", "dflt")]);
        let rust = runner_from_job_file(&f, Some("dflt"));
        assert_eq!(rust.is_none(), out.status == 1, "{name} runner status");
        assert_eq!(
            rust.unwrap_or_default(),
            out.stdout.trim_end_matches('\n'),
            "{name} runner"
        );

        let out = call("agent_from_job", &[p], &[]);
        assert_eq!(out.status, 0, "{name}");
        assert_eq!(
            agent_from_job_file(&f).unwrap_or_default(),
            out.stdout.trim_end_matches('\n'),
            "{name} agent"
        );

        let out = call("permission_from_job", &[p], &[]);
        match permission_from_job_file(&f) {
            Ok(perm) => {
                assert_eq!(out.status, 0, "{name} permission status");
                assert_eq!(
                    perm.as_str(),
                    out.stdout.trim_end_matches('\n'),
                    "{name} permission"
                );
            }
            Err(_) => {
                assert_eq!(out.status, 1, "{name} permission status");
                assert_eq!(out.stdout, "", "{name} permission");
            }
        }
    }
}

#[test]
fn schedule_period_matches_bash() {
    bashref_test!();
    for s in [
        "daily",
        "weekly",
        "weekly-mon",
        "weekly-sun",
        "monthly",
        "every:6h",
        "every:06h",
        "every:1h",
        "every:0h",
        "every:h",
        "every:2",
        "every:6hh",
        "hourly",
        "Daily",
        "",
    ] {
        let out = call("schedule_period_sec", &[s], &[]);
        let rust = Schedule::parse(s).map(|x| x.period_sec().to_string());
        assert_eq!(rust.is_none(), out.status != 0, "{s:?} status");
        assert_eq!(
            rust.unwrap_or_default(),
            out.stdout.trim_end_matches('\n'),
            "{s:?}"
        );
    }
}

/// bash `is_due` reads the clock itself; stamps sit far from every threshold.
#[test]
fn is_due_matches_bash() {
    bashref_test!();
    let dir = tempfile::tempdir().unwrap();
    let tree = Tree::new(dir.path());
    std::fs::create_dir_all(tree.sched_state()).unwrap();
    let td = dir.path().to_str().unwrap();
    let now = chrono::Local::now();
    let t = now.timestamp();
    let cases: &[(&str, Option<i64>)] = &[
        ("daily", None),
        ("daily", Some(t - 100)),
        ("daily", Some(t - 90_000)),
        ("weekly", Some(t - 100)),
        ("weekly", Some(t - 700_000)),
        ("every:2h", Some(t - 100)),
        ("every:2h", Some(t - 8_000)),
        ("monthly", Some(t - 100)),
        ("monthly", Some(t - 3_000_000)),
        ("weekly-mon", Some(t - 100)),
        ("weekly-tue", Some(t - 8 * 86_400)),
        ("weekly-wed", Some(t - 8 * 86_400)),
        ("weekly-thu", Some(t - 8 * 86_400)),
        ("weekly-fri", Some(t - 8 * 86_400)),
        ("weekly-sat", Some(t - 8 * 86_400)),
        ("weekly-sun", Some(t - 8 * 86_400)),
        ("weekly-mon", Some(t - 8 * 86_400)),
        ("hourly", None),
        ("every:0h", Some(t)),
    ];
    for (i, (sched, last)) in cases.iter().enumerate() {
        let slug = format!("j{i}");
        if let Some(l) = last {
            std::fs::write(
                tree.sched_state().join(format!("{slug}.run")),
                format!("{l}\n"),
            )
            .unwrap();
        }
        let out = call("is_due", &[&slug, sched], &[("TASKS_DIR", td)]);
        let rust = match is_due(sched, read_last_run(&tree, &slug), now) {
            Ok(Due::Due) => 0,
            Ok(Due::NotDue) => 1,
            Err(_) => 2,
        };
        assert_eq!(rust, out.status, "{sched} last={last:?}");
    }
}

#[test]
fn stamp_matches_bash_format() {
    bashref_test!();
    let dir = tempfile::tempdir().unwrap();
    let td = dir.path().to_str().unwrap();
    let out = call("stamp_job_run", &["b"], &[("TASKS_DIR", td)]);
    assert_eq!(out.status, 0);
    let tree = Tree::new(dir.path());
    stamp_job_run(&tree, "r", chrono::Local::now()).unwrap();
    let b = std::fs::read_to_string(tree.sched_state().join("b.run")).unwrap();
    let r = std::fs::read_to_string(tree.sched_state().join("r.run")).unwrap();
    assert!(b.ends_with('\n') && r.ends_with('\n'));
    let (b, r): (i64, i64) = (b.trim().parse().unwrap(), r.trim().parse().unwrap());
    assert!((r - b).abs() <= 2, "{b} vs {r}");
    assert_eq!(call("stamp_job_run", &[""], &[("TASKS_DIR", td)]).status, 1);
}
