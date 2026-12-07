//! `scheduled`: the sweep and the template kind, Rust only. The parity with
//! bash `ai-scheduled` is in `scheduled_diff.rs`.
#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::scheduled::template::job_body;
use ai_core::scheduled::{JobsOutcome, Settings};
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};
use support::sched::{Inv, Side, assert_inbox_absent, fixture, job, rust_side, template};

const DAY: &str = "2026-12-06";

#[test]
fn job_body_strips_header_run_only() {
    let c = b"## Kind: template\n## Schedule: daily\n\n##   Project: x\n## Model m\n## Runner\n\
## Agent: a\n## Permission: act\n## Routes: message\n  \t\n\
Body line\n## Kind: stays\n\n## Runner: stays\nlast";
    assert_eq!(
        String::from_utf8_lossy(&job_body(c)),
        "Body line\n## Kind: stays\n\n## Runner: stays\nlast\n"
    );
    // Case-sensitive, unlike `field`: `## kind:` ends the header run.
    assert_eq!(
        job_body(b"## kind: template\nx\n"),
        b"## kind: template\nx\n"
    );
    // A header name must end at `:`, whitespace or the end of the line.
    assert_eq!(job_body(b"## Kinds\n## Kind\nx"), b"## Kinds\n## Kind\nx\n");
    // A next-line value is body: only the heading is metadata.
    assert_eq!(job_body(b"## Project\np\n\nb\n"), b"p\n\nb\n");
    // `\r` is whitespace: a CRLF header and a CRLF blank line are dropped.
    assert_eq!(job_body(b"## Kind:\r\n\r\nA\r\n"), b"A\r\n");
    // Bytes pass through.
    assert_eq!(job_body(b"\n\xff\xfe\n"), b"\xff\xfe\n");
    assert_eq!(job_body(b""), b"");
    assert_eq!(job_body(b"## Kind: x\n\n"), b"");
}

fn read(fx: &support::launcher::Fixture, rel: &str) -> String {
    std::fs::read_to_string(fx.tasks().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn run(fx: &support::launcher::Fixture, cfg: &str, inv: Inv) -> Side {
    let (side, outcome) = rust_side(fx, cfg, &inv);
    assert_eq!(outcome, JobsOutcome::Swept, "{side:#?}");
    side
}

#[test]
fn template_renders_project_runner_body() {
    let (fx, cfg) = fixture("default_runner=fake\n");
    job(
        &fx,
        "rep.md",
        &template(
            "daily",
            "## Project: x extra\n## Model: big\n",
            "Do it.\n## Kind: kept\n",
        ),
    );
    job(&fx, "plain.md", &template("daily", "", "Plain.\n"));
    let side = run(&fx, &cfg, Inv::default());
    assert_eq!(
        read(&fx, &format!("backlog-for-review/{DAY}_rep.md")),
        "## Project\nx\n\n## Runner\nfake\n\nDo it.\n## Kind: kept\n"
    );
    assert_eq!(
        read(&fx, &format!("backlog-for-review/{DAY}_plain.md")),
        "## Runner\nfake\n\nPlain.\n"
    );
    assert_eq!(
        side.stdout,
        format!(
            "ai-scheduled: job 'plain': rendered → backlog-for-review (human review gate): <TREE>/tasks/backlog-for-review/{DAY}_plain.md\n\
ai-scheduled: job 'rep': rendered → backlog-for-review (human review gate): <TREE>/tasks/backlog-for-review/{DAY}_rep.md\n"
        )
    );
    assert_eq!(side.stderr, "");
    assert!(side.calls.is_empty());
    let stamp = format!("{}\n", support::launcher::FIXED_EPOCH);
    assert_eq!(read(&fx, "scheduled/.state/rep.run"), stamp);
    assert_eq!(read(&fx, "scheduled/.state/plain.run"), stamp);
    assert_inbox_absent(&side);
}

#[test]
fn template_minute_name_on_collision() {
    let (fx, cfg) = fixture("default_runner=fake\n");
    job(&fx, "rep.md", &template("daily", "", "Once.\n"));
    run(&fx, &cfg, Inv::default());
    // Same instant: not due, silent.
    let again = run(&fx, &cfg, Inv::default());
    assert_eq!((again.stdout.as_str(), again.stderr.as_str()), ("", ""));
    let forced = run(&fx, &cfg, Inv::force());
    let minute = format!("backlog-for-review/{DAY}_rep-09-41.md");
    assert_eq!(read(&fx, &minute), "## Runner\nfake\n\nOnce.\n");
    assert!(
        forced.stdout.ends_with(&format!("<TREE>/tasks/{minute}\n")),
        "{forced:#?}"
    );
    assert_eq!(
        read(&fx, &format!("backlog-for-review/{DAY}_rep.md")),
        "## Runner\nfake\n\nOnce.\n"
    );
    assert_inbox_absent(&forced);
}

#[test]
fn automation_auto_goes_to_inbox() {
    let (fx, cfg) = fixture("default_runner=fake\n");
    let projects = fx.tasks().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(projects.join("auto.md"), "# auto\n\n## Automation\nAUTO\n").unwrap();
    std::fs::write(projects.join("manual.md"), "## Automation: manual\n").unwrap();
    job(
        &fx,
        "a.md",
        &template("daily", "## Project: auto\n## Agent: Ops\n", "Go.\n"),
    );
    job(
        &fx,
        "m.md",
        &template("daily", "## Project: manual\n", "Wait.\n"),
    );
    job(
        &fx,
        "n.md",
        &template("daily", "## Project: none\n", "Wait.\n"),
    );
    let side = run(&fx, &cfg, Inv::default());
    assert_eq!(
        read(&fx, &format!("inbox/{DAY}_a.md")),
        "## Project\nauto\n\n## Runner\nfake\n\nGo.\n"
    );
    assert!(side.stdout.contains(&format!(
        "ai-scheduled: job 'a' (agent 'ops'): rendered → inbox (## Automation: auto — review gate bypassed): <TREE>/tasks/inbox/{DAY}_a.md\n"
    )), "{}", side.stdout);
    assert!(
        side.tree
            .contains_key(&format!("backlog-for-review/{DAY}_m.md"))
    );
    assert!(
        side.tree
            .contains_key(&format!("backlog-for-review/{DAY}_n.md"))
    );
    let inbox: Vec<_> = side
        .tree
        .keys()
        .filter(|k| k.starts_with("inbox/"))
        .collect();
    assert_eq!(inbox, [&format!("inbox/{DAY}_a.md")]);
}

/// Global Constraints, "The review gate", with Ledger Ruling 1: `inbox`
/// appears in `src/scheduled/` only in `template.rs` (the automation write)
/// and `planner.rs` (its read-only queue listing); `//` lines are ignored.
#[test]
fn scheduled_module_names_inbox_only_in_template() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/scheduled");
    let mut seen_in_template = false;
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("read src/scheduled")
        .flatten()
        .map(|e| e.path())
        .collect();
    files.sort();
    assert!(!files.is_empty());
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(path).unwrap();
        for (i, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") || !line.to_ascii_lowercase().contains("inbox") {
                continue;
            }
            match name.as_str() {
                "template.rs" => seen_in_template = true,
                "planner.rs" => {}
                _ => panic!("{}:{}: names inbox: {line}", path.display(), i + 1),
            }
        }
    }
    assert!(seen_in_template, "template.rs no longer writes to inbox?");
}

#[test]
fn settings_fall_back_like_bash() {
    let home = Path::new("/home/u");
    let s = Settings::from_config(&Config::parse("", home));
    assert_eq!(
        s,
        Settings {
            timeout_min: 30,
            timeout_min_raw: "30".into(),
            plan_ahead_max_raw: "5".into(),
            memory_lines: 40,
            brain_root: home.join("Brain"),
            mail_to: None,
            mail_reply_to: None,
            mail_cmd: "s-nail".into(),
            messages_max: 3,
            messages_max_raw: "3".into(),
            briefs_max: 2,
            briefs_max_raw: "2".into(),
        }
    );
    let s = Settings::from_config(&Config::parse(
        "scheduled_timeout_min=x\nplan_ahead_max=two\nagent_memory_lines=0\nbrain_root=/b\n\
agent_mail_to=op@example.test\nagent_mail_reply_to=r@example.test\nagent_mail_cmd=/bin/m\n\
agent_messages_max=7\nagent_briefs_max=-1\n",
        home,
    ));
    assert_eq!(
        s,
        Settings {
            timeout_min: 30,
            timeout_min_raw: "x".into(),
            plan_ahead_max_raw: "two".into(),
            memory_lines: 40,
            brain_root: "/b".into(),
            mail_to: Some("op@example.test".into()),
            mail_reply_to: Some("r@example.test".into()),
            mail_cmd: "/bin/m".into(),
            messages_max: 7,
            messages_max_raw: "7".into(),
            briefs_max: 2,
            briefs_max_raw: "2".into(),
        }
    );
}
