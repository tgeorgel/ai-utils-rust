//! `reference/ai-utils/tests/test_ask.sh`, ported group by group onto
//! `ask::run` with the scriptable `stub` provider (its auth failure is the
//! `STUB-AUTH-FAIL` pattern): same tree, same questions, same assertions.

#[macro_use]
mod support;

use ai_core::ask::{USAGE, prompt};
use std::process::Command;
use std::time::SystemTime;
use support::ask::{Ax, BASE, Inv, assert_untouched, rust_side, rust_side_counting, shell_tree};
use support::sched::fixed_now;

fn fixture() -> Ax {
    let ax = Ax::new(BASE);
    shell_tree(&ax);
    ax
}

const ANSWER: &str = "It ran on 2026-10-05.\n";

#[test]
fn listing_counts_routines() {
    let ax = fixture();
    let s = assert_untouched(&ax, "listing", || rust_side(&ax, &Inv::list()));
    assert_eq!(s.status, 0, "{s:?}");
    let re =
        regex::Regex::new(r"(?m)^  mail +2 routine\(s\), 1 published +Customer mail into briefs$")
            .unwrap();
    assert!(re.is_match(&s.out()), "{}", s.out());
    let re = regex::Regex::new(r"(?m)^  idle +0 routine\(s\), 0 published").unwrap();
    assert!(re.is_match(&s.out()), "{}", s.out());
    assert!(
        s.out()
            .ends_with("\nAsk one with: ai-ask AGENT \"your question\"\n"),
        "{}",
        s.out()
    );
    assert!(s.calls.is_empty(), "listing must make no call");
}

#[test]
fn refusals_exit_2_no_call() {
    let ax = fixture();
    for (agent, words, line) in [
        (
            "nosuch",
            &["hi"][..],
            "ai-ask: no agent 'nosuch' in <TREE>/agents (run ai-ask to list them)\n",
        ),
        (
            "../mail",
            &["hi"][..],
            "ai-ask: '../mail' is not an agent name\n",
        ),
        ("-x", &["hi"][..], "ai-ask: '-x' is not an agent name\n"),
        ("A", &["hi"][..], "ai-ask: 'A' is not an agent name\n"),
    ] {
        let s = assert_untouched(&ax, agent, || rust_side(&ax, &Inv::ask(agent, words)));
        assert_eq!(s.status, 2, "{agent}: {s:?}");
        assert_eq!(s.err(), line);
        assert_eq!(s.out(), "");
    }
    // No question: the line, then the usage, on stderr.
    let s = assert_untouched(&ax, "no question", || {
        rust_side(&ax, &Inv::ask("mail", &[]))
    });
    assert_eq!(s.status, 2, "{s:?}");
    assert_eq!(s.err(), format!("ai-ask: no question for 'mail'\n{USAGE}"));
    assert_eq!(s.out(), "");
    assert!(s.calls.is_empty(), "refusals must make no call");
}

#[test]
fn context_shows_published_copy() {
    let ax = fixture();
    let s = assert_untouched(&ax, "--context", || rust_side(&ax, &Inv::context("mail")));
    assert_eq!(s.status, 0, "{s:?}");
    let ctx = s.out();
    for want in [
        "CHARTER-BODY",
        "DEFINITION-PUBLISHED",
        "DEFINITION-WEEKLY",
        "REPORT-BODY",
        "SNAPSHOT-START",
        "Status: published; last run 2026-10-05 20:13",
        "Status: NOT published",
        "signal=yes | messages=2, briefs=b1",
        "[truncated: 4000 of",
    ] {
        assert!(ctx.contains(want), "context lacks '{want}':\n{ctx}");
    }
    assert!(
        !ctx.contains("DEFINITION-DRAFT"),
        "a published routine must show its published copy"
    );
    assert!(s.calls.is_empty(), "--context must make no call");
}

#[test]
fn question_by_argument_and_stdin() {
    let ax = fixture();
    ax.answer(0, None, ANSWER);
    let inv = Inv::ask("mail", &["when", "did", "you", "last", "find", "something"]);
    let s = assert_untouched(&ax, "question", || rust_side(&ax, &inv));
    assert_eq!(s.status, 0, "{s:?}");
    assert_eq!(s.out(), "It ran on 2026-10-05.\n");
    assert_eq!(s.calls.len(), 1, "one question must be one call");
    let p = String::from_utf8_lossy(&s.calls[0].prompt.0).into_owned();
    assert!(
        p.contains("QUESTION: when did you last find something"),
        "{p}"
    );
    assert!(p.contains("CHARTER-BODY"));
    assert!(p.contains("using ONLY this material"));
    // The call: an empty directory, the model alias of an unset ask_model,
    // five minutes.
    assert_eq!(s.calls[0].args, ["", "<WORKDIR>", "300"]);
    assert_eq!(s.calls[0].workdir, "");

    ax.answer(0, None, ANSWER);
    let inv = Inv::ask("mail", &[]).stdin("what is overdue\n");
    let s = rust_side(&ax, &inv);
    assert_eq!(s.status, 0, "{s:?}");
    let p = String::from_utf8_lossy(&s.calls[1].prompt.0).into_owned();
    assert!(
        p.contains("QUESTION: what is overdue\n"),
        "stdin question not used"
    );
}

#[test]
fn failures_exit_1_write_nothing() {
    let ax = fixture();
    ax.answer(0, Some("STUB-AUTH-FAIL"), "");
    let s = assert_untouched(&ax, "auth", || rust_side(&ax, &Inv::ask("mail", &["hi"])));
    assert_eq!(s.status, 1, "{s:?}");
    assert_eq!(s.err(), "ai-ask: auth failure on runner 'stub'\n");
    assert!(!ax.path("tasks/.auth-cooldown-stub").exists());

    ax.answer(0, None, "");
    let s = assert_untouched(&ax, "empty", || rust_side(&ax, &Inv::ask("mail", &["hi"])));
    assert_eq!(s.status, 1, "{s:?}");
    assert_eq!(s.err(), "ai-ask: empty answer (exit 0)\n");

    ax.answer(124, None, "partial\n");
    let s = assert_untouched(&ax, "124", || rust_side(&ax, &Inv::ask("mail", &["hi"])));
    assert_eq!(s.status, 1, "{s:?}");
    assert_eq!(s.err(), "ai-ask: no answer within 5m\n");
    assert_eq!(s.out(), "");
}

/// A usage limit (the stub's `limit=` line, read by its `ai_usage_limit`):
/// the reset in local time, or none given; exit 1 as on auth; no marker.
/// An auth hit beside a limit reads as auth.
#[test]
fn usage_limit_exits_1_writes_no_marker() {
    let ax = fixture();
    let fixed = support::launcher::FIXED_EPOCH;
    // 09:41 UTC + 3 h 19 min = 13:00.
    let reset = fixed + 3 * 3_600 + 19 * 60;
    let inv = Inv::ask("mail", &["hi"]).now(fixed_now());
    for (rc, stderr, body, line) in [
        (
            1,
            None,
            format!("limit={reset}\n"),
            "ai-ask: runner 'stub' hit its usage limit (resets 13:00)\n",
        ),
        (
            1,
            None,
            "limit=\n".to_owned(),
            "ai-ask: runner 'stub' hit its usage limit (no reset time given)\n",
        ),
        (
            1,
            Some("STUB-AUTH-FAIL"),
            format!("limit={reset}\n"),
            "ai-ask: auth failure on runner 'stub'\n",
        ),
    ] {
        ax.answer(rc, stderr, body);
        let s = assert_untouched(&ax, line, || rust_side(&ax, &inv));
        assert_eq!(s.status, 1, "{s:?}");
        assert_eq!(s.err(), line);
        assert_eq!(s.out(), "");
        assert!(!ax.path("tasks/.auth-cooldown-stub").exists());
    }
}

/// The cooldown is judged against the injected clock: a marker stamped at
/// a fixed instant pauses the runner 29 minutes later (30 configured),
/// not 31 minutes later.
#[test]
fn cooldown_runner_not_called() {
    let ax = fixture();
    let marker = ax.put("tasks/.auth-cooldown-stub", "");
    let stamp = fixed_now();
    std::fs::File::options()
        .write(true)
        .open(&marker)
        .unwrap()
        .set_modified(SystemTime::from(stamp))
        .unwrap();
    let inv = Inv::ask("mail", &["hi"]).now(stamp + chrono::Duration::minutes(29));
    let s = assert_untouched(&ax, "cooldown", || rust_side(&ax, &inv));
    assert_eq!(s.status, 1, "{s:?}");
    assert!(
        s.calls.is_empty(),
        "a runner in cooldown must not be called"
    );
    assert_eq!(
        s.err(),
        "ai-ask: runner 'stub' is in auth cooldown, try again later\n"
    );
    ax.answer(0, None, ANSWER);
    let inv = Inv::ask("mail", &["hi"]).now(stamp + chrono::Duration::minutes(31));
    let s = rust_side(&ax, &inv);
    assert_eq!(s.status, 0, "{s:?}");
    assert_eq!(
        s.calls.len(),
        1,
        "a lapsed cooldown must not pause the runner"
    );
}

/// Stdin is read only where bash runs `QUESTION=$(cat)`: never on the
/// listing, a name refusal, a missing charter, `--context`, or a question
/// given by argument (an open pipe would hang the CLI there).
#[test]
fn stdin_read_only_where_bash_reads_it() {
    let ax = fixture();
    ax.answer(0, None, ANSWER);
    let piped = |inv: Inv| inv.stdin("from stdin\n");
    for (what, inv, status) in [
        ("listing", piped(Inv::list()), 0),
        ("name refusal", piped(Inv::ask("A", &[])), 2),
        ("missing charter", piped(Inv::ask("nosuch", &[])), 2),
        ("--context", piped(Inv::context("mail")), 0),
        ("question by argument", piped(Inv::ask("mail", &["hi"])), 0),
    ] {
        let (s, reads) = rust_side_counting(&ax, &inv);
        assert_eq!(s.status, status, "{what}: {s:?}");
        assert_eq!(reads, 0, "{what}: stdin was read");
    }
    ax.answer(0, None, ANSWER);
    let (s, reads) = rust_side_counting(&ax, &piped(Inv::ask("mail", &[])));
    assert_eq!((s.status, reads), (0, 1), "{s:?}");
}

/// `USAGE` is what bash's `usage` cuts from the script; the prompt is the
/// `PROMPT=` assignment rendered by bash with placeholders.
#[test]
fn usage_and_prompt_derive_from_reference() {
    let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../reference/ai-utils/ai-ask");
    let out = Command::new("bash")
        .arg("-c")
        .arg(r#"sed -n '/^# Usage:/,/^set -euo/p' "$1" | sed '$d; s/^# \{0,1\}//'"#)
        .arg("_")
        .arg(&script)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), USAGE);
    let out = Command::new("bash")
        .arg("-c")
        .arg(
            r#"AGENT='<AGENT>' QUESTION='<QUESTION>'
ask_context() { printf '<CONTEXT>\n\n'; }
eval "$(sed -n '/^PROMPT="/,/^\$(ask_context)"$/p' "$1")"
printf '%s' "$PROMPT""#,
        )
        .arg("_")
        .arg(&script)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let want = out.stdout;
    assert!(want.starts_with(b"You are the agent '<AGENT>'.") && want.ends_with(b"<CONTEXT>"));
    assert_eq!(
        String::from_utf8_lossy(&prompt("<AGENT>", b"<QUESTION>", b"<CONTEXT>")),
        String::from_utf8_lossy(&want)
    );
}
