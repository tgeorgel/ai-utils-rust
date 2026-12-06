use ai_core::config::{Config, config_path_from, tasks_dir_from};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const HOME: &str = "/home/u";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/config")
        .join(name)
}

fn parse(text: &str) -> Config {
    Config::parse(text, Path::new(HOME))
}

#[test]
fn defaults_when_missing() {
    let c = Config::load_with_home(Path::new("/nonexistent/aiu/config"), Path::new(HOME));
    assert!(c.warnings.is_empty());
    assert_eq!(c.max_retries(), 3);
    assert_eq!(c.auth_cooldown_min(), 30);
    assert_eq!(c.task_timeout_min(), 45);
    assert_eq!(c.project_lock_wait_min(), 60);
    assert_eq!(c.test_timeout_min_raw(), "20");
    assert_eq!(c.test_timeout_sec(), 1200);
    assert_eq!(c.eval_timeout_min(), 45);
    assert_eq!(c.precondition_timeout_sec(), 30);
    assert!(c.review_proposals());
    assert_eq!(c.propose_timeout_min(), 10);
    assert!(c.suggest_enabled());
    assert_eq!(c.suggest_max_raw(), "3");
    assert_eq!(c.brief_timeout_min(), 45);
    assert!(c.scheduled_enabled());
    assert_eq!(c.scheduled_timeout_min(), 30);
    assert_eq!(c.plan_ahead_max(), 5);
    assert_eq!(c.agent_memory_lines(), 40);
    assert_eq!(c.default_runner(), None);
    assert_eq!(c.default_model(), None);
    assert_eq!(c.eval_runner(), None);
    assert_eq!(c.eval_model(), None);
    assert_eq!(c.agents_root(), None);
    assert_eq!(c.agent_mail_to(), None);
    assert_eq!(c.brain_root(), PathBuf::from("/home/u/Brain"));
}

#[test]
fn parses_example() {
    let example =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/config.example");
    let c = Config::load_with_home(&example, Path::new(HOME));
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    assert_eq!(c.default_runner().as_deref(), Some("claude"));
    assert_eq!(c.brain_root(), PathBuf::from("/home/u/Brain"));
    assert_eq!(c.max_retries(), 3);
}

#[test]
fn quotes_and_home() {
    let c = Config::load_with_home(&fixture("quotes.conf"), Path::new(HOME));
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    assert_eq!(c.get("a"), Some("x y"));
    assert_eq!(c.get("b"), Some("z"));
    assert_eq!(c.get("c"), Some("/home/u/p"));
    assert_eq!(c.get("d"), Some("/home/u/q"));
    assert_eq!(c.get("e"), Some("/home/u/r"));
    assert_eq!(c.get("f"), Some("$HOME/s"), "single quotes are literal");
    assert_eq!(c.get("g"), Some("1"));
    assert_eq!(c.get("h"), Some(""));
}

#[test]
fn tilde_not_expanded_in_double_quotes() {
    assert_eq!(parse("a=\"~/p\"\n").get("a"), Some("~/p"));
}

#[test]
fn last_duplicate_wins() {
    assert_eq!(parse("max_retries=1\nmax_retries=7\n").max_retries(), 7);
}

#[test]
fn empty_value_means_default() {
    // Every bash use is ${key:-default}: an empty value falls back.
    let c = parse("max_retries=\ndefault_runner=\nbrain_root=\nscheduled_enabled=\n");
    assert_eq!(c.max_retries(), 3);
    assert_eq!(c.default_runner(), None);
    assert_eq!(c.brain_root(), PathBuf::from("/home/u/Brain"));
    assert!(c.scheduled_enabled());
}

#[test]
fn zero_is_valid_for_plain_numbers() {
    assert_eq!(parse("max_retries=0\n").max_retries(), 0);
}

#[test]
fn non_numeric_falls_back_to_default() {
    assert_eq!(parse("task_timeout_min=soon\n").task_timeout_min(), 45);
}

#[test]
fn agent_memory_lines_fallback() {
    assert_eq!(parse("agent_memory_lines=abc\n").agent_memory_lines(), 40);
    assert_eq!(parse("agent_memory_lines=0\n").agent_memory_lines(), 40);
    assert_eq!(parse("agent_memory_lines=12\n").agent_memory_lines(), 12);
}

#[test]
fn eval_timeout_falls_back_to_task_timeout() {
    assert_eq!(parse("task_timeout_min=9\n").eval_timeout_min(), 9);
    assert_eq!(
        parse("task_timeout_min=9\neval_timeout_min=4\n").eval_timeout_min(),
        4
    );
}

/// Quirk: ai-task tests `[ "$REVIEW_PROPOSALS" = 1 ]` and `[ "$SUGGEST_ENABLED" = "1" ]`:
/// anything but exactly `1` disables.
#[test]
fn quirk_enabled_only_when_exactly_one() {
    let c = parse("review_proposals=true\nsuggest_enabled=yes\n");
    assert!(!c.review_proposals());
    assert!(!c.suggest_enabled());
}

/// Quirk: ai-scheduled exits only on `[ "$SCHEDULED_ENABLED" = "0" ]`:
/// `false` still means enabled.
#[test]
fn quirk_scheduled_disabled_only_when_exactly_zero() {
    assert!(parse("scheduled_enabled=false\n").scheduled_enabled());
    assert!(!parse("scheduled_enabled=0\n").scheduled_enabled());
}

#[test]
fn unknown_line_warns_never_executes() {
    let _ = std::fs::remove_file("/tmp/aiu-pwned");
    let c = Config::load_with_home(&fixture("unsafe.conf"), Path::new(HOME));
    assert!(!Path::new("/tmp/aiu-pwned").exists());
    assert_eq!(c.get("ok"), Some("1"));
    for key in ["X", "Y", "Z", "W", "V"] {
        assert_eq!(c.get(key), None, "{key}");
    }
    assert_eq!(c.warnings.len(), 5, "{:?}", c.warnings);
    for (w, line) in c.warnings.iter().zip(2..) {
        assert_eq!(w, &format!("config:{line}: not understood, ignored"));
    }
}

#[test]
fn iter_lists_every_key() {
    let c = parse("b=2\na=1\n");
    assert_eq!(c.iter().collect::<Vec<_>>(), vec![("a", "1"), ("b", "2")]);
}

#[test]
fn env_overrides() {
    let c = parse("tasks_dir=/y\n");
    let home = Path::new(HOME);
    assert_eq!(
        tasks_dir_from(Some(OsString::from("/x")), &c, home),
        PathBuf::from("/x")
    );
    assert_eq!(tasks_dir_from(None, &c, home), PathBuf::from("/y"));
    assert_eq!(
        tasks_dir_from(Some(OsString::new()), &c, home),
        PathBuf::from("/y")
    );
    assert_eq!(
        tasks_dir_from(None, &parse(""), home),
        PathBuf::from("/home/u/tasks")
    );
}

#[test]
fn config_path_env_then_default() {
    let home = Path::new(HOME);
    assert_eq!(
        config_path_from(Some(OsString::from("/c")), home),
        PathBuf::from("/c")
    );
    assert_eq!(
        config_path_from(None, home),
        PathBuf::from("/home/u/.config/ai-utils/config")
    );
}

/// `case "$PRECONDITION_TIMEOUT_SEC" in ''|*[!0-9]*|0) ...=30`: 0 would mean
/// no limit. `00` also reads as 30 here (bash keeps it: a safe departure).
#[test]
fn precondition_timeout_is_never_unbounded() {
    for v in ["0", "00", "", "abc", "-5", "1.5"] {
        let c = parse(&format!("precondition_timeout_sec={v}\n"));
        assert_eq!(c.precondition_timeout_sec(), 30, "{v:?}");
    }
    assert_eq!(
        parse("precondition_timeout_sec=7\n").precondition_timeout_sec(),
        7
    );
}

/// `$SUGGEST_MAX` as written: the suggester puts it in its prompt and
/// compares with `[ -ge ]`, so `01` and `abc` stay as they are; empty is the
/// default.
#[test]
fn suggest_max_is_raw_text() {
    assert_eq!(parse("suggest_max=01\n").suggest_max_raw(), "01");
    assert_eq!(parse("suggest_max=abc\n").suggest_max_raw(), "abc");
    assert_eq!(parse("suggest_max=\n").suggest_max_raw(), "3");
}
