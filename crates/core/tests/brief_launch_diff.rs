//! `brief::launch::{launch, launch_all}` == bash `ai-brief` (launcher mode)
//! and `ai-briefs`: stdout, stderr, exit status, every entry under `tasks/`
//! (files, directories, symlinks), and each tmux `new-session` (session name
//! and brief path, decoded from the stub's capture) against the recorded
//! `BriefLaunch`es.
//!
//! Each scenario builds two fixtures with the same setup (symlinks are part
//! of the tree, so no `clone_tree`): bash runs on one, Rust on the other.
#[macro_use]
mod support;

use ai_core::brief::launch::*;
use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::picker::Sessions;
use ai_core::tree::Tree;
use chrono::{Local, NaiveDateTime};
use pretty_assertions::assert_eq;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use support::launcher::{Fixture, output_retrying};
use support::mask;

/// `find -mmin` ignores the `date` shim: both sides read the real clock.
fn now() -> (SystemTime, NaiveDateTime) {
    (SystemTime::now(), Local::now().naive_local())
}

/// The fixture stub, but appending every non-`has-session` call (arguments
/// separated by 0x1f, one call per line), so a fan-out keeps all of them.
const TMUX_APPEND: &str = r#"#!/bin/bash
if [ "$1" = has-session ]; then
    [ "$3" = "${ACTIVE_SESSION:-}" ]
else
    { printf '%s\037' "$@"; printf '\n'; } >> "$TMUX_CAPTURE"
fi
"#;

struct Active(Option<String>);
impl Sessions for Active {
    fn is_live(&self, s: &str) -> bool {
        self.0.as_deref() == Some(s)
    }
}

#[derive(Default)]
struct Rec(RefCell<Vec<BriefLaunch>>);
impl BriefSpawner for Rec {
    fn spawn(&self, l: &BriefLaunch) -> io::Result<()> {
        self.0.borrow_mut().push(l.clone());
        Ok(())
    }
}

struct Scenario {
    name: &'static str,
    /// `ai-brief` or `ai-briefs`.
    script: &'static str,
    config: &'static str,
    setup: fn(&Fixture),
    /// `@x` stands for `<tasks>/x`.
    args: &'static [&'static str],
    active_session: Option<&'static str>,
    /// A `set -e` stop on `mv`: bash prints `mv: …`, Rust `ai-brief: …`
    /// (the recorded abort-site departure); the rest of the line is compared.
    mv_abort: bool,
}

const ALPHA: &str = "default_runner=alpha\n";
const LONG: &str = "my brief é and a rather long name that runs past fifty bytes";

fn sc(
    name: &'static str,
    script: &'static str,
    config: &'static str,
    args: &'static [&'static str],
    setup: fn(&Fixture),
) -> Scenario {
    Scenario {
        name,
        script,
        config,
        setup,
        args,
        active_session: None,
        mv_abort: false,
    }
}

fn put(fx: &Fixture, rel: &str, body: &str, mtime: u64) {
    let p = fx.tasks().join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, body).unwrap();
    fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(mtime))
        .unwrap();
}

fn link(fx: &Fixture, target_rel: &str, rel: &str) {
    std::os::unix::fs::symlink(fx.tasks().join(target_rel), fx.tasks().join(rel)).unwrap();
}

fn two_briefs(fx: &Fixture) {
    put(fx, "briefs/new.md", "## Project\ndemo\n", 300);
    put(fx, "briefs/b.md", "## Project\ndemo\n", 100);
    put(fx, "briefs/a.md", "## Project\ndemo\n", 100);
    put(fx, "briefs/notes.txt", "not a brief\n", 1);
}

fn cooldown(fx: &Fixture) {
    put(fx, "briefs/a.md", "x\n", 100);
    fs::write(fx.tasks().join(".auth-cooldown-alpha"), "").unwrap();
}

/// A fresh marker for `alpha` and one aged ten minutes for `beta`.
fn aged_cooldowns(fx: &Fixture) {
    put(fx, "briefs/a.md", "x\n", 100);
    fs::write(fx.tasks().join(".auth-cooldown-alpha"), "").unwrap();
    let beta = fx.tasks().join(".auth-cooldown-beta");
    fs::write(&beta, "").unwrap();
    fs::File::options()
        .write(true)
        .open(&beta)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(600))
        .unwrap();
}

const FIVE_MIN: &str = "default_runner=alpha\nauth_cooldown_min=5\n";

fn scenarios() -> Vec<Scenario> {
    vec![
        sc("oldest_brief_first", "ai-brief", ALPHA, &[], two_briefs),
        sc("dotfile_brief_listed", "ai-brief", ALPHA, &[], |fx| {
            put(fx, "briefs/.hidden.md", "x\n", 100);
            put(fx, "briefs/plain.md", "x\n", 200);
        }),
        sc("symlink_brief_not_listed", "ai-brief", ALPHA, &[], |fx| {
            put(fx, "elsewhere/t.md", "x\n", 50);
            fs::create_dir_all(fx.tasks().join("briefs")).unwrap();
            link(fx, "elsewhere/t.md", "briefs/link.md");
            put(fx, "briefs/real.md", "x\n", 900);
        }),
        sc("only_symlink_is_no_brief", "ai-brief", ALPHA, &[], |fx| {
            put(fx, "elsewhere/t.md", "x\n", 50);
            fs::create_dir_all(fx.tasks().join("briefs")).unwrap();
            link(fx, "elsewhere/t.md", "briefs/link.md");
        }),
        sc("no_brief_at_all", "ai-brief", ALPHA, &[], |_| {}),
        sc("cooldown_skips", "ai-brief", ALPHA, &[], cooldown),
        sc(
            "argument_bypasses_cooldown",
            "ai-brief",
            ALPHA,
            &["@briefs/a.md"],
            cooldown,
        ),
        sc(
            "other_runner_not_paused",
            "ai-brief",
            ALPHA,
            &["--runner", "beta"],
            cooldown,
        ),
        sc(
            "session_name_bytes",
            "ai-brief",
            ALPHA,
            &["@briefs/my brief é and a rather long name that runs past fifty bytes.md"],
            |fx| put(fx, &format!("briefs/{LONG}.md"), "x\n", 100),
        ),
        Scenario {
            active_session: Some("=ai-brief-alpha-a"),
            ..sc("live_session_refuses", "ai-brief", ALPHA, &[], two_briefs)
        },
        Scenario {
            // A prefix of the live session is not that session.
            active_session: Some("=ai-brief-alpha-a-2"),
            ..sc(
                "prefix_session_not_live",
                "ai-brief",
                ALPHA,
                &[],
                two_briefs,
            )
        },
        sc(
            "brief_in_run_not_moved",
            "ai-brief",
            ALPHA,
            &["@run/x.md"],
            |fx| put(fx, "run/x.md", "x\n", 100),
        ),
        sc(
            "stamp_from_flag",
            "ai-brief",
            ALPHA,
            &["--runner", "Beta", "@briefs/a.md"],
            |fx| put(fx, "briefs/a.md", "## Project\ndemo\n", 100),
        ),
        sc(
            "stamp_from_brief",
            "ai-brief",
            ALPHA,
            &["@briefs/a.md"],
            |fx| put(fx, "briefs/a.md", "## Runner\nGamma\n", 100),
        ),
        sc(
            "runner_without_provider",
            "ai-brief",
            ALPHA,
            &["--runner", "ghost"],
            two_briefs,
        ),
        sc("no_runner", "ai-brief", "", &[], two_briefs),
        sc(
            "missing_brief_argument",
            "ai-brief",
            ALPHA,
            &["@briefs/gone.md"],
            two_briefs,
        ),
        sc(
            "directory_brief_argument",
            "ai-brief",
            ALPHA,
            &["@briefs/x.md"],
            |fx| fs::create_dir_all(fx.tasks().join("briefs/x.md")).unwrap(),
        ),
        sc(
            "cooldown_minutes_from_config",
            "ai-brief",
            FIVE_MIN,
            &[],
            aged_cooldowns,
        ),
        sc(
            "cooldown_expired",
            "ai-brief",
            FIVE_MIN,
            &["--runner", "beta"],
            aged_cooldowns,
        ),
        sc(
            "mkdir_fails_after_trying_all",
            "ai-brief",
            ALPHA,
            &[],
            |fx| {
                put(fx, "briefs/a.md", "x\n", 100);
                put(fx, "run", "not a directory\n", 100);
            },
        ),
        Scenario {
            mv_abort: true,
            ..sc(
                "symlink_in_run_to_elsewhere",
                "ai-brief",
                ALPHA,
                &["@run/link.md"],
                |fx| {
                    put(fx, "elsewhere/t.md", "x\n", 50);
                    fs::create_dir_all(fx.tasks().join("run")).unwrap();
                    link(fx, "elsewhere/t.md", "run/link.md");
                },
            )
        },
        sc("fan_out_mkdir_fails", "ai-briefs", ALPHA, &[], |fx| {
            put(fx, "briefs", "not a directory\n", 100)
        }),
        sc("fan_out_empty", "ai-briefs", "", &[], |_| {}),
        sc("fan_out_only_skipped_names", "ai-briefs", "", &[], |fx| {
            put(fx, "briefs/.dot.md", "x\n", 1);
            put(fx, "briefs/notes.txt", "x\n", 1);
        }),
        sc("fan_out_counts_failures", "ai-briefs", ALPHA, &[], |fx| {
            put(fx, "briefs/b.md", "x\n", 100);
            put(fx, "briefs/a.md", "## Runner\nbeta\n", 200);
            fs::create_dir_all(fx.tasks().join("briefs/x.md")).unwrap();
            put(fx, "briefs/.dot.md", "x\n", 1);
            put(fx, "elsewhere/t.md", "x\n", 50);
            link(fx, "elsewhere/t.md", "briefs/link.md");
            link(fx, "elsewhere/missing.md", "briefs/broken.md");
            put(fx, &format!("briefs/{LONG}.md"), "x\n", 100);
        }),
        sc(
            "fan_out_with_runner",
            "ai-briefs",
            ALPHA,
            &["--runner", "beta"],
            two_briefs,
        ),
        sc(
            "fan_out_cooldown_bypassed",
            "ai-briefs",
            ALPHA,
            &[],
            cooldown,
        ),
        sc("fan_out_no_runner", "ai-briefs", "", &[], two_briefs),
        Scenario {
            active_session: Some("=ai-brief-alpha-b"),
            ..sc("fan_out_live_session", "ai-briefs", ALPHA, &[], two_briefs)
        },
    ]
}

/// Every entry under `tasks/`, masked: files by content, directories and
/// symlinks (with their target) by kind.
fn entries(fx: &Fixture) -> BTreeMap<String, String> {
    fn walk(fx: &Fixture, dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in fs::read_dir(dir).expect("read dir").flatten() {
            let p = e.path();
            let rel = mask(
                &p.strip_prefix(fx.tasks()).unwrap().to_string_lossy(),
                fx.root(),
            );
            let kind = e.file_type().expect("file type");
            let value = if kind.is_symlink() {
                let t = fs::read_link(&p).unwrap();
                format!("link -> {}", mask(&t.to_string_lossy(), fx.root()))
            } else if kind.is_dir() {
                walk(fx, &p, out);
                "dir".to_owned()
            } else {
                mask(&String::from_utf8_lossy(&fs::read(&p).unwrap()), fx.root())
            };
            out.insert(rel, value);
        }
    }
    let mut out = BTreeMap::new();
    walk(fx, fx.tasks(), &mut out);
    out
}

#[derive(Debug, PartialEq, Eq)]
struct Side {
    stdout: String,
    stderr: String,
    status: i32,
    /// (session, brief path, runner) per spawn, in order.
    spawns: Vec<(String, String, String)>,
    tree: BTreeMap<String, String>,
}

fn build(sc: &Scenario) -> Fixture {
    let fx = Fixture::new();
    fx.config(sc.config);
    for r in ["alpha", "beta"] {
        fx.provider(r);
    }
    (sc.setup)(&fx);
    fx
}

fn resolve(fx: &Fixture, a: &str) -> String {
    match a.strip_prefix('@') {
        Some(rel) => fx.tasks().join(rel).to_string_lossy().into_owned(),
        None => a.to_owned(),
    }
}

/// (session, brief path, runner) of one `new-session` call: the `bash -lc`
/// string decoded by bash itself.
fn decode(call: &str) -> (String, String, String) {
    let args: Vec<&str> = call.split('\x1f').filter(|a| !a.is_empty()).collect();
    assert_eq!(&args[..4], ["new-session", "-d", "-s", args[3]], "{call}");
    assert_eq!(&args[4..6], ["bash", "-lc"], "{call}");
    let line = args.last().unwrap();
    let out = Command::new("bash")
        .args(["-c", r#"eval "set -- $1"; printf '%s\0' "$@""#, "_", line])
        .output()
        .expect("decode");
    let words: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .map(str::to_owned)
        .collect();
    let at = |flag: &str| {
        let i = words.iter().position(|w| w == flag).expect(flag);
        words[i + 1].clone()
    };
    (args[3].to_owned(), at("--run"), at("--runner"))
}

fn bash_side(fx: &Fixture, sc: &Scenario) -> Side {
    let tmux = fx.root().join("bin/tmux");
    fs::write(&tmux, TMUX_APPEND).unwrap();
    fs::set_permissions(&tmux, fs::Permissions::from_mode(0o755)).unwrap();
    let capture = fx.root().join("tmux.txt");
    let _ = fs::remove_file(&capture);
    let args: Vec<String> = sc.args.iter().map(|a| resolve(fx, a)).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let env: Vec<(&str, &str)> = sc
        .active_session
        .map(|s| ("ACTIVE_SESSION", s))
        .into_iter()
        .collect();
    let out = output_retrying(&mut fx.command(sc.script, &args, &env));
    let spawns = fs::read_to_string(&capture)
        .unwrap_or_default()
        .lines()
        .map(|l| {
            let (s, f, r) = decode(l);
            (s, mask(&f, fx.root()), r)
        })
        .collect();
    Side {
        stdout: mask(&String::from_utf8_lossy(&out.stdout), fx.root()),
        stderr: mask(&String::from_utf8_lossy(&out.stderr), fx.root()),
        status: out.status.code().unwrap_or(-1),
        spawns,
        tree: entries(fx),
    }
}

fn rust_side(fx: &Fixture, sc: &Scenario) -> Side {
    let home = fx.root().to_path_buf();
    let ctx = Ctx {
        tree: Tree::new(fx.tasks()),
        cfg: Config::parse(sc.config, &home),
        providers_dir: Some(fx.root().join("app/providers")),
        cli_path: None,
        home,
    };
    let args: Vec<String> = sc.args.iter().map(|a| resolve(fx, a)).collect();
    let (mut runner, mut brief) = (None, None::<PathBuf>);
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--runner" {
            runner = Some(args[i + 1].as_str());
            i += 1;
        } else {
            brief = Some(PathBuf::from(&args[i]));
        }
        i += 1;
    }
    let sessions = Active(sc.active_session.map(str::to_owned));
    let spawner = Rec::default();
    let deps = LaunchDeps {
        sessions: &sessions,
        spawner: &spawner,
        now,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = if sc.script == "ai-briefs" {
        launch_all(&ctx, runner, &deps, &mut out, &mut err)
    } else {
        let arg = brief.as_deref().map(|p| BriefArg {
            path: p,
            as_typed: p.as_os_str(),
        });
        let o = launch(&ctx, runner, arg, &deps, &mut out, &mut err);
        exit_code(&o)
    };
    let spawns = spawner
        .0
        .into_inner()
        .into_iter()
        .map(|l| {
            (
                l.session,
                mask(&l.brief_file.to_string_lossy(), fx.root()),
                l.runner,
            )
        })
        .collect();
    Side {
        stdout: mask(&String::from_utf8_lossy(&out), fx.root()),
        stderr: mask(&String::from_utf8_lossy(&err), fx.root()),
        status: i32::from(status),
        spawns,
        tree: entries(fx),
    }
}

#[test]
fn launch_matches_bash() {
    bashref_test!();
    let all = scenarios();
    for sc in &all {
        let (b, r) = (build(sc), build(sc));
        let mut bash = bash_side(&b, sc);
        let rust = rust_side(&r, sc);
        if sc.mv_abort {
            assert!(bash.stderr.starts_with("mv: "), "{}: {bash:?}", sc.name);
            bash.stderr = bash.stderr.replacen("mv: ", "ai-brief: ", 1);
        }
        assert_eq!(rust, bash, "{}", sc.name);
        eprintln!(
            "  {}: exit {}, {} spawn(s)",
            sc.name,
            bash.status,
            bash.spawns.len()
        );
    }
    eprintln!(
        "brief_launch_diff: {} scenarios compared with bash",
        all.len()
    );
}

#[test]
fn scenario_names_are_unique() {
    let all = scenarios();
    let mut names: Vec<_> = all.iter().map(|s| s.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all.len());
}
