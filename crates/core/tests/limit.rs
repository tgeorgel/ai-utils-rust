//! The usage-limit pause: reading a reset time, writing the marker, what
//! the cooldown readers make of it, and each provider's tiering (a limit is
//! read from a CLI-level error only, never from agent prose).

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::oneshot;
use ai_core::picker::{grader_available, runner_available};
use ai_core::providers::claude::Claude;
use ai_core::providers::codex::Codex;
use ai_core::providers::grok::Grok;
use ai_core::providers::limit::{MAX_AHEAD, UsageLimit, call_limit, parse_reset, pause_runner};
use ai_core::providers::stub::{Outcome, Stub};
use ai_core::providers::{Provider, RunRequest, load_provider};
use ai_core::scheduled::cooldown_active;
use ai_core::tree::Tree;
use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 2026-12-06 09:41:00 UTC, 10:41 in the tests' zone (UTC+1).
const NOW: i64 = 1_796_550_060;

fn at(e: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(e as u64)
}

fn epoch(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0)
        .unwrap()
        .timestamp()
}

/// UTC+1, no DST.
fn plus_one(e: i64) -> DateTime<FixedOffset> {
    DateTime::from_timestamp(e, 0)
        .unwrap()
        .with_timezone(&FixedOffset::east_opt(3600).unwrap())
}

fn parse(text: &str, now: i64) -> Option<i64> {
    parse_reset(text, at(now), &plus_one).map(epoch)
}

#[test]
fn parse_reset_table() {
    let eight_days = NOW + 8 * 86_400;
    let cases: &[(&str, Option<i64>)] = &[
        // `|<epoch>` after the limit phrase.
        (
            "Claude AI usage limit reached|1796560000",
            Some(1_796_560_000),
        ),
        // `resets <h>[:<mm>](am|pm)`, the zone ignored: today, local.
        (
            "5-hour limit reached ∙ resets 3pm",
            Some(utc(2026, 12, 6, 14, 0)),
        ),
        (
            "You've hit your session limit · resets 3:30pm (Europe/Paris)",
            Some(utc(2026, 12, 6, 14, 30)),
        ),
        // Already past 9am local (10:41): tomorrow.
        (
            "weekly limit reached ∙ resets 9am",
            Some(utc(2026, 12, 7, 8, 0)),
        ),
        ("resets 12am", Some(utc(2026, 12, 6, 23, 0))),
        // `try again at <h>:<mm> (AM|PM)`.
        (
            "You've hit your usage limit. Try again at 4:05 PM.",
            Some(utc(2026, 12, 6, 15, 5)),
        ),
        // `try again at <Mon> <d>[th], <yyyy> <h>:<mm> (AM|PM)`.
        (
            "You've hit your usage limit. Upgrade to Pro or try again at Dec 8th, 2026 4:05 PM.",
            Some(utc(2026, 12, 8, 15, 5)),
        ),
        // `try again in [N days] [N hours] [N minutes]`.
        (
            "You've hit your usage limit. Upgrade or try again in 4 days 3 hours 20 minutes.",
            Some(NOW + 4 * 86_400 + 3 * 3_600 + 20 * 60),
        ),
        ("usage limit: try again in 45 minutes", Some(NOW + 45 * 60)),
        ("usage limit: try again in 1 day", Some(NOW + 86_400)),
        ("usage limit: try again in 2 hours", Some(NOW + 7_200)),
        // Garbage: the plain cooldown.
        ("usage limit reached", None),
        ("usage limit reached, try again in a few minutes", None),
        ("resets 13pm", None),
        ("", None),
        // 30 days ahead: clamped to 8 days.
        (
            &format!("usage limit reached|{}", NOW + 30 * 86_400),
            Some(eight_days),
        ),
        ("usage limit: try again in 9 days", Some(eight_days)),
        // A past epoch: the plain cooldown.
        ("Claude AI usage limit reached|1796540000", None),
    ];
    for (text, want) in cases {
        assert_eq!(parse(text, NOW), *want, "{text:?}");
    }
    // `resets 3pm` when it is already 16:00 local: tomorrow.
    assert_eq!(
        parse("resets 3pm", utc(2026, 12, 6, 15, 0)),
        Some(utc(2026, 12, 7, 14, 0))
    );
    // `resets 3pm` at 15:00 sharp: now.
    assert_eq!(parse("resets 3pm", utc(2026, 12, 6, 14, 0)), None);
}

/// A zone that moves from UTC+1 to UTC+2 at 2027-03-28 01:00 UTC. At
/// 01:30 local (00:30 UTC), `resets 4am` is 04:00 local after the change,
/// 02:00 UTC; one pass with the offset at `now` would say 03:00 UTC.
#[test]
fn parse_reset_across_dst() {
    let change = utc(2027, 3, 28, 1, 0);
    let zone = move |e: i64| {
        let off = if e >= change { 7200 } else { 3600 };
        DateTime::from_timestamp(e, 0)
            .unwrap()
            .with_timezone(&FixedOffset::east_opt(off).unwrap())
    };
    let now = utc(2027, 3, 28, 0, 30);
    let got = parse_reset("resets 4am", at(now), &zone).map(epoch);
    assert_eq!(got, Some(utc(2027, 3, 28, 2, 0)));
    // And back: 00:30 local is before the change, 23:30 UTC the day before.
    let now = utc(2027, 3, 27, 20, 0);
    let got = parse_reset("resets 12:30am", at(now), &zone).map(epoch);
    assert_eq!(got, Some(utc(2027, 3, 27, 23, 30)));
}

// ── the marker ─────────────────────────────────────────────────────────────

fn mtime(p: &Path) -> i64 {
    epoch(fs::metadata(p).unwrap().modified().unwrap())
}

fn ctx(root: &Path, cooldown: u64) -> Ctx {
    Ctx {
        tree: Tree::new(root.join("tasks")),
        cfg: Config::parse(&format!("auth_cooldown_min={cooldown}\n"), root),
        providers_dir: None,
        home: root.to_path_buf(),
        cli_path: None,
    }
}

#[test]
fn pause_runner_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx(tmp.path(), 30);
    fs::create_dir_all(tmp.path().join("tasks")).unwrap();
    let marker = ctx.tree.cooldown_path("alpha").unwrap();
    let cooldown = Duration::from_secs(30 * 60);
    let reset = NOW + 3 * 3_600;

    // A limit with a reset: the content line, the mtime shifted.
    let limit = UsageLimit {
        reset: Some(at(reset)),
    };
    pause_runner(&marker, Some(&limit), at(NOW), cooldown).unwrap();
    assert_eq!(
        fs::read_to_string(&marker).unwrap(),
        format!("usage-limit {reset}\n")
    );
    assert_eq!(mtime(&marker), reset - 30 * 60);

    // Every cooldown reader: active until the reset, clear after it.
    let task = "# t\n\n## Runner\nalpha\n\n## Awaiting-Eval\nr.md\n";
    for (t, active) in [
        (NOW, true),
        (NOW + 3_600, true),
        (NOW + 2 * 3_600 + 50 * 60, true),
        (reset - 1, true),
        (reset, false),
        (reset + 60, false),
    ] {
        assert_eq!(
            !runner_available(&ctx, "alpha", at(t)),
            active,
            "picker at {t}"
        );
        assert_eq!(
            !grader_available(&ctx, task, at(t)),
            active,
            "grader at {t}"
        );
        assert_eq!(
            cooldown_active(&ctx, "alpha", at(t)),
            active,
            "scheduled at {t}"
        );
    }
    assert!(runner_available(&ctx, "beta", at(NOW)));

    // An auth pause afterwards: empty content, a plain cooldown from now.
    let later = NOW + 600;
    pause_runner(&marker, None, at(later), cooldown).unwrap();
    assert_eq!(fs::read(&marker).unwrap(), b"");
    assert_eq!(mtime(&marker), later);
    assert!(!runner_available(&ctx, "alpha", at(later + 29 * 60)));
    assert!(runner_available(&ctx, "alpha", at(later + 30 * 60)));

    // No reset time: `usage-limit -`, a plain cooldown.
    pause_runner(
        &marker,
        Some(&UsageLimit { reset: None }),
        at(NOW),
        cooldown,
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&marker).unwrap(), "usage-limit -\n");
    assert_eq!(mtime(&marker), NOW);

    // A reset in the past: the same.
    let past = UsageLimit {
        reset: Some(at(NOW - 60)),
    };
    pause_runner(&marker, Some(&past), at(NOW), cooldown).unwrap();
    assert_eq!(fs::read_to_string(&marker).unwrap(), "usage-limit -\n");
    assert_eq!(mtime(&marker), NOW);

    // 30 days ahead: clamped to 8 days.
    let far = UsageLimit {
        reset: Some(at(NOW + 30 * 86_400)),
    };
    pause_runner(&marker, Some(&far), at(NOW), cooldown).unwrap();
    let clamped = NOW + 8 * 86_400;
    assert_eq!(
        fs::read_to_string(&marker).unwrap(),
        format!("usage-limit {clamped}\n")
    );
    assert_eq!(mtime(&marker), clamped - 30 * 60);

    // A marker that is a directory: only its mtime, as `touch`.
    let dir_marker = ctx.tree.cooldown_path("gamma").unwrap();
    fs::create_dir(&dir_marker).unwrap();
    pause_runner(&dir_marker, Some(&limit), at(NOW), cooldown).unwrap();
    assert_eq!(mtime(&dir_marker), reset - 30 * 60);
}

// ── tiering ────────────────────────────────────────────────────────────────

struct Captures {
    dir: tempfile::TempDir,
}

impl Captures {
    fn new() -> Self {
        Captures {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    /// The JSON (stdout) and err captures, holding `json` and `err`.
    fn pair(&self, json: &str, err: &str) -> (PathBuf, PathBuf) {
        let (j, e) = (self.dir.path().join("json"), self.dir.path().join("err"));
        fs::write(&j, json).unwrap();
        fs::write(&e, err).unwrap();
        (j, e)
    }
}

fn limit_of(p: &dyn Provider, json: &str, err: &str) -> Option<UsageLimit> {
    let c = Captures::new();
    let (j, e) = c.pair(json, err);
    p.usage_limit(&j, &e, at(NOW), &plus_one)
}

/// The limit a site sees: [`call_limit`], gated on how the call ended.
fn call_of(p: &dyn Provider, rc: i32, json: &str, err: &str) -> Option<Option<i64>> {
    let c = Captures::new();
    let (j, e) = c.pair(json, err);
    call_limit(p, rc, &j, &e, at(NOW), &plus_one).map(|l| l.reset.map(epoch))
}

fn reset_of(p: &dyn Provider, json: &str, err: &str) -> Option<Option<i64>> {
    limit_of(p, json, err).map(|l| l.reset.map(epoch))
}

fn auth_of(p: &dyn Provider, json: &str, err: &str) -> bool {
    let c = Captures::new();
    let (j, e) = c.pair(json, err);
    p.is_auth_failure(&j) || p.is_auth_failure(&e)
}

#[test]
fn claude_limit_tiering() {
    let p = Claude::new(None);
    let ok = r#"{"type":"result","is_error":false,"result":"done"}"#;
    // Each pattern, from stderr.
    for (err, reset) in [
        (
            "Claude AI usage limit reached|1796560000\n",
            Some(1_796_560_000),
        ),
        (
            "5-hour limit reached ∙ resets 3pm\n",
            Some(utc(2026, 12, 6, 14, 0)),
        ),
        ("weekly limit reached\n", None),
        ("Session limit reached\n", None),
        ("You've hit your limit\n", None),
        (
            "You’ve hit your weekly limit · resets 3pm\n",
            Some(utc(2026, 12, 6, 14, 0)),
        ),
        ("YOU'VE HIT YOUR USAGE LIMIT\n", None),
    ] {
        assert_eq!(reset_of(&p, "", err), Some(reset), "stderr {err:?}");
        // Beside a completed result: a limit only if the call failed.
        assert_eq!(call_of(&p, 0, ok, err), None, "stderr {err:?}, rc 0");
        assert_eq!(call_of(&p, 1, ok, err), Some(reset), "stderr {err:?}, rc 1");
        // No response text: a limit even with status 0.
        assert_eq!(
            call_of(&p, 0, "", err),
            Some(reset),
            "stderr {err:?}, empty"
        );
    }
    // From `.result`, only when `.is_error` is true.
    let error =
        r#"{"type":"result","is_error":true,"result":"Claude AI usage limit reached|1796560000"}"#;
    assert_eq!(reset_of(&p, error, ""), Some(Some(1_796_560_000)));
    // The envelope is the CLI's own error: not completed, at any status.
    assert_eq!(call_of(&p, 0, error, ""), Some(Some(1_796_560_000)));
    assert_eq!(call_of(&p, 1, error, ""), Some(Some(1_796_560_000)));
    // An `is_error: false` result quoting the limit, at rc 0: completed.
    let quoted =
        r#"{"type":"result","is_error":false,"result":"Claude AI usage limit reached|1796560000"}"#;
    assert_eq!(call_of(&p, 0, quoted, ""), None);
    // The same text in a completed result: no.
    for json in [
        r#"{"type":"result","is_error":false,"result":"Claude AI usage limit reached|1796560000"}"#,
        r#"{"type":"result","result":"The log shows: usage limit reached, then HTTP 429."}"#,
        r#"{"type":"result","is_error":"true","result":"usage limit reached"}"#,
        // Not JSON: never read as an error envelope.
        "usage limit reached\n",
        r#"{"type":"result","is_error":true,"result":"usage limit reached""#,
    ] {
        assert_eq!(limit_of(&p, json, ""), None, "{json}");
    }
    // Nothing at all.
    assert_eq!(limit_of(&p, "", ""), None);
    let c = Captures::new();
    let missing = c.dir.path().join("missing");
    assert_eq!(p.usage_limit(&missing, &missing, at(NOW), &plus_one), None);
    // Auth and a limit together: both report; the call sites check auth
    // first (`oneshot_auth_wins`, and each site's branch order).
    assert!(auth_of(&p, "", "API Error: 401\nusage limit reached\n"));
    assert!(limit_of(&p, "", "API Error: 401\nusage limit reached\n").is_some());
}

#[test]
fn grok_limit_tiering() {
    let p = Grok::new(None);
    // Each pattern, from stderr.
    for err in [
        "Error: usage limit exceeded\n",
        "Error: rate limited by upstream\n",
        "rate-limit exceeded\n",
        "ratelimit reached\n",
        "HTTP 429 Too Many Requests\n",
        "429\n",
    ] {
        assert_eq!(reset_of(&p, "", err), Some(None), "stderr {err:?}");
    }
    assert!(limit_of(&p, "", "status 4290\n").is_none());
    // A completed answer beside a recovered limit on stderr: kept.
    let done = r#"{"text":"All done."}"#;
    for err in [
        "HTTP 429 Too Many Requests\n",
        "Error: rate limited by upstream\n",
    ] {
        assert_eq!(call_of(&p, 0, done, err), None, "stderr {err:?}, rc 0");
        assert_eq!(
            call_of(&p, 1, done, err),
            Some(None),
            "stderr {err:?}, rc 1"
        );
    }
    // From the JSON only when `.text` is empty.
    let empty = r#"{"text":"","error":"usage limit reached, try again in 2 hours"}"#;
    assert_eq!(reset_of(&p, empty, ""), Some(Some(NOW + 7_200)));
    let none = r#"{"error":"429 rate limited"}"#;
    assert_eq!(reset_of(&p, none, ""), Some(None));
    // A completed `.text` quoting a limit phrase: no limit.
    for json in [
        r#"{"text":"The upstream returned 429 and said usage limit reached."}"#,
        r#"{"text":"rate limited (429)","result":""}"#,
        // Not JSON: never read as an empty `.text`.
        "usage limit reached\n",
        r#"{"text":"","error":"usage limit""#,
    ] {
        assert_eq!(limit_of(&p, json, ""), None, "{json}");
    }
    // The auth corpus keeps grok.sh's quirk: its envelope test reads
    // `.result`, so a completed `.text` quoting HTTP 401 IS auth.
    assert!(auth_of(&p, r#"{"text":"The API said HTTP 401."}"#, ""));
    assert!(!auth_of(&p, r#"{"text":"The API said 429."}"#, ""));
}

fn events(lines: &[&str]) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

#[test]
fn codex_limit_tiering() {
    let p = Codex::new(None);
    let started = r#"{"type":"turn.started"}"#;
    // `error` and `turn.failed` messages.
    let err_event = events(&[
        started,
        r#"{"type":"error","message":"You've hit your usage limit. Upgrade to Pro or try again in 4 days 3 hours 20 minutes."}"#,
    ]);
    assert_eq!(
        reset_of(&p, &err_event, ""),
        Some(Some(NOW + 4 * 86_400 + 3 * 3_600 + 20 * 60))
    );
    let failed = events(&[
        started,
        r#"{"type":"turn.failed","error":{"message":"rate limit reached"}}"#,
    ]);
    assert_eq!(reset_of(&p, &failed, ""), Some(None));
    let curly = events(&[r#"{"type":"error","message":"You’ve hit your weekly limit."}"#]);
    assert_eq!(reset_of(&p, &curly, ""), Some(None));
    // Plain stderr.
    assert_eq!(reset_of(&p, "", "ERROR: usage limit reached\n"), Some(None));
    // …beside an agent message of a call that completed: kept.
    let answered = events(&[
        started,
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"Done."}}"#,
        r#"{"type":"turn.completed","usage":{}}"#,
    ]);
    let warn = "ERROR: usage limit reached\n";
    assert_eq!(call_of(&p, 0, &answered, warn), None);
    assert_eq!(call_of(&p, 1, &answered, warn), Some(None));
    // A truncated stream: its complete error lines still count…
    let truncated = format!(
        "{}{}",
        events(&[r#"{"type":"error","message":"usage limit reached"}"#]),
        r#"{"type":"item.comp"#
    );
    assert_eq!(reset_of(&p, &truncated, ""), Some(None));
    // …but no other event, ever.
    let prose = [
        events(&[
            started,
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"The vendor said: usage limit reached (429)."}}"#,
            r#"{"type":"turn.completed","usage":{}}"#,
        ]),
        events(&[
            started,
            r#"{"type":"item.completed","item":{"type":"command_execution","command":"grep","aggregated_output":"You've hit your usage limit\nrate limit reached\n"}}"#,
            r#"{"type":"turn.completed","usage":{}}"#,
        ]),
        format!(
            "{}{}",
            events(&[
                r#"{"type":"item.completed","item":{"type":"agent_message","text":"usage limit reached"}}"#
            ]),
            r#"{"type":"turn.comp"#
        ),
        "usage limit reached, said the agent\n".to_owned(),
    ];
    for json in &prose {
        assert_eq!(limit_of(&p, json, ""), None, "{json}");
    }
    // Auth and a limit in one error: auth wins at the sites.
    let both = events(&[r#"{"type":"error","message":"401 Unauthorized; usage limit"}"#]);
    assert!(auth_of(&p, &both, ""));
    assert!(limit_of(&p, &both, "").is_some());
}

// ── the shell provider and the stub ────────────────────────────────────────

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/providers")
}

#[test]
fn shell_provider_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = Config::parse(&format!("stub_dir={}\n", tmp.path().display()), tmp.path());
    let p = load_provider("script", Some(&fixtures()), &cfg, None).unwrap();
    let c = Captures::new();
    let (j, e) = c.pair("STUB-RESULT\nhi\n", "");
    assert_eq!(p.usage_limit(&j, &e, at(NOW), &plus_one), None);
    let reset = NOW + 3_600;
    fs::write(&e, format!("STUB-LIMIT {reset}\n")).unwrap();
    assert_eq!(
        p.usage_limit(&j, &e, at(NOW), &plus_one),
        Some(UsageLimit {
            reset: Some(at(reset))
        })
    );
    // No epoch printed: no reset time. A past one: the same.
    fs::write(&e, "STUB-LIMIT \n").unwrap();
    assert_eq!(
        p.usage_limit(&j, &e, at(NOW), &plus_one),
        Some(UsageLimit { reset: None })
    );
    fs::write(&e, format!("STUB-LIMIT {}\n", NOW - 5)).unwrap();
    assert_eq!(
        p.usage_limit(&j, &e, at(NOW), &plus_one),
        Some(UsageLimit { reset: None })
    );
    // An epoch too large for a time (u64::MAX): far ahead, so clamped to
    // MAX_AHEAD; never a panic.
    fs::write(&e, "STUB-LIMIT 18446744073709551615\n").unwrap();
    assert_eq!(
        p.usage_limit(&j, &e, at(NOW), &plus_one),
        Some(UsageLimit {
            reset: Some(at(NOW + MAX_AHEAD.as_secs() as i64))
        })
    );
    // The JSON capture is asked too.
    fs::write(&e, "").unwrap();
    fs::write(&j, format!("STUB-LIMIT {reset}\n")).unwrap();
    assert!(p.usage_limit(&j, &e, at(NOW), &plus_one).is_some());

    // A provider without `ai_usage_limit` never reports one, silently.
    let p = load_provider("stub", Some(&fixtures()), &cfg, None).unwrap();
    assert_eq!(p.usage_limit(&j, &e, at(NOW), &plus_one), None);
}

/// `ai_run` of `script.sh` with a `limit=` line writes the marker line
/// `ai_usage_limit` reads into the err capture.
#[test]
fn script_sh_limit_line() {
    let tmp = tempfile::tempdir().unwrap();
    let stub_dir = tmp.path().join("script");
    fs::create_dir_all(stub_dir.join("responses")).unwrap();
    let reset = NOW + 3_600;
    fs::write(
        stub_dir.join("responses/1"),
        format!("rc=1\nstderr=boom\nlimit={reset}\nbody\n"),
    )
    .unwrap();
    fs::write(stub_dir.join("responses/2"), "rc=0\nlimit=\n").unwrap();
    let cfg = Config::parse(&format!("stub_dir={}\n", stub_dir.display()), tmp.path());
    let p = load_provider("script", Some(&fixtures()), &cfg, None).unwrap();
    let req = RunRequest {
        prompt: "x".into(),
        model: String::new(),
        workdir: None,
        timeout: Duration::from_secs(5),
        json_out: tmp.path().join("json"),
        err_out: tmp.path().join("err"),
        env: Vec::new(),
    };
    assert_eq!(p.run(&req).unwrap(), 1);
    assert_eq!(
        fs::read_to_string(&req.err_out).unwrap(),
        format!("boom\nSTUB-LIMIT {reset}\n")
    );
    assert_eq!(p.json_text(&req.json_out), "body");
    assert_eq!(
        p.usage_limit(&req.json_out, &req.err_out, at(NOW), &plus_one),
        Some(UsageLimit {
            reset: Some(at(reset))
        })
    );
    assert_eq!(p.run(&req).unwrap(), 0);
    assert_eq!(fs::read_to_string(&req.err_out).unwrap(), "STUB-LIMIT \n");
    assert_eq!(
        p.usage_limit(&req.json_out, &req.err_out, at(NOW), &plus_one),
        Some(UsageLimit { reset: None })
    );
}

#[test]
fn stub_outcome_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let reset = NOW + 600;
    let stub = Stub::scripted(vec![Outcome::Limit(Some(reset)), Outcome::Limit(None)]);
    let req = RunRequest {
        prompt: "x".into(),
        model: String::new(),
        workdir: None,
        timeout: Duration::from_secs(5),
        json_out: tmp.path().join("json"),
        err_out: tmp.path().join("err"),
        env: Vec::new(),
    };
    assert_eq!(stub.run(&req).unwrap(), 1);
    assert_eq!(
        stub.usage_limit(&req.json_out, &req.err_out, at(NOW), &plus_one),
        Some(UsageLimit {
            reset: Some(at(reset))
        })
    );
    assert!(!stub.is_auth_failure(&req.err_out));
    assert_eq!(stub.run(&req).unwrap(), 1);
    assert_eq!(
        stub.usage_limit(&req.json_out, &req.err_out, at(NOW), &plus_one),
        Some(UsageLimit { reset: None })
    );
    // The largest epoch the line can hold: clamped, never a panic.
    fs::write(&req.err_out, "STUB-LIMIT 18446744073709551615\n").unwrap();
    assert_eq!(
        stub.usage_limit(&req.json_out, &req.err_out, at(NOW), &plus_one),
        Some(UsageLimit {
            reset: Some(at(NOW + MAX_AHEAD.as_secs() as i64))
        })
    );
}

/// The one-shot call reports a limit, and an auth hit wins over one.
#[test]
fn oneshot_auth_wins() {
    let reset = NOW + 600;
    let stub = Stub::scripted(vec![
        Outcome::Limit(Some(reset)),
        Outcome::Exit(1, format!("STUB-AUTH-FAIL\nSTUB-LIMIT {reset}\n")),
    ]);
    let a = oneshot::call(
        &stub,
        "q".into(),
        String::new(),
        Duration::from_secs(5),
        &|| at(NOW),
        &plus_one,
    )
    .unwrap();
    assert!(!a.auth);
    assert_eq!(
        a.limit,
        Some(UsageLimit {
            reset: Some(at(reset))
        })
    );
    let a = oneshot::call(
        &stub,
        "q".into(),
        String::new(),
        Duration::from_secs(5),
        &|| at(NOW),
        &plus_one,
    )
    .unwrap();
    assert!(a.auth);
    assert_eq!(a.limit, None);
}
