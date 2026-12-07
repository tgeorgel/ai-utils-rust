//! Bash `deliver_operator_routes` vs `scheduled::routes`, case by case:
//! stdout, the return status, `ROUTES_OUTCOME`, the mail log (arguments
//! and body), notifications, and every file (bytes and mode) and directory
//! under `tasks/`.
//!
//! The bash side sources `lib.sh` (`notify`), then `log`, the four route
//! functions and `deliver_operator_routes` cut from `ai-scheduled`, and runs
//! each case in a subshell with errexit off (bash only ever calls it inside
//! `( dispatch_monitor … ) || log`), after the config readout of l.128–134
//! cut from the same source. Each side has its own tree, its own copy of
//! `test_operator_routes.py`'s recording mailer and its own mail log.
#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::job::Permission;
use ai_core::scheduled::agent::Route;
use ai_core::scheduled::routes::deliver_operator_routes;
use ai_core::scheduled::{JobsDeps, Settings};
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use support::bashref::{ai_scheduled_source, cut_functions};
use support::launcher::Fixture;
use support::run::LogNotifier;
use support::sched::{MAILER, fixed_now};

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

const FUNCTIONS: [&str; 6] = [
    "log",
    "split_blocks",
    "block_field",
    "block_body",
    "send_operator_message",
    "deliver_operator_routes",
];

/// How a side's mail command behaves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mailer {
    /// The recording mailer, exit 0.
    Ok,
    /// The recording mailer with `MAIL_EXIT=1`: records, then fails.
    Fail,
    /// Fails once the log holds a call, else the recording mailer.
    FailSecond,
}

struct Case {
    label: &'static str,
    /// Config lines besides `agent_mail_cmd`.
    cfg: &'static str,
    perm: Permission,
    routes: &'static [Route],
    text: Vec<u8>,
    mailer: Mailer,
    /// Runs on each side's `tasks/` before the call.
    setup: fn(&Path),
    /// bash prints a tool's message where Rust prints nothing (`basename`
    /// refusing an option-like slug): stderr is not compared.
    stderr_differs: bool,
}

const MAIL: &str = "agent_mail_to=op@example.test\nagent_mail_reply_to=op+agent@example.test\n";
const BOTH: &[Route] = &[Route::Brief, Route::Message];

fn none(_: &Path) {}

fn msg(subject: &str, body: &str) -> String {
    format!("===MESSAGE===\n{subject}\n---\n{body}\n===END===\n")
}

fn brief(slug: &str, body: &str) -> String {
    format!("===BRIEF===\n{slug}\n---\n{body}\n===END===\n")
}

fn case(label: &'static str, cfg: &'static str, routes: &'static [Route], text: String) -> Case {
    Case {
        label,
        cfg,
        perm: Permission::Propose,
        routes,
        text: text.into_bytes(),
        mailer: Mailer::Ok,
        setup: none,
        stderr_differs: false,
    }
}

fn cases() -> Vec<Case> {
    let snapshot = "===SNAPSHOT===\nstate\n===END===\n===SIGNAL===\nno\n===END===\n";
    let one_each = format!(
        "{snapshot}{}{}",
        msg("subject: s", "b"),
        brief("slug: x", "b")
    );
    let mut v = vec![
        Case {
            perm: Permission::Read,
            ..case("read with blocks", MAIL, BOTH, one_each.clone())
        },
        Case {
            perm: Permission::Read,
            ..case(
                "read without blocks",
                MAIL,
                BOTH,
                format!("{snapshot} ===MESSAGE===\n===BRIEF=== x\n"),
            )
        },
        case("no message route", MAIL, &[Route::Brief], one_each.clone()),
        case("no brief route", MAIL, &[Route::Message], one_each.clone()),
        case("no route at all", MAIL, &[], one_each.clone()),
        case(
            "no agent_mail_to",
            "agent_mail_reply_to=op+agent@example.test\n",
            BOTH,
            format!(
                "{}{}{}",
                msg("subject: a", "b"),
                msg("subject: c", "d"),
                brief("slug: kept", "b")
            ),
        ),
        case(
            "caps 1/1",
            "agent_mail_to=op@example.test\nagent_messages_max=1\nagent_briefs_max=1\n",
            BOTH,
            format!(
                "{}{}{}{}",
                msg("subject: s1", "b"),
                msg("subject: s2", "b"),
                brief("slug: b1", "b"),
                brief("slug: b2", "b")
            ),
        ),
        case(
            "caps as written (03), an invalid message takes a slot",
            "agent_mail_to=op@example.test\nagent_messages_max=03\nagent_briefs_max=00\n",
            BOTH,
            format!(
                "{}{}{}{}{}",
                msg("subject:", "b"),
                msg("subject: s2", "b"),
                msg("subject: s3", "b"),
                msg("subject: s4", "b"),
                brief("slug: b1", "b")
            ),
        ),
        case(
            "empty subject, whitespace-only body, no subject line",
            MAIL,
            BOTH,
            format!(
                "{}{}{}{}",
                msg("subject:   ", "b"),
                msg("subject: s", " \t\n\x0b\n"),
                msg("title: t", "b"),
                brief("slug: blank", " \n\t")
            ),
        ),
        case(
            "CR in the subject, CRLF body",
            MAIL,
            &[Route::Message],
            format!(
                "{}{}",
                msg("subject: one\r two\r", "line\r\nline2\r"),
                "===MESSAGE===\r\nsubject: crlf\r\n---\r\nb\r\n===END===\r\n"
            ),
        ),
        case(
            "250-byte subject, a cut inside a character",
            MAIL,
            &[Route::Message],
            format!(
                "{}{}",
                msg(&format!("subject: {}", "s".repeat(250)), "b"),
                msg(
                    &format!("subject: {}é{}", "a".repeat(199), "z".repeat(10)),
                    "b"
                )
            ),
        ),
        case(
            "block readers: field in body, bare key, later ---, unterminated",
            MAIL,
            BOTH,
            "x\n===MESSAGE===\n---\nsubject:\tbody-first\n===END===\n\
             ===MESSAGE===\nsubject\n---\na\n---\nb\n\n\n===END===\n\
             ===BRIEF===\n===END===\n===BRIEF===\nslug: open\n---\nkept\n\n"
                .to_owned(),
        ),
        Case {
            cfg: "agent_mail_to=op@example.test\nagent_briefs_max=20\n",
            ..case(
                "hostile brief names",
                "",
                &[Route::Brief],
                [
                    "slug: ../../inbox/evil.md",
                    "slug: .hidden",
                    "slug: x.md",
                    "slug: x-brief",
                    "slug:",
                    "nothing",
                    "slug: ...",
                    "slug: a/-brief",
                    "slug: dir/",
                    "slug: Wéird name!",
                    "slug: x.md-brief",
                ]
                .iter()
                .map(|s| brief(s, "body"))
                .collect(),
            )
        },
        Case {
            stderr_differs: true,
            ..case(
                "option-like slug",
                MAIL,
                &[Route::Brief],
                brief("slug: -x", "body"),
            )
        },
        Case {
            setup: |t| {
                std::fs::create_dir_all(t.join("briefs/done")).unwrap();
                std::fs::write(t.join("briefs/live-brief.md"), "original\n").unwrap();
                std::fs::write(t.join("briefs/done/old-brief.md"), "original\n").unwrap();
            },
            ..case(
                "existing in briefs/ and briefs/done/",
                MAIL,
                &[Route::Brief],
                format!(
                    "{}{}",
                    brief("slug: live", "new"),
                    brief("slug: old", "new")
                ),
            )
        },
        case(
            "the same slug twice",
            MAIL,
            &[Route::Brief],
            format!(
                "{}{}",
                brief("slug: twin", "one"),
                brief("slug: twin.md", "two")
            ),
        ),
        Case {
            mailer: Mailer::Fail,
            ..case("failed send", MAIL, BOTH, one_each.clone())
        },
        Case {
            mailer: Mailer::FailSecond,
            ..case(
                "send fails after the first message",
                MAIL,
                BOTH,
                format!(
                    "{}{}{}",
                    msg("subject: one", "first"),
                    msg("subject: two", "second"),
                    brief("slug: later", "b")
                ),
            )
        },
        Case {
            perm: Permission::Act,
            ..case(
                "act, no reply-to, messages and briefs",
                "agent_mail_to=op@example.test\n",
                BOTH,
                format!(
                    "{}{}{}",
                    msg("subject: [conv-1] draft", "Hello\n\nthere\n"),
                    brief("slug: demo-topic", "# Brief\nbody"),
                    brief("slug: second", "two")
                ),
            )
        },
        Case {
            setup: |t| std::fs::write(t.join("briefs"), "a file\n").unwrap(),
            ..case(
                "briefs/ is a file: the write fails, the brief still counts",
                MAIL,
                &[Route::Brief],
                brief("slug: blocked", "b"),
            )
        },
        case(
            "names past NAME_MAX: mv fails (temp kept), mktemp fails",
            MAIL,
            &[Route::Brief],
            format!(
                "{}{}",
                brief(&format!("slug: {}", "n".repeat(247)), "b"),
                brief(&format!("slug: {}", "m".repeat(250)), "b")
            ),
        ),
        case("nothing at all", MAIL, BOTH, String::new()),
    ];
    for c in &mut v {
        // Every case's answer ends as `$(…)` leaves it: no trailing newline.
        while c.text.last() == Some(&b'\n') {
            c.text.pop();
        }
    }
    v
}

/// A bash single-quoted word.
fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn write_exec(p: &Path, text: &str) {
    std::fs::write(p, text).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The mail command of one side: `<side>/fakemail`, logging into
/// `<side>/mail`.
fn install_mailer(side: &Path, how: Mailer) -> PathBuf {
    let log = side.join("mail");
    let mut script = MAILER.replace("$MAIL_LOG", &log.to_string_lossy());
    if how == Mailer::Fail {
        script = script.replace("${MAIL_EXIT:-0}", "${MAIL_EXIT:-1}");
    }
    let rec = side.join("fakemail");
    write_exec(&rec, &script);
    if how != Mailer::FailSecond {
        return rec;
    }
    let wrapper = side.join("failsecond");
    write_exec(
        &wrapper,
        &format!(
            "#!/bin/bash\n[ -n \"$(ls {} 2>/dev/null)\" ] && exit 1\nexec {} \"$@\"\n",
            sq(&log.to_string_lossy()),
            sq(&rec.to_string_lossy())
        ),
    );
    wrapper
}

/// The config readout of l.128–134, cut from the reference.
fn readout(src: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let first = lines
        .iter()
        .position(|l| l.starts_with("AGENT_MAIL_TO="))
        .expect("readout start");
    let last = lines
        .iter()
        .position(|l| l.starts_with("case \"$AGENT_BRIEFS_MAX\""))
        .expect("readout end");
    lines[first..=last].join("\n") + "\n"
}

/// One side's result, masked. Stdout and the mails are compared as bytes
/// (`escape_ascii`): a subject cut inside a character must stay cut.
#[derive(Debug, PartialEq, Eq)]
struct Side {
    stdout: String,
    stderr_empty: bool,
    ok: bool,
    outcome: String,
    mails: Vec<(String, String)>,
    notifications: Vec<String>,
    /// Every file under `tasks/`: masked name to (bytes, mode).
    files: BTreeMap<String, (Vec<u8>, u32)>,
    dirs: Vec<String>,
}

/// `.<name>.XXXXXX` with its random part masked.
fn mask_name(rel: &str) -> String {
    let base = rel.rsplit('/').next().unwrap_or(rel);
    if base.starts_with('.') && base.len() > 7 && base.as_bytes()[base.len() - 7] == b'.' {
        format!("{}XXXXXX", &rel[..rel.len() - 6])
    } else {
        rel.to_owned()
    }
}

fn walk(
    base: &Path,
    dir: &Path,
    files: &mut BTreeMap<String, (Vec<u8>, u32)>,
    dirs: &mut Vec<String>,
) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
        let meta = std::fs::symlink_metadata(&p).unwrap();
        if meta.is_dir() {
            dirs.push(rel);
            walk(base, &p, files, dirs);
        } else {
            let mode = meta.permissions().mode() & 0o7777;
            files.insert(
                mask_name(&rel),
                (std::fs::read(&p).unwrap_or_default(), mode),
            );
        }
    }
}

fn mails(side: &Path) -> Vec<(String, String)> {
    let Ok(rd) = std::fs::read_dir(side.join("mail")) else {
        return Vec::new();
    };
    // macOS `wc -l` pads the count: order by the number, not the name.
    let mut calls: Vec<(u32, PathBuf)> = rd
        .flatten()
        .map(|e| {
            let n = e.file_name().to_string_lossy().trim().parse().unwrap();
            (n, e.path())
        })
        .collect();
    calls.sort();
    calls
        .iter()
        .map(|(_, d)| {
            let r = |f: &str| std::fs::read(d.join(f)).unwrap().escape_ascii().to_string();
            (r("args"), r("body"))
        })
        .collect()
}

fn collect(
    side: &Path,
    stdout: &[u8],
    stderr_empty: bool,
    ok: bool,
    outcome: String,
    notes: Vec<String>,
) -> Side {
    let tasks = side.join("tasks");
    let (mut files, mut dirs) = (BTreeMap::new(), Vec::new());
    walk(&tasks, &tasks, &mut files, &mut dirs);
    dirs.sort();
    assert!(!tasks.join("inbox").exists(), "inbox/ never exists");
    Side {
        stdout: stdout
            .escape_ascii()
            .to_string()
            .replace(&*side.to_string_lossy(), "<SIDE>"),
        stderr_empty,
        ok,
        outcome,
        mails: mails(side),
        notifications: notes,
        files,
        dirs,
    }
}

fn run_cases(cases: &[Case]) {
    let _serial = serial();
    let fx = Fixture::new();
    let root = fx.root();
    let src = ai_scheduled_source();
    let fns = root.join("app/route-fns.sh");
    std::fs::write(&fns, cut_functions(&src, &FUNCTIONS)).unwrap();
    let readout = readout(&src);

    let mut script = String::from("set +e -uo pipefail\nsource \"$HOME/app/route-fns.sh\"\n");
    script.push_str("export PATH=\"$HOME/.local/bin:$PATH\"\n");
    let mut rust = Vec::new();
    for (n, c) in cases.iter().enumerate() {
        let dir = root.join(format!("c{n}"));
        let (bash, rs) = (dir.join("bash"), dir.join("rust"));
        for side in [&bash, &rs] {
            std::fs::create_dir_all(side.join("tasks")).unwrap();
            (c.setup)(&side.join("tasks"));
        }
        std::fs::write(dir.join("text"), &c.text).unwrap();
        let routes = c
            .routes
            .iter()
            .map(|r| match r {
                Route::Brief => "brief",
                Route::Message => "message",
            })
            .collect::<Vec<_>>()
            .join("\n");

        // bash
        let mailer = install_mailer(&bash, c.mailer);
        let mut assigns = String::new();
        for line in c.cfg.lines() {
            let (k, v) = line.split_once('=').unwrap();
            assigns.push_str(&format!("{k}={}\n", sq(v)));
        }
        let b = bash.to_string_lossy();
        script.push_str(&format!(
            "(\n{assigns}agent_mail_cmd={mailer}\n{readout}\
             TASKS_DIR={tasks}; BRIEFS_DIR=\"$TASKS_DIR/briefs\"; BRIEFS_DONE_DIR=\"$TASKS_DIR/briefs/done\"\n\
             export NOTIFY_LOG={notes}\n\
             text=$(cat {text}; printf x); text=${{text%x}}\n\
             deliver_operator_routes watch liaison {perm} {routes} \"$text\" > {out} 2> {err}\n\
             echo \"$?\" > {status}\n\
             printf '%s' \"$ROUTES_OUTCOME\" > {outcome}\n)\n",
            mailer = sq(&mailer.to_string_lossy()),
            tasks = sq(&format!("{b}/tasks")),
            notes = sq(&format!("{b}/notify")),
            text = sq(&dir.join("text").to_string_lossy()),
            perm = c.perm.as_str(),
            routes = sq(&routes),
            out = sq(&format!("{b}/stdout")),
            err = sq(&format!("{b}/stderr")),
            status = sq(&format!("{b}/status")),
            outcome = sq(&format!("{b}/outcome")),
        ));

        // Rust
        let mailer = install_mailer(&rs, c.mailer);
        let cfg = format!("{}agent_mail_cmd={}\n", c.cfg, mailer.display());
        let ctx = Ctx {
            tree: Tree::new(rs.join("tasks")),
            cfg: Config::parse(&cfg, root),
            providers_dir: None,
            home: root.to_path_buf(),
        };
        let settings = Settings::from_config(&ctx.cfg);
        let notifier = LogNotifier::default();
        let deps = JobsDeps {
            notifier: &notifier,
            now: &fixed_now,
            path: Some(std::ffi::OsStr::new("/usr/bin:/bin")),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let r = deliver_operator_routes(
            &ctx, &settings, "watch", "liaison", c.perm, c.routes, &c.text, &deps, &mut out,
            &mut err,
        );
        let side = collect(
            &rs,
            &out,
            err.is_empty(),
            r.is_ok(),
            r.clone().ok().flatten().unwrap_or_default(),
            notifier.0.take(),
        );
        rust.push((side, r));
    }

    let run = fx.bash_lib(&script);
    assert!(
        run.status.success(),
        "bash: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stderr),
        "",
        "the harness itself"
    );

    for (n, (c, (rust, r))) in cases.iter().zip(rust).enumerate() {
        let bash = root.join(format!("c{n}/bash"));
        let read = |f: &str| std::fs::read(bash.join(f)).unwrap();
        let status = String::from_utf8(read("status")).unwrap();
        let notes = std::fs::read_to_string(bash.join("notify"))
            .map(|s| s.lines().map(str::to_owned).collect())
            .unwrap_or_default();
        let mut want = collect(
            &bash,
            &read("stdout"),
            read("stderr").is_empty(),
            status.trim() == "0",
            String::from_utf8(read("outcome")).unwrap(),
            notes,
        );
        if c.stderr_differs {
            assert!(
                !want.stderr_empty,
                "{}: bash prints basename's error",
                c.label
            );
            want.stderr_empty = rust.stderr_empty;
        }
        assert!(
            matches!(status.trim(), "0" | "1"),
            "{}: status {status}",
            c.label
        );
        assert_eq!(rust, want, "{}", c.label);
        // `None` exactly when bash leaves ROUTES_OUTCOME empty.
        if let Ok(o) = r {
            assert_eq!(o.is_none(), want.outcome.is_empty(), "{}", c.label);
        }
    }
}

#[test]
fn routes_match_bash() {
    bashref_test!();
    run_cases(&cases());
}

fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

/// The brief write sites only an ordinary user can fail (root ignores mode
/// bits); `scripts/test-linux` runs this again as nobody. errexit is off in
/// bash: with `briefs/` read-only, `mktemp`, the redirection and `mv` each
/// fail and print, and the brief still counts (the log line, `briefs=`,
/// the notification). Rust prints one line of its own instead.
#[test]
fn routes_nonroot_matches_bash() {
    bashref_test!();
    if is_root() {
        eprintln!("skipped: running as root, modes are ignored");
        return;
    }
    let c = Case {
        setup: |t| {
            std::fs::create_dir_all(t.join("briefs")).unwrap();
            std::fs::set_permissions(t.join("briefs"), std::fs::Permissions::from_mode(0o555))
                .unwrap();
        },
        ..case(
            "briefs/ read-only",
            MAIL,
            BOTH,
            format!("{}{}", msg("subject: s", "b"), brief("slug: ro", "b")),
        )
    };
    run_cases(&[c]);
}
