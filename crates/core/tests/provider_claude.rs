//! The compiled `claude` provider, `providers::cli` and `providers::grep`,
//! on macOS and Linux. The differential against
//! `reference/ai-utils/providers/claude.sh` is `provider_claude_diff.rs`.

#[macro_use]
mod support;

use ai_core::providers::claude::{self, Claude};
use ai_core::providers::{Provider, RunRequest, grep};
use regex::bytes::Regex;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::fakecli;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../reference/ai-utils/tests/fixtures")
        .join(name)
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

// Generated with bash and jq 1.7.1 in `rust:1.99` (`scripts/test-linux`'s
// image), the reference mounted at /ref:
//   source /ref/providers/claude.sh; F=/ref/tests/fixtures/<fixture>
//   printf '%s' "$(ai_json_text $F)" | jq -Rs .      # json_text
//   ai_json_text $F | jq -Rs .                       # json_text_raw
//   ai_usage_table $F /tmp/u; jq -Rs . < /tmp/u      # usage_table
//   ai_is_auth_failure $F; echo $?                   # is_auth_failure
// third-party-401-result.json quotes a real third party, so its text is
// pinned by length and sha256 (`… | sha256sum`, `… | wc -c`) instead.
const RESULT_TEXT: &str = "Fixture result text for the first provider.\nSecond line, to prove multi-line text survives extraction.";
const RESULT_USAGE: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read | Cache Write | Cost |\n|-------|-------|--------|------------|-------------|------|\n| model-tier-a | 1840 | 920 | 74210 | 3120 | $0.4231 |\n\n**Total cost:** $0.4231\n\n**Turns:** 12\n";
const NONE_USAGE: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read | Cache Write | Cost |\n|-------|-------|--------|------------|-------------|------|\n| (none reported) | n/a | n/a | n/a | n/a | $n/a |\n\n**Total cost:** $n/a\n\n**Turns:** n/a\n";
const THIRD_PARTY_TEXT: (usize, &str) = (
    4936,
    "78dd3619be6688b4110a92fb0745daa7f8bca627a04e7e90c1c4b6b9ad3ec785",
);
const THIRD_PARTY_RAW: (usize, &str) = (
    4938,
    "8f530c15599d95271b978f545bef46fd98275b531d02b0d4c3c7d862a0ff9451",
);
const THIRD_PARTY_USAGE: &str = "## Token Usage\n\n| Model | Input | Output | Cache Read | Cache Write | Cost |\n|-------|-------|--------|------------|-------------|------|\n| (none reported) | n/a | n/a | n/a | n/a | $n/a |\n\n**Total cost:** $1.5\n\n**Turns:** 25\n";

#[test]
fn claude_fixtures_parse_identically() {
    let p = Claude::new(None);

    let f = fixture("claude-result.json");
    assert_eq!(p.json_text(&f), RESULT_TEXT);
    assert_eq!(p.json_text_raw(&f), format!("{RESULT_TEXT}\n").into_bytes());
    assert_eq!(p.usage_table(&f), RESULT_USAGE);
    assert!(!p.is_auth_failure(&f));

    let f = fixture("auth-401.txt");
    assert_eq!(p.json_text(&f), "");
    assert_eq!(p.json_text_raw(&f), b"");
    assert_eq!(p.usage_table(&f), NONE_USAGE);
    assert!(p.is_auth_failure(&f));

    let f = fixture("third-party-401-result.json");
    let text = p.json_text(&f);
    assert_eq!(
        (text.len(), sha(text.as_bytes()).as_str()),
        THIRD_PARTY_TEXT
    );
    let raw = p.json_text_raw(&f);
    assert_eq!((raw.len(), sha(&raw).as_str()), THIRD_PARTY_RAW);
    assert_eq!(p.usage_table(&f), THIRD_PARTY_USAGE);
    assert!(!p.is_auth_failure(&f));
}

/// `$(ai_json_text F)` drops NUL bytes. From bash in `rust:1.99`:
///   printf '{"result":"a\\u0000b\\n\\n"}' > F; printf '%s' "$(ai_json_text F)" | od -c
/// gives `a b`; with `{"result":"\\u0000"}`, nothing.
#[test]
fn json_text_is_after_command_substitution() {
    let p = Claude::new(None);
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("n.json");
    fs::write(&f, r#"{"result":"a\u0000b\n\n"}"#).unwrap();
    assert_eq!(p.json_text(&f), "ab");
    assert_eq!(p.json_text_raw(&f), b"a\0b\n\n\n");
    fs::write(&f, r#"{"result":"\u0000"}"#).unwrap();
    assert_eq!(p.json_text(&f), "");
    assert_eq!(p.json_text_raw(&f), b"\0\n");
}

#[test]
fn missing_and_empty_captures() {
    let p = Claude::new(None);
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("missing.json");
    assert_eq!(p.json_text(&missing), "");
    assert_eq!(p.json_text_raw(&missing), b"");
    assert!(!p.is_auth_failure(&missing));
    // jq cannot open the file (status 2): every `|| echo` fallback fires.
    assert_eq!(p.usage_table(&missing), NONE_USAGE);
    assert!(!p.is_auth_failure(tmp.path()));

    // An empty file is jq exit 0 with no output: the cells stay empty.
    let empty = tmp.path().join("empty.json");
    fs::write(&empty, "").unwrap();
    let want = NONE_USAGE.replace(
        "**Total cost:** $n/a\n\n**Turns:** n/a\n",
        "**Total cost:** $\n\n**Turns:** \n",
    );
    assert_eq!(p.usage_table(&empty), want);
}

/// The `strong` and `broad` sets are `claude.sh`'s, character for
/// character.
#[test]
fn auth_patterns_are_verbatim() {
    let src = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils/providers/claude.sh"),
    )
    .unwrap();
    assert!(src.contains(&format!("local strong='{}'\n", claude::STRONG)));
    assert!(src.contains(&format!("local broad='{}'\n", claude::BROAD)));
}

/// GNU `grep -qiE` in the C locale, as measured in `rust:1.99`: a NUL ends
/// a line like a newline does, `-i` folds ASCII only, and `.` matches any
/// other byte, invalid UTF-8 included.
#[test]
fn grep_matches_like_gnu_grep() {
    let re = |p: &str| Regex::new(&format!("(?i-u){p}")).unwrap();
    let login = re("please run .?claude login");
    assert!(grep::any_line(b"x\nPLEASE RUN `claude login\n", &login));
    assert!(grep::any_line(b"please run \xffclaude login", &login));
    assert!(!grep::any_line(b"please run \0claude login\n", &login));
    assert!(!grep::any_line(b"please run\nclaude login\n", &login));
    let anchored = Regex::new("(?-u)^## Workflow").unwrap();
    assert!(grep::any_line(b"x\0## Workflow\n", &anchored));
    assert!(!grep::any_line(b"x ## Workflow\n", &anchored));
    // ASCII-only case folding: U+017F and U+212A do not fold to s and k.
    let missing = re("credentials missing");
    assert!(!grep::any_line(
        "credential\u{17f} mi\u{17f}\u{17f}ing".as_bytes(),
        &missing
    ));
    assert!(grep::any_line(b"CREDENTIALS MISSING", &missing));
    assert!(!grep::any_line(
        "tO\u{212a}EN revoked".as_bytes(),
        &re("token revoked")
    ));
    assert!(grep::any_line(b"TOKEN REVOKED", &re("token revoked")));
    // An empty input has no line, so not even `^$` matches.
    assert!(!grep::any_line(b"", &Regex::new("^$").unwrap()));
    assert!(grep::any_line(b"\n", &Regex::new("^$").unwrap()));
}

#[test]
fn model_aliases() {
    let p = Claude::new(None);
    for (raw, want) in [
        ("opus", "opus"),
        ("OPUS", "opus"),
        ("opus1m", "claude-opus-5-5[1m]"),
        ("Opus1M", "claude-opus-5-5[1m]"),
        ("sonnet", "sonnet"),
        ("Haiku", "haiku"),
        ("Fable", "fable"),
        ("", "opus"),
        ("claude-x[1m]", "claude-x[1m]"),
        ("Claude-X", "Claude-X"),
        ("opus\n", "opus"),
        (" opus", " opus"),
    ] {
        assert_eq!(p.model_alias(raw), want, "{raw:?}");
    }
}

#[test]
fn preamble_workflow_line() {
    let p = Claude::new(None);
    let tmp = tempfile::tempdir().unwrap();
    let plain = p.preamble_extra(&tmp.path().join("missing.md"));
    assert!(plain.starts_with("After the ## Summary"), "{plain}");
    assert!(plain.ends_with("via the Skill tool."), "{plain}");
    assert!(!plain.contains("ultracode"));
    let task = tmp.path().join("t.md");
    fs::write(&task, "# T\n\n## Workflow\n1. x\n").unwrap();
    let with = p.preamble_extra(&task);
    assert_eq!(
        with,
        format!(
            "{plain}\n\nultracode: this task carries a ## Workflow section, so run it as a dynamic multi-agent workflow rather than solo."
        )
    );
    fs::write(&task, "# T\n ## Workflow\n").unwrap();
    assert_eq!(p.preamble_extra(&task), plain);
    assert_eq!(p.preamble_extra(Path::new("")), plain);
    assert_eq!(p.preamble_extra(tmp.path()), plain);
}

// ── run ────────────────────────────────────────────────────────────────────

struct Fake {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Fake {
    /// A fake CLI installed as `timeout` in `<tmp>/bin`, so `run`'s whole
    /// `timeout` command line is recorded without GNU `timeout`.
    fn timeout() -> Fake {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fakecli::install(&root.join("bin"), "timeout");
        fs::create_dir(root.join("rec")).unwrap();
        Fake { _tmp: tmp, root }
    }

    fn cli_path(&self) -> OsString {
        format!("{}:/usr/bin:/bin", self.root.join("bin").display()).into()
    }

    fn request(&self, env: &[(&str, &str)]) -> RunRequest {
        let mut all = vec![(
            "FAKE_RECORD".to_owned(),
            self.root.join("rec").display().to_string(),
        )];
        all.extend(env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        RunRequest {
            prompt: "do it\n\n".into(),
            model: "claude-x[1m]".into(),
            workdir: None,
            timeout: Duration::from_secs(90),
            json_out: self.root.join("out.json"),
            err_out: self.root.join("out.err"),
            env: all,
        }
    }
}

fn args(v: &[&str]) -> Option<Vec<Vec<u8>>> {
    Some(v.iter().map(|s| s.as_bytes().to_vec()).collect())
}

#[test]
fn run_command_line() {
    let fx = Fake::timeout();
    let p = Claude::new(Some(fx.cli_path()));
    let mut req = fx.request(&[("AI_RUNNER", "claude")]);
    let wd = fx.root.join("wd");
    fs::create_dir(&wd).unwrap();
    req.workdir = Some(wd.clone());
    assert_eq!(p.run(&req).unwrap(), 0);
    let rec = fakecli::read(&fx.root.join("rec"), &[]);
    // No `-k`: a CLI that ignores TERM is waited for, as in bash.
    assert_eq!(
        rec.argv,
        args(&[
            "90",
            "claude",
            "--dangerously-skip-permissions",
            "--model",
            "claude-x[1m]",
            "-p",
            "do it\n\n",
            "--output-format",
            "json",
        ])
    );
    assert_eq!(rec.stdin, Some(Vec::new()));
    assert_eq!(rec.cwd, Some(format!("{}\n", wd.display()).into_bytes()));
    let env = rec.env.unwrap();
    assert_eq!(env.get(&b"AI_RUNNER"[..]), Some(&b"claude".to_vec()));
    // bash's `cd` exports the logical directory.
    assert_eq!(
        env.get(&b"PWD"[..]),
        Some(&wd.display().to_string().into_bytes())
    );
    assert_eq!(
        env.get(&b"PATH"[..]),
        Some(&fx.cli_path().into_encoded_bytes())
    );

    // An empty model gives no `--model`; a workdir that is not a directory
    // is ignored.
    req.model.clear();
    req.workdir = Some(fx.root.join("out.json"));
    assert_eq!(p.run(&req).unwrap(), 0);
    let rec = fakecli::read(&fx.root.join("rec"), &[]);
    assert_eq!(
        rec.argv,
        args(&[
            "90",
            "claude",
            "--dangerously-skip-permissions",
            "-p",
            "do it\n\n",
            "--output-format",
            "json",
        ])
    );
    assert_ne!(
        rec.cwd,
        Some(format!("{}\n", fx.root.join("out.json").display()).into_bytes())
    );
}

#[test]
fn run_captures_and_status() {
    let fx = Fake::timeout();
    let p = Claude::new(Some(fx.cli_path()));
    fs::write(fx.root.join("so"), "{\"result\":\"x\"}\n").unwrap();
    fs::write(fx.root.join("se"), "warn\n").unwrap();
    let so = fx.root.join("so").display().to_string();
    let se = fx.root.join("se").display().to_string();
    let req = fx.request(&[
        ("FAKE_STDOUT_FILE", &so),
        ("FAKE_STDERR_FILE", &se),
        ("FAKE_RC", "3"),
    ]);
    assert_eq!(p.run(&req).unwrap(), 3);
    assert_eq!(
        fs::read_to_string(&req.json_out).unwrap(),
        "{\"result\":\"x\"}\n"
    );
    assert_eq!(fs::read_to_string(&req.err_out).unwrap(), "warn\n");

    // Death by signal is 128 + n, as bash's `$?`.
    let req = fx.request(&[("FAKE_SIGNAL", "TERM")]);
    assert_eq!(p.run(&req).unwrap(), 143);
}

#[test]
fn run_without_timeout_binary() {
    let fx = Fake::timeout();
    let empty = fx.root.join("empty");
    fs::create_dir(&empty).unwrap();
    let p = Claude::new(Some(empty.into_os_string()));
    let req = fx.request(&[]);
    assert_eq!(p.run(&req).unwrap(), 127);
    assert_eq!(fs::read(&req.json_out).unwrap(), b"");
    assert_eq!(
        fs::read_to_string(&req.err_out).unwrap(),
        "exec: timeout: not found\n"
    );
}

#[test]
fn run_capture_open_failures() {
    let fx = Fake::timeout();
    let p = Claude::new(Some(fx.cli_path()));
    // json_out first: when it fails, err_out is never created.
    let mut req = fx.request(&[]);
    req.json_out = fx.root.join("nodir/out.json");
    assert_eq!(p.run(&req).unwrap(), 1);
    assert!(!req.err_out.exists());
    assert_eq!(fakecli::read(&fx.root.join("rec"), &[]).argv, None);
    // err_out failing leaves json_out created (and truncated).
    let mut req = fx.request(&[]);
    fs::write(&req.json_out, "old").unwrap();
    req.err_out = fx.root.join("nodir/out.err");
    assert_eq!(p.run(&req).unwrap(), 1);
    assert_eq!(fs::read(&req.json_out).unwrap(), b"");
    assert_eq!(fakecli::read(&fx.root.join("rec"), &[]).argv, None);
}

/// `cd "$workdir" || exit 126`, the message in the err capture. Root
/// ignores mode bits, so `scripts/test-linux` runs this one again as
/// nobody.
#[test]
fn run_chdir_failure_is_126() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root ignores mode bits");
        return;
    }
    let fx = Fake::timeout();
    let p = Claude::new(Some(fx.cli_path()));
    let locked = fx.root.join("locked");
    fs::create_dir(&locked).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let mut req = fx.request(&[]);
    req.workdir = Some(locked.clone());
    let status = p.run(&req).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(status, 126);
    assert_eq!(
        fs::read_to_string(&req.err_out).unwrap(),
        format!("cd: {}: Permission denied\n", locked.display())
    );
    assert_eq!(fakecli::read(&fx.root.join("rec"), &[]).argv, None);
}
