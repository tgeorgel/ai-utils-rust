//! `legacy:ai-scheduled` through its shim, and the native `jobs:run`: the
//! argument loop, the vendor CLI found in `~/.local/bin` (D6), the
//! differentials against bash with `test_operator_routes.py`'s fixture
//! (`AIU_BASHREF=1`), and the native sweep against the shim's.
//!
//! Every run has a scratch `HOME` and `TASKS_DIR`, and a stub `tmux` first
//! on `PATH`: no test starts a tmux server. Every provider and mailer is a
//! scratch stub: no run reaches a real CLI or a mail relay.

mod support;

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

use ai_app::console::jobs::{LegacyScheduled, SCHEDULED_USAGE, parse_legacy_scheduled};
use support::scratch::{Scratch, bashref, listing, output, text};

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn parsed() -> LegacyScheduled {
    LegacyScheduled {
        runner: None,
        job: None,
        force: false,
        dry_run: false,
        show_prompt: false,
        help: false,
    }
}

/// One row per branch of bash `ai-scheduled`'s loop (l.88–108).
#[test]
fn parse_legacy_scheduled_cases() {
    type Parsed = Result<LegacyScheduled, (u8, String)>;
    let refused = |m: &str| Err((1, format!("ai-scheduled: 2: {m}\n")));
    let unknown = |a: &str| Err((1, format!("Unknown option: {a}\n{SCHEDULED_USAGE}")));
    let show_alone = Err((
        1,
        format!("--show-prompt is only usable together with --dry-run\n{SCHEDULED_USAGE}"),
    ));
    let runner = |r: &str| {
        Ok(LegacyScheduled {
            runner: Some(r.to_owned()),
            ..parsed()
        })
    };
    let job = |j: &str| {
        Ok(LegacyScheduled {
            job: Some(j.to_owned()),
            ..parsed()
        })
    };
    let help = Ok(LegacyScheduled {
        help: true,
        ..parsed()
    });
    let rows: Vec<(Vec<&str>, Parsed)> = vec![
        (vec![], Ok(parsed())),
        (vec!["--runner", "R"], runner("R")),
        (vec!["--runner=R"], runner("R")),
        // An empty value is bash's empty variable: no flag.
        (vec!["--runner="], Ok(parsed())),
        (vec!["--runner", "a", "--runner=b"], runner("b")),
        (vec!["--job", "s"], job("s")),
        (vec!["--job=s"], job("s")),
        (vec!["--job="], Ok(parsed())),
        (
            vec!["--dry-run"],
            Ok(LegacyScheduled {
                dry_run: true,
                ..parsed()
            }),
        ),
        (
            vec!["--force"],
            Ok(LegacyScheduled {
                force: true,
                ..parsed()
            }),
        ),
        (
            vec!["--show-prompt", "--dry-run"],
            Ok(LegacyScheduled {
                dry_run: true,
                show_prompt: true,
                ..parsed()
            }),
        ),
        (
            vec!["--dry-run", "--show-prompt", "--force", "--job", "x"],
            Ok(LegacyScheduled {
                job: Some("x".to_owned()),
                force: true,
                dry_run: true,
                show_prompt: true,
                ..parsed()
            }),
        ),
        (vec!["-h"], help.clone()),
        (vec!["--help"], help.clone()),
        // The --show-prompt check runs after the loop: help wins.
        (vec!["--show-prompt", "-h"], help.clone()),
        (vec!["-h", "--bogus"], help.clone()),
        (vec!["--runner"], refused("--runner requires a runner name")),
        (
            vec!["--runner", ""],
            refused("--runner requires a runner name"),
        ),
        (vec!["--job"], refused("--job requires a job slug")),
        (vec!["--job", ""], refused("--job requires a job slug")),
        (vec!["--bogus"], unknown("--bogus")),
        (vec!["--bogus", "-h"], unknown("--bogus")),
        (vec!["--show-prompt", "--bogus"], unknown("--bogus")),
        // bash's `*)` takes a positional too.
        (vec!["foo"], unknown("foo")),
        (vec!["--show-prompt"], show_alone.clone()),
        (vec!["--show-prompt", "--force"], show_alone),
    ];
    for (argv, want) in rows {
        assert_eq!(parse_legacy_scheduled(&args(&argv)), want, "{argv:?}");
    }
}

// ── The fixture of test_operator_routes.py ────────────────────────────

/// Its provider: answers `$FAKE_RESPONSE`.
const PROVIDER: &str = r#"
ai_run() { cat "$FAKE_RESPONSE" > "$5"; return 0; }
ai_json_text() { cat "$1"; }
ai_usage_table() { :; }
ai_is_auth_failure() { return 1; }
ai_model_alias() { printf '%s\n' "$1"; }
ai_preamble_extra() { :; }
"#;

/// Its mailer: one directory per call under `$MAIL_LOG`.
const MAILER: &str = r#"#!/bin/bash
n=$(ls "$MAIL_LOG" 2>/dev/null | wc -l)
d="$MAIL_LOG/$n"; mkdir -p "$d"
printf '%s\n' "$@" > "$d/args"
cat > "$d/body"
exit "${MAIL_EXIT:-0}"
"#;

/// A `notify-send` that records its arguments in `$NOTIFY_LOG`.
const NOTIFY_SEND: &str = r#"#!/bin/bash
printf '%s\n' "$@" -- >> "$NOTIFY_LOG"
"#;

const SNAPSHOT: &str = "===SNAPSHOT===\nstate\n===END===\n===SIGNAL===\nno\n===END===\n";

fn routes_response() -> String {
    format!(
        "{SNAPSHOT}===MESSAGE===\nsubject: [conv-1] draft\n---\nHello\n===END===\n\
         ===BRIEF===\nslug: demo-topic\n---\n# Brief\nbody\n===END===\n"
    )
}

/// `config()` of the Python fixture, with `extra` after it.
fn config(s: &Scratch, extra: &str) -> String {
    let root = s.root().display();
    format!(
        "default_runner=fake\nbrain_root={root}/brain\nagent_mail_cmd={root}/fakemail\n\
         agent_mail_to=op@example.test\nagent_mail_reply_to=op+agent@example.test\n{extra}"
    )
}

/// `job('propose')`: a daily monitor of agent `liaison`, routes on.
fn watch_job(s: &Scratch) {
    s.put(
        "tasks/scheduled/watch.md",
        "## Kind: monitor\n## Schedule: daily\n## Agent: liaison\n## Permission: propose\n\
         ## Routes: Message, brief\n\nWatch something.\n",
    );
}

/// The fixture under `s`: the config at `config_at`, the provider in
/// `providers`, the mailer, the response, and `notify-send` in
/// `home/.local/bin` (found only through D6's prefix).
fn fixture(s: &Scratch, config_at: &str, providers: &str, extra: &str, response: &str) {
    s.put(config_at, &config(s, extra));
    s.put(&format!("{providers}/fake.sh"), PROVIDER);
    s.exe("fakemail", MAILER);
    s.exe("home/.local/bin/notify-send", NOTIFY_SEND);
    s.put("response.txt", response);
}

fn with_env<'a>(s: &Scratch, cmd: &'a mut Command) -> &'a mut Command {
    cmd.env("FAKE_RESPONSE", s.path("response.txt"))
        .env("MAIL_LOG", s.path("mail"))
        .env("NOTIFY_LOG", s.path("notify.txt"))
}

/// `t` with the scratch root replaced by `<ROOT>`, and every run of two
/// digits or more (epochs, dates, times) by `<N>`.
fn mask(s: &Scratch, t: &str) -> String {
    let canon = fs::canonicalize(s.root()).unwrap();
    let t = t
        .replace(&canon.display().to_string(), "<ROOT>")
        .replace(&s.root().display().to_string(), "<ROOT>");
    let mut out = String::new();
    let mut digits = String::new();
    let flush = |digits: &mut String, out: &mut String| {
        if digits.len() >= 2 {
            out.push_str("<N>");
        } else {
            out.push_str(digits);
        }
        digits.clear();
    };
    for c in t.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            flush(&mut digits, &mut out);
            out.push(c);
        }
    }
    flush(&mut digits, &mut out);
    out
}

/// One run's observable result, masked.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    status: Option<i32>,
    stdout: String,
    stderr: String,
    tree: String,
    mails: String,
    notified: String,
}

fn seen(s: &Scratch, out: &std::process::Output) -> Seen {
    Seen {
        status: out.status.code(),
        stdout: mask(s, &text(&out.stdout)),
        stderr: mask(s, &text(&out.stderr)),
        tree: mask(s, &listing(&s.tasks())),
        mails: mask(s, &listing(&s.path("mail"))),
        notified: mask(
            s,
            &fs::read_to_string(s.path("notify.txt")).unwrap_or_default(),
        ),
    }
}

/// The shim's run on the fixture, set up by `setup`.
fn shim_run(extra: &str, setup: &dyn Fn(&Scratch), argv: &[&str], response: &str) -> Seen {
    let s = Scratch::new(&["ai-scheduled"], "");
    fixture(&s, "app/config", "app/providers", extra, response);
    setup(&s);
    seen(
        &s,
        &output(with_env(&s, &mut s.script("ai-scheduled", argv))),
    )
}

/// `ai-scheduled args` on bash's tree and on the shim's, each with the
/// fixture, `extra` config lines and `setup`.
fn both(extra: &str, setup: &dyn Fn(&Scratch), argv: &[&str], response: &str) -> (Seen, Seen) {
    let bash = Scratch::bare("");
    bash.install_bash(&["ai-scheduled"]);
    fixture(&bash, "app/config", "app/providers", extra, response);
    setup(&bash);
    let b = seen(
        &bash,
        &output(with_env(&bash, &mut bash.script("ai-scheduled", argv))),
    );
    (b, shim_run(extra, setup, argv, response))
}

fn assert_same(label: &str, (bash, shim): (Seen, Seen)) {
    assert_eq!(shim, bash, "{label}: shim (left) against bash (right)");
}

#[test]
fn jobs_shim_matches_bash() {
    if !bashref() {
        eprintln!("skipped: AIU_BASHREF unset");
        return;
    }
    let none = |_: &Scratch| {};
    let routes = routes_response();
    let forced = both("", &watch_job, &["--force"], &routes);
    assert!(
        forced.0.mails.contains("op@example.test"),
        "bash sent no mail: {:?}",
        forced.0
    );
    assert!(
        forced.0.notified.contains("new brief"),
        "bash notified nothing: {:?}",
        forced.0
    );
    assert_same("--force, routes", forced);
    assert_same(
        "--dry-run --show-prompt",
        both(
            "",
            &watch_job,
            &["--force", "--dry-run", "--show-prompt"],
            "",
        ),
    );
    assert_same(
        "--show-prompt alone",
        both("", &watch_job, &["--show-prompt"], ""),
    );
    assert_same(
        "--job on a missing slug",
        both("", &watch_job, &["--force", "--job", "nope"], &routes),
    );
    assert_same(
        "scheduled_enabled=0",
        both("scheduled_enabled=0\n", &watch_job, &["--force"], &routes),
    );
    assert_same("empty tree", both("", &none, &[], ""));
    assert_same("-h", both("", &none, &["-h"], ""));
    assert_same("--bogus", both("", &none, &["--bogus"], ""));
}

/// `ai jobs:run --force` on the `~/.config/ai-utils` layout leaves what the
/// shim leaves.
#[test]
fn native_jobs_run_force() {
    let routes = routes_response();
    let s = Scratch::bare("");
    fixture(
        &s,
        "home/.config/ai-utils/config",
        "home/.config/ai-utils/providers",
        "",
        &routes,
    );
    watch_job(&s);
    let ai = Path::new(env!("CARGO_BIN_EXE_ai"));
    let out = output(with_env(&s, &mut s.command(ai, &["jobs:run", "--force"])));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let native = seen(&s, &out);
    assert!(native.mails.contains("op@example.test"), "{native:?}");
    assert!(native.notified.contains("new brief"), "{native:?}");
    let shim = shim_run("", &watch_job, &["--force"], &routes);
    assert_eq!(native.tree, shim.tree);
    assert_eq!(native.mails, shim.mails);
    assert_eq!(native.notified, shim.notified);
}

/// `jobs:run --show-prompt` without `--dry-run` is refused, as the shim.
#[test]
fn native_show_prompt_needs_dry_run() {
    let s = Scratch::bare("");
    let ai = Path::new(env!("CARGO_BIN_EXE_ai"));
    let out = output(&mut s.command(ai, &["jobs:run", "--show-prompt"]));
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        text(&out.stderr),
        "--show-prompt is only usable together with --dry-run\n"
    );
    assert_eq!(listing(&s.tasks()), "");
}

// ── The vendor CLI in ~/.local/bin (D6) ───────────────────────────────

/// The tools the shim and the call reach through `PATH`.
const TOOLS: [&str; 8] = [
    "sh", "bash", "cat", "printf", "timeout", "env", "realpath", "dirname",
];

/// `bin`, a link to the first executable of each of [`TOOLS`] on `path`.
fn curated_bin(bin: &Path, path: &OsStr) {
    fs::create_dir_all(bin).unwrap();
    for tool in TOOLS {
        let found = std::env::split_paths(path).map(|d| d.join(tool)).find(|p| {
            fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        });
        if let Some(target) = found {
            symlink(target, bin.join(tool)).unwrap();
        }
    }
}

/// A `codex` that records its arguments in `$CODEX_ARGV` and answers
/// nothing.
const CODEX: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$CODEX_ARGV"
cat > /dev/null
exit 0
"#;

#[test]
fn jobs_cli_found_in_local_bin() {
    let s = Scratch::new(&["ai-scheduled"], "default_runner=codex\n");
    s.exe("home/.local/bin/codex", CODEX);
    s.put(
        "tasks/scheduled/watch.md",
        "## Kind: monitor\n## Schedule: daily\n\nWatch something.\n",
    );
    // PATH: the stub tmux, `ai`, and a few tools; never `.local/bin`, and
    // no real vendor CLI.
    curated_bin(
        &s.path("tools"),
        &std::env::var_os("PATH").unwrap_or_default(),
    );
    let bin = Path::new(env!("CARGO_BIN_EXE_ai")).parent().unwrap();
    let path = std::env::join_paths([s.path("stub").as_path(), bin, &s.path("tools")]).unwrap();
    let mut cmd = s.script("ai-scheduled", &["--force"]);
    cmd.env("PATH", path)
        .env("CODEX_ARGV", s.path("codex.argv"));
    let out = output(&mut cmd);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        s.path("codex.argv").is_file(),
        "the CLI in ~/.local/bin was not called: {out:?}"
    );
}
