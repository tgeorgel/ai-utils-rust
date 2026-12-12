//! Bash `ai-scheduled` vs Rust `scheduled::jobs_run` on twin fixtures:
//! stdout, stderr, exit status, notifications, the stub's calls, the mails
//! sent, every file and directory under `tasks/` and every file under the
//! journal directory, all masked (`<TREE>`, `<TS>`).
//!
//! The bash side runs a copy of `ai-scheduled` next to `lib.sh`,
//! `providers/` and `config` (`launcher::Fixture`'s `app/`), with `HOME` the
//! fixture root, `brain_root` inside it and `agent_mail_cmd` a recording
//! mailer whose log path is fixed in the script, so neither side can reach a
//! real relay or a real home.

use super::launcher::{FIXED_EPOCH, Fixture, output_retrying};
use super::run::LogNotifier;
use ai_core::scheduled::{JobsArgs, JobsDeps, JobsOutcome, exit_code, jobs_run};
use chrono::{DateTime, FixedOffset};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The runner of every case: the `script.sh` provider.
pub const RUNNER: &str = "fake";

/// The base config of every case (after `launcher::Fixture::config`'s
/// `stub_dir` line). `$HOME` is the fixture root on both sides.
pub const BASE: &str = "brain_root=$HOME/brain\nagent_mail_cmd=$HOME/fakemail\nagent_mail_to=op@example.test\nagent_mail_reply_to=op+agent@example.test\n";

/// `test_operator_routes.py`'s `MAILER`, with the log directory written in.
pub const MAILER: &str = r#"#!/bin/bash
n=$(ls "$MAIL_LOG" 2>/dev/null | wc -l)
d="$MAIL_LOG/$n"; mkdir -p "$d"
printf '%s\n' "$@" > "$d/args"
printf '%s\n' "$PATH" > "$d/path"
cat > "$d/body"
exit "${MAIL_EXIT:-0}"
"#;

/// A fixture for `ai-scheduled`: `app/ai-scheduled`, the `fake` script
/// provider, the mailer, `config` = `BASE` + `extra`, and no `tasks/inbox`
/// (so "inbox does not exist" means something). `tasks/scheduled/` is not
/// created. Returns the fixture and the config text for the Rust side.
pub fn fixture(extra: &str) -> (Fixture, String) {
    let fx = Fixture::new();
    std::fs::remove_dir(fx.tasks().join("inbox")).expect("remove inbox");
    let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils");
    std::fs::copy(
        reference.join("ai-scheduled"),
        fx.root().join("app/ai-scheduled"),
    )
    .expect("copy ai-scheduled");
    let mailer = MAILER.replace("$MAIL_LOG", &fx.root().join("mail").to_string_lossy());
    let path = fx.root().join("fakemail");
    std::fs::write(&path, mailer).expect("write mailer");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    script_provider(&fx, RUNNER);
    let cfg = fx.config(&format!("{BASE}{extra}"));
    (fx, cfg)
}

/// Writes `tasks/scheduled/<name>`, creating the directory.
pub fn job(fx: &Fixture, name: &str, body: &str) -> PathBuf {
    let dir = fx.tasks().join("scheduled");
    std::fs::create_dir_all(&dir).expect("create scheduled/");
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write job");
    path
}

/// A template job on `schedule` with `extra` header lines and `body`.
pub fn template(schedule: &str, extra: &str, body: &str) -> String {
    format!("## Kind: template\n## Schedule: {schedule}\n{extra}\n{body}")
}

/// One invocation: bash flags and the Rust arguments.
#[derive(Debug, Clone, Copy, Default)]
pub struct Inv {
    pub runner: Option<&'static str>,
    pub job: Option<&'static str>,
    pub force: bool,
    pub dry_run: bool,
    /// `--show-prompt` (with `--dry-run`).
    pub show_prompt: bool,
}

impl Inv {
    pub fn force() -> Inv {
        Inv {
            force: true,
            ..Inv::default()
        }
    }
    pub fn dry_run() -> Inv {
        Inv {
            dry_run: true,
            ..Inv::default()
        }
    }

    /// `--dry-run --show-prompt`.
    pub fn show_prompt() -> Inv {
        Inv {
            dry_run: true,
            show_prompt: true,
            ..Inv::default()
        }
    }

    pub fn cli(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(r) = self.runner {
            v.push(format!("--runner={r}"));
        }
        if let Some(j) = self.job {
            v.push(format!("--job={j}"));
        }
        if self.force {
            v.push("--force".into());
        }
        if self.dry_run {
            v.push("--dry-run".into());
        }
        if self.show_prompt {
            v.push("--show-prompt".into());
        }
        v
    }

    pub fn args(&self) -> JobsArgs<'static> {
        JobsArgs {
            runner_flag: self.runner,
            job_filter: self.job,
            force: self.force,
            dry_run: self.dry_run,
            show_prompt: self.show_prompt,
        }
    }
}

/// One side of a comparison, masked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
    pub notifications: Vec<String>,
    /// `ai_run` calls made, in order.
    pub calls: Vec<Call>,
    /// Mails sent: arguments, body and `PATH`, as bytes (a subject cut at
    /// 200 bytes can split a character).
    pub mails: Vec<Mail>,
    /// Every file under `tasks/`: relative path to (lossy) content.
    pub tree: BTreeMap<String, String>,
    /// Every directory under `tasks/`, relative.
    pub dirs: Vec<String>,
    /// Every file under `<brain_root>/personal/journal/`.
    pub journal: BTreeMap<String, String>,
}

/// One mail as the recording mailer saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub args: Vec<u8>,
    pub body: Vec<u8>,
    /// The mailer's `PATH`, masked, with its trailing newline.
    pub path: String,
}

/// One `ai_run` call as `script.sh` recorded it, masked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub prompt: String,
    /// Model, workdir, timeout.
    pub args: Vec<String>,
    /// The provider that made it.
    pub runner: String,
    /// `calls/N.env`: the worktree and runner variables as the call saw
    /// them.
    pub env: String,
    /// `PATH` as the call saw it (`calls/N.path`, written by the
    /// `stub_hook` this fixture appends to each script provider).
    pub path: String,
}

/// Appended to each script provider: records the call's `PATH`.
pub const PATH_HOOK: &str =
    "\nstub_hook() { printf '%s\\n' \"$PATH\" > \"$stub_dir/calls/$n.path\"; }\n";

/// Installs `providers/<runner>.sh` as `script.sh` plus [`PATH_HOOK`].
pub fn script_provider(fx: &Fixture, runner: &str) {
    fx.script_provider(runner);
    let p = fx.root().join(format!("app/providers/{runner}.sh"));
    let mut f = std::fs::OpenOptions::new().append(true).open(p).unwrap();
    std::io::Write::write_all(&mut f, PATH_HOOK.as_bytes()).unwrap();
}

fn calls(fx: &Fixture) -> Vec<Call> {
    let dir = fx.root().join("script/calls");
    let m = |s: &str| super::mask(s, fx.root());
    fx.calls()
        .into_iter()
        .enumerate()
        .map(|(i, c)| Call {
            prompt: m(&String::from_utf8_lossy(&c.prompt)),
            args: c.args.iter().map(|a| m(a)).collect(),
            runner: c.runner,
            env: m(&std::fs::read_to_string(dir.join(format!("{}.env", i + 1))).unwrap_or_default()),
            path: m(
                &std::fs::read_to_string(dir.join(format!("{}.path", i + 1))).unwrap_or_default(),
            ),
        })
        .collect()
}

/// Tests that write executables and then spawn them in-process (the mail
/// command has no ETXTBSY retry: a fork by another test thread while a
/// script is still open for writing would fail the spawn) take this lock
/// for their whole body, so they run one at a time.
static SPAWNS: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn serial() -> std::sync::MutexGuard<'static, ()> {
    SPAWNS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A relative path as a key: the text when it is UTF-8, else its bytes
/// escaped.
fn key(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    match p.to_str() {
        Some(s) => s.to_owned(),
        None => p.as_os_str().as_bytes().escape_ascii().to_string(),
    }
}

/// Files (masked, `<unreadable>` when they cannot be read) and directories
/// under `base`; nothing when it does not exist.
fn walk(fx: &Fixture, base: &Path) -> (BTreeMap<String, String>, Vec<String>) {
    fn go(
        fx: &Fixture,
        base: &Path,
        dir: &Path,
        files: &mut BTreeMap<String, String>,
        dirs: &mut Vec<String>,
    ) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let rel = key(p.strip_prefix(base).unwrap());
            let kind = e.file_type().expect("file type");
            if kind.is_dir() {
                dirs.push(rel);
                go(fx, base, &p, files, dirs);
            } else {
                let value = match std::fs::read(&p) {
                    Ok(b) => super::mask(&String::from_utf8_lossy(&b), fx.root()),
                    Err(_) => "<unreadable>".to_owned(),
                };
                files.insert(rel, value);
            }
        }
    }
    let (mut files, mut dirs) = (BTreeMap::new(), Vec::new());
    go(fx, base, base, &mut files, &mut dirs);
    dirs.sort();
    (files, dirs)
}

pub fn mails(fx: &Fixture) -> Vec<Mail> {
    let dir = fx.root().join("mail");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    names.sort();
    names
        .iter()
        .map(|d| {
            let r = |f: &str| std::fs::read(d.join(f)).unwrap_or_default();
            Mail {
                args: r("args"),
                body: r("body"),
                path: super::mask(&String::from_utf8_lossy(&r("path")), fx.root()),
            }
        })
        .collect()
}

fn side(fx: &Fixture, stdout: &[u8], stderr: &[u8], status: i32, notes: Vec<String>) -> Side {
    let m = |b: &[u8]| super::mask(&String::from_utf8_lossy(b), fx.root());
    let (tree, dirs) = walk(fx, fx.tasks());
    let (journal, _) = walk(fx, &fx.root().join("brain/personal/journal"));
    Side {
        stdout: m(stdout),
        stderr: m(stderr),
        status,
        notifications: notes.iter().map(|n| m(n.as_bytes())).collect(),
        calls: calls(fx),
        mails: mails(fx),
        tree,
        dirs,
        journal,
    }
}

/// bash `ai-scheduled <inv>`.
pub fn bash_side(fx: &Fixture, inv: &Inv) -> Side {
    let args = inv.cli();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cmd = fx.command("ai-scheduled", &args, &[]);
    // An empty working directory: with nullglob on, the planner's
    // `ls -t done/*.md` on an empty done/ lists the cwd (a recorded
    // departure; Rust never reads the cwd).
    let cwd = fx.root().join("cwd");
    std::fs::create_dir_all(&cwd).expect("create cwd");
    cmd.current_dir(&cwd);
    let log = fx.root().join("notify.txt");
    let _ = std::fs::remove_file(&log);
    let out = output_retrying(&mut cmd);
    let notes = std::fs::read_to_string(&log)
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    side(
        fx,
        &out.stdout,
        &out.stderr,
        out.status.code().unwrap_or(-1),
        notes,
    )
}

/// The instant of the bash `date` shim (`TZ=UTC`).
pub fn fixed_now() -> DateTime<FixedOffset> {
    DateTime::from_timestamp(FIXED_EPOCH, 0)
        .expect("fixed epoch")
        .fixed_offset()
}

/// `jobs_run` on the same arguments, at the fixed instant.
pub fn rust_side(fx: &Fixture, cfg: &str, inv: &Inv) -> (Side, JobsOutcome) {
    let ctx = super::eval::ctx(fx, cfg);
    let path = inherited_path(fx);
    let notifier = LogNotifier::default();
    let deps = JobsDeps {
        notifier: &notifier,
        now: &fixed_now,
        local_time: &super::utc_local,
        path: Some(path.as_os_str()),
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let outcome = jobs_run(&ctx, &inv.args(), &deps, &mut out, &mut err);
    let notes = notifier.0.take();
    let s = side(fx, &out, &err, i32::from(exit_code(&outcome)), notes);
    (s, outcome)
}

/// The `PATH` the bash side inherits (`Fixture::command`): the fixture's
/// `bin/`, then the test process's.
pub fn inherited_path(fx: &Fixture) -> std::ffi::OsString {
    let mut p = std::ffi::OsString::from(fx.root().join("bin").as_os_str());
    p.push(":");
    p.push(std::env::var_os("PATH").unwrap_or_default());
    p
}

/// Sets `path`'s mtime.
pub fn set_mtime(path: &Path, t: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

/// A marker age both clocks agree on: bash's `find -mmin` reads the wall
/// clock, the Rust side the fixed instant. `secs` before the earlier of
/// the two is lapsed for both once `secs` exceeds the window.
pub fn lapsed_mtime(secs: u64) -> std::time::SystemTime {
    let fixed = std::time::SystemTime::from(fixed_now());
    std::time::SystemTime::now().min(fixed) - std::time::Duration::from_secs(secs)
}

/// The later of the two clocks: a marker active for both (a future one is
/// active too).
pub fn fresh_mtime() -> std::time::SystemTime {
    std::time::SystemTime::now().max(std::time::SystemTime::from(fixed_now()))
}

pub fn assert_inbox_absent(side: &Side) {
    assert!(!side.dirs.iter().any(|d| d == "inbox"), "{:?}", side.dirs);
    assert!(!side.tree.keys().any(|k| k.starts_with("inbox")));
}

/// The fixture config: `default_runner=fake`, `brain_root`, the mailer,
/// then `extra` (the mail lines are not implied).
pub fn config(fx: &Fixture, extra: &str) -> String {
    fx.config(&format!(
        "default_runner=fake\nbrain_root=$HOME/brain\nagent_mail_cmd=$HOME/fakemail\n{extra}"
    ))
}

/// Twin fixtures, `prepare`d alike; the Rust config text.
pub fn twins(extra: &str, prepare: &dyn Fn(&Fixture)) -> (Fixture, Fixture, String) {
    let (bx, _) = fixture("");
    let (rx, _) = fixture("");
    config(&bx, extra);
    let cfg = config(&rx, extra);
    prepare(&bx);
    prepare(&rx);
    (bx, rx, cfg)
}

/// Runs `invs` in order on both twins; every pair must be equal. Returns
/// the Rust sides.
pub fn compare(name: &str, extra: &str, prepare: &dyn Fn(&Fixture), invs: &[Inv]) -> Vec<Side> {
    let (bx, rx, cfg) = twins(extra, prepare);
    invs.iter()
        .enumerate()
        .map(|(i, inv)| {
            let bash = bash_side(&bx, inv);
            let (rust, _) = rust_side(&rx, &cfg, inv);
            pretty_assertions::assert_eq!(rust, bash, "{name} #{i} {inv:?}");
            assert_inbox_absent(&rust);
            rust
        })
        .collect()
}

pub fn one(name: &str, extra: &str, prepare: &dyn Fn(&Fixture)) -> Side {
    compare(name, extra, prepare, &[Inv::force()])
        .pop()
        .unwrap()
}

/// Writes `tasks/<rel>`, creating its directory.
pub fn put(fx: &Fixture, rel: &str, text: &str) {
    let p = fx.tasks().join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A marker active on both sides.
pub fn fresh(fx: &Fixture, rel: &str) {
    put(fx, rel, "");
    set_mtime(&fx.tasks().join(rel), fresh_mtime());
}

/// Like [`one`], but stderr is not compared: bash prints each failing
/// tool's message, Rust one line of its own (the departure family). Both
/// must print something.
pub fn one_stderr_differs(name: &str, extra: &str, prepare: &dyn Fn(&Fixture)) -> Side {
    let (bx, rx, cfg) = twins(extra, prepare);
    let inv = Inv::force();
    let mut bash = bash_side(&bx, &inv);
    let (mut rust, _) = rust_side(&rx, &cfg, &inv);
    assert!(!bash.stderr.is_empty() && !rust.stderr.is_empty(), "{name}");
    eprintln!(
        "{name}: bash stderr:\n{}rust stderr:\n{}",
        bash.stderr, rust.stderr
    );
    bash.stderr.clear();
    rust.stderr.clear();
    pretty_assertions::assert_eq!(rust, bash, "{name}");
    rust
}

pub fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}
