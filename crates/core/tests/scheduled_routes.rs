//! `scheduled::routes`: the block readers, the brief names, and the send
//! failures. The byte comparison with bash is `scheduled_routes_diff.rs`.
#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::job::Permission;
use ai_core::scheduled::agent::Route;
use ai_core::scheduled::routes::{
    block_body, block_field, brief_name, deliver_operator_routes, send_operator_message,
    split_blocks,
};
use ai_core::scheduled::{JobsDeps, Settings};
use pretty_assertions::assert_eq;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use support::run::LogNotifier;
use support::sched::{fixed_now, fixture};

/// Tests here write executables and then spawn them in-process, where
/// `send_operator_message` has no ETXTBSY retry: a fork by another test
/// thread while a script is still open for writing would fail the spawn.
/// They run one at a time.
static SPAWNS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SPAWNS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[test]
fn split_blocks_whole_line_marker() {
    let text = b" ===BRIEF===\nnot a block\n===END===\n===BRIEF=== x\nnor this\n===END===\n\
===BRIEF===\nslug: a\n---\nbody\n===END=== trailing\n===BRIEF===\n===END===\n===BRIEF===\nopen";
    assert_eq!(
        split_blocks(text, "===BRIEF==="),
        vec![b"slug: a\n---\nbody\n".to_vec(), b"open\n".to_vec()],
        "a marker is a whole line, END a prefix, an empty block does not exist, an unterminated one is kept"
    );
    // A second start line inside a block opens the next block.
    assert_eq!(
        split_blocks(b"===BRIEF===\na\n===BRIEF===\nb\n===END===", "===BRIEF==="),
        vec![b"a\n".to_vec(), b"b\n".to_vec()]
    );
    // CRLF: the marker line holds a CR, so nothing opens.
    assert!(split_blocks(b"===BRIEF===\r\nx\r\n===END===\r\n", "===BRIEF===").is_empty());
}

#[test]
fn block_readers() {
    let b = b"subject:   hi: there \n---\nline\n---\n\n\n";
    assert_eq!(block_field(b, "subject"), "hi: there ");
    assert_eq!(block_body(b), b"line\n---".to_vec());
    assert_eq!(block_field(b"subject\n", "subject"), "subject");
    assert_eq!(block_field(b"subject : x\n", "subject"), "");
    assert_eq!(
        block_field(b"x\n---\nsubject:\tin body\n", "subject"),
        "\tin body"
    );
    assert_eq!(block_body(b"---\r\nbody\r\n"), Vec::<u8>::new());
}

#[test]
fn brief_names_reduced() {
    for (slug, want) in [
        ("../../inbox/evil.md", "evil"),
        (".hidden", "hidden"),
        ("x.md", "x"),
        ("x-brief", "x"),
        ("", "x"),
        ("x-brief.md", "x"),
        ("x.md-brief", "x.md"),
        ("...", ""),
        ("///", ""),
        ("dir/", "dir"),
        ("a/-brief", ""),
        ("-x", ""),
        ("Hé llo!\r", "Hllo"),
        ("demo-topic", "demo-topic"),
    ] {
        assert_eq!(brief_name(slug), want, "{slug:?}");
    }
}

/// A `Settings` whose mail command is `cmd`.
fn settings(cfg: &str, home: &std::path::Path, cmd: &str) -> Settings {
    let mut s = Settings::from_config(&Config::parse(cfg, home));
    s.mail_cmd = cmd.to_owned();
    s
}

#[test]
fn send_failure_after_first_message() {
    let _serial = serial();
    let (fx, cfg) = fixture("");
    let log = fx.root().join("mail");
    // Fails once the log holds a call; otherwise the recording mailer.
    let wrapper = fx.root().join("failsecond");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/bash\n[ -n \"$(ls '{}' 2>/dev/null)\" ] && exit 1\nexec '{}' \"$@\"\n",
            log.display(),
            fx.root().join("fakemail").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ctx = support::eval::ctx(&fx, &cfg);
    let s = settings(&cfg, fx.root(), &wrapper.to_string_lossy());
    let notifier = LogNotifier::default();
    let deps = JobsDeps {
        notifier: &notifier,
        now: &fixed_now,
        path: Some(OsStr::new("/usr/bin:/bin")),
    };
    let text = b"===MESSAGE===\nsubject: one\n---\nfirst\n===END===\n\
===MESSAGE===\nsubject: two\n---\nsecond\n===END===\n\
===BRIEF===\nslug: later\n---\nbody\n===END===";
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let r = deliver_operator_routes(
        &ctx,
        &s,
        "watch",
        "liaison",
        Permission::Propose,
        &[Route::Brief, Route::Message],
        text,
        &deps,
        &mut out,
        &mut err,
    );
    assert_eq!(r, Err(()));
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "ai-scheduled: job 'watch': message sent to the operator — [liaison] one\n\
ai-scheduled: job 'watch': message FAILED to send — run treated as inconclusive (no snapshot, no state write)\n"
    );
    assert!(!ctx.tree.briefs().exists(), "no brief is written");
    let calls: Vec<_> = std::fs::read_dir(&log).unwrap().collect();
    assert_eq!(calls.len(), 1, "the mail log holds one call");
    assert_eq!(
        notifier.0.take(),
        vec![
            "-u critical ai-scheduled: message failed watch: could not email the operator; the run will be retried."
                .to_owned()
        ]
    );
}

#[test]
fn spawn_error_is_failed_send() {
    let _serial = serial();
    let (fx, cfg) = fixture("");
    let missing = fx.root().join("no-such-mailer");
    let s = settings(&cfg, fx.root(), &missing.to_string_lossy());
    assert!(!send_operator_message(&s, b"s", b"b", None));
    let bare = settings(&cfg, fx.root(), "aiu-no-such-mailer-on-path");
    assert!(!send_operator_message(
        &bare,
        b"s",
        b"b",
        Some(OsStr::new("/nonexistent"))
    ));
}

#[test]
fn bare_mail_cmd_found_on_given_path() {
    let _serial = serial();
    let (fx, cfg) = fixture("");
    let bin = fx.root().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(fx.root().join("fakemail"), bin.join("aiu-mailer")).unwrap();
    let s = settings(&cfg, fx.root(), "aiu-mailer");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    assert!(send_operator_message(
        &s,
        b"[a] s",
        b"body",
        Some(OsStr::new(&path))
    ));
    let call = fx.root().join("mail");
    let d = std::fs::read_dir(&call)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        std::fs::read_to_string(d.join("args")).unwrap(),
        "-s\n[a] s\n-S\nreply-to=op+agent@example.test\n-.\nop@example.test\n"
    );
    assert_eq!(std::fs::read_to_string(d.join("body")).unwrap(), "body\n");
}
