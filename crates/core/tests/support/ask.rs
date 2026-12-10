//! `ai-ask` fixtures: the tree `test_ask.sh` builds (a tasks tree, an
//! agents root, a journal), the scriptable `stub` provider, and both sides
//! of a comparison (bash `ai-ask` and Rust `ask::run`), compared as bytes.
//!
//! The bash side runs a copy of `reference/ai-utils/ai-ask` next to
//! `lib.sh`, `providers/stub.sh` (`script.sh` plus the working-directory
//! hook of `support::propose`) and `config`, with `HOME` the fixture root.
//! Its `TZ` is the invocation's; the Rust side formats `.run` epochs with a
//! `local_time` of the same fixed offset.

use super::launcher::Fixture;
use super::propose::{Bytes, Call, WORKDIR_HOOK, calls_of, mask_root};
use ai_core::ask::{AskArgs, AskDeps, run};
use chrono::{DateTime, FixedOffset};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The runner of every case.
pub const RUNNER: &str = "stub";

/// `test_ask.sh`'s config, on the `stub` runner (`default_runner` names a
/// provider that does not exist, so only `ask_runner` can answer).
pub const BASE: &str = "default_runner=nonexistent\nask_runner=stub\nauth_cooldown_min=30\nagents_root=$HOME/agents\nbrain_root=$HOME/brain\n";

/// `date -d '2026-10-05 20:13' +%s` under `TZ=UTC`.
pub const RUN_EPOCH: i64 = 1_791_231_180;

/// An ask fixture: `app/ai-ask`, the `stub` provider, `config` = `cfg`.
pub struct Ax {
    pub fx: Fixture,
    pub cfg: String,
    /// The Rust side's `Ctx::cli_path` (`vendor_codex`).
    pub cli_path: Option<std::ffi::OsString>,
}

impl Ax {
    pub fn new(cfg: &str) -> Ax {
        let fx = Fixture::new();
        let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils");
        fs::copy(reference.join("ai-ask"), fx.root().join("app/ai-ask")).expect("copy ai-ask");
        fx.script_provider(RUNNER);
        let p = fx.root().join(format!("app/providers/{RUNNER}.sh"));
        let mut f = fs::OpenOptions::new().append(true).open(p).unwrap();
        std::io::Write::write_all(&mut f, WORKDIR_HOOK.as_bytes()).unwrap();
        for d in ["tasks/scheduled/.state", "agents", "brain/personal/journal"] {
            fs::create_dir_all(fx.root().join(d)).unwrap();
        }
        let cfg = fx.config(cfg);
        Ax {
            fx,
            cfg,
            cli_path: None,
        }
    }

    pub fn root(&self) -> &Path {
        self.fx.root()
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root().join(rel)
    }

    /// Writes `<root>/<rel>`, creating its directory.
    pub fn put(&self, rel: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }

    /// Scripts the answer of call `n`: its status, an optional stderr
    /// line, and the response bytes.
    pub fn respond(&self, n: usize, rc: i32, stderr: Option<&str>, text: impl AsRef<[u8]>) {
        let mut body = format!("rc={rc}\n").into_bytes();
        if let Some(e) = stderr {
            body.extend_from_slice(format!("stderr={e}\n").as_bytes());
        }
        body.extend_from_slice(text.as_ref());
        fs::write(self.root().join(format!("script/responses/{n}")), body).unwrap();
    }

    /// Scripts the next call.
    pub fn answer(&self, rc: i32, stderr: Option<&str>, text: impl AsRef<[u8]>) {
        self.respond(self.call_count() + 1, rc, stderr, text);
    }

    pub fn call_count(&self) -> usize {
        self.fx.calls().len()
    }

    pub fn ctx(&self) -> ai_core::ctx::Ctx {
        let mut ctx = super::eval::ctx(&self.fx, &self.cfg);
        ctx.cli_path = self.cli_path.clone();
        ctx
    }

    /// The vendor path: the real `providers/codex.sh` beside the stub, and
    /// a file-scripted fake `codex` in `bin/` (first on bash's `PATH`, and
    /// first on the Rust side's `cli_path`, then the process `PATH`).
    pub fn vendor_codex(&mut self) -> super::fakecli::Scripted {
        super::fakecli::vendor_codex(&self.fx, &mut self.cli_path)
    }
}

/// `test_ask.sh`'s fixtures: agents `mail` (two routines, `inbound`
/// published with a ledger, a run, an oversized snapshot and a report;
/// `weekly` defined only) and `idle` (none).
pub fn shell_tree(ax: &Ax) {
    ax.put(
        "agents/mail/AGENT.md",
        "## Domain: Customer mail into briefs\n## Permission-Ceiling: propose\n\nCHARTER-BODY\n",
    );
    ax.put("agents/idle/AGENT.md", "## Domain: Nothing yet\n");
    ax.put(
        "agents/mail/routines/inbound.md",
        "## Kind: monitor\n## Schedule: every:1h\n## Agent: mail\n\nDEFINITION-DRAFT\n",
    );
    ax.put(
        "tasks/scheduled/inbound.md",
        "## Kind: monitor\n## Schedule: every:1h\n## Agent: mail\n\nDEFINITION-PUBLISHED\n",
    );
    ax.put(
        "agents/mail/routines/weekly.md",
        "## Kind: monitor\n## Schedule: daily\n## Agent: mail\n\nDEFINITION-WEEKLY\n",
    );
    ax.put(
        "tasks/scheduled/.state/inbound.memory.md",
        "2026-10-05 20:08 | perm=propose | signal=no | nothing\n2026-10-05 20:13 | perm=propose | signal=yes | messages=2, briefs=b1, report=monitor-inbound-2026-10-05.md\n",
    );
    ax.put(
        "tasks/scheduled/.state/inbound.run",
        format!("{RUN_EPOCH}\n"),
    );
    ax.put(
        "tasks/scheduled/.state/inbound.snapshot.md",
        format!("SNAPSHOT-START\n{}\n", "x".repeat(9000)),
    );
    ax.put(
        "brain/personal/journal/monitor-inbound-2026-10-05.md",
        "REPORT-BODY\n",
    );
}

/// The zone of an invocation: bash's `TZ` and the matching fixed offset.
#[derive(Debug, Clone, Copy)]
pub struct Zone {
    pub tz: &'static str,
    pub east_secs: i32,
}

pub const UTC: Zone = Zone {
    tz: "UTC",
    east_secs: 0,
};

/// A POSIX zone (no tzdata needed): UTC+05:30, no DST.
pub const PLUS_0530: Zone = Zone {
    tz: "AAA-05:30",
    east_secs: 5 * 3600 + 30 * 60,
};

/// One invocation.
#[derive(Debug, Clone)]
pub struct Inv {
    /// The agent argument; `None` lists.
    pub agent: Option<String>,
    /// The question words (bash joins them with one space; so does 1c).
    pub words: Vec<String>,
    pub context: bool,
    /// Stdin when it is not a terminal. For `None`, bash gets `/dev/null`
    /// (it reads it as empty, which refuses alike), or the terminal under
    /// `tty`.
    pub stdin: Option<Vec<u8>>,
    /// Stderr is a terminal (bash runs under `script`).
    pub tty: bool,
    pub zone: Zone,
    /// The Rust side's clock; `None` is the real one (bash's `find -mmin`
    /// reads it).
    pub now: Option<DateTime<FixedOffset>>,
}

impl Inv {
    pub fn list() -> Inv {
        Inv {
            agent: None,
            words: Vec::new(),
            context: false,
            stdin: None,
            tty: false,
            zone: UTC,
            now: None,
        }
    }
    pub fn ask(agent: &str, words: &[&str]) -> Inv {
        Inv {
            agent: Some(agent.to_owned()),
            words: words.iter().map(|w| (*w).to_owned()).collect(),
            ..Inv::list()
        }
    }
    pub fn context(agent: &str) -> Inv {
        Inv {
            context: true,
            ..Inv::ask(agent, &[])
        }
    }
    pub fn stdin(mut self, b: impl AsRef<[u8]>) -> Inv {
        self.stdin = Some(b.as_ref().to_vec());
        self
    }
    pub fn tty(mut self) -> Inv {
        self.tty = true;
        self
    }
    pub fn now(mut self, t: DateTime<FixedOffset>) -> Inv {
        self.now = Some(t);
        self
    }
    pub fn zone(mut self, z: Zone) -> Inv {
        self.zone = z;
        self
    }
    fn cli(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(a) = &self.agent {
            v.push(a.clone());
        }
        if self.context {
            v.push("--context".to_owned());
        }
        v.extend(self.words.iter().cloned());
        v
    }
}

/// One file under the fixture root (call records excluded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub bytes: Bytes,
    pub mode: u32,
    /// Nanoseconds; compared within one side, before and after.
    pub mtime: i128,
}

/// Every file, directory and symlink under the fixture root but the
/// fixture's own machinery (`script/`, `out/`, `bin/`, `cwd/`, and `app/`
/// except `app/agents`).
pub fn snapshot(root: &Path) -> BTreeMap<String, Entry> {
    fn go(root: &Path, dir: &Path, out: &mut BTreeMap<String, Entry>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap();
            // The stub's records, the tty capture, the scripts and shims:
            // all but `app/agents` (bash's default agents root).
            let skip = match rel.to_str() {
                Some("script" | "out" | "bin" | "cwd") => true,
                Some(r) => r.starts_with("app/") && r != "app/agents",
                None => false,
            };
            if skip {
                continue;
            }
            let meta = fs::symlink_metadata(&p).unwrap();
            let bytes = if meta.file_type().is_symlink() {
                let mut b = b"-> ".to_vec();
                b.extend_from_slice(fs::read_link(&p).unwrap().as_os_str().as_bytes());
                b
            } else if meta.is_dir() {
                b"<dir>".to_vec()
            } else {
                fs::read(&p).unwrap_or_else(|_| b"<unreadable>".to_vec())
            };
            let mtime = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
            out.insert(
                rel.as_os_str().as_bytes().escape_ascii().to_string(),
                Entry {
                    bytes: mask_root(root, &bytes),
                    mode: meta.permissions().mode() & 0o7777,
                    mtime,
                },
            );
            if meta.is_dir() {
                go(root, &p, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    go(root, root, &mut out);
    out
}

/// One invocation's output, masked, and the tree after it (no mtimes:
/// those are compared before/after on each side, by `assert_untouched`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub stdout: Bytes,
    pub stderr: Bytes,
    pub status: i32,
    pub calls: Vec<Call>,
    pub tree: BTreeMap<String, (Bytes, u32)>,
}

impl Side {
    pub fn out(&self) -> String {
        String::from_utf8_lossy(&self.stdout.0).into_owned()
    }
    pub fn err(&self) -> String {
        String::from_utf8_lossy(&self.stderr.0).into_owned()
    }
}

fn side(ax: &Ax, stdout: &[u8], stderr: &[u8], status: i32) -> Side {
    Side {
        stdout: mask_root(ax.root(), stdout),
        stderr: mask_root(ax.root(), stderr),
        status,
        calls: calls_of(&ax.fx),
        tree: snapshot(ax.root())
            .into_iter()
            .map(|(k, e)| (k, (e.bytes, e.mode)))
            .collect(),
    }
}

/// Panics when `f` changed anything under the fixture root (bytes, mode,
/// mtime): `ai-ask` writes nothing anywhere.
pub fn assert_untouched<T>(ax: &Ax, what: &str, f: impl FnOnce() -> T) -> T {
    let before = snapshot(ax.root());
    let r = f();
    let after = snapshot(ax.root());
    pretty_assertions::assert_eq!(before, after, "{what}: ai-ask wrote something");
    r
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// bash `ai-ask <inv>`. Under `tty`, it runs inside `script` (fd 2 a
/// terminal, stdout to `out/stdout`); the transcript is its stderr, `\r`
/// dropped.
pub fn bash_side(ax: &Ax, inv: &Inv) -> Side {
    let args = inv.cli();
    let tz = [("TZ", inv.zone.tz)];
    let cwd = ax.root().join("cwd");
    fs::create_dir_all(&cwd).unwrap();
    if inv.tty {
        let outdir = ax.root().join("out");
        fs::create_dir_all(&outdir).unwrap();
        let line = std::iter::once(ax.root().join("app/ai-ask").display().to_string())
            .chain(args.iter().cloned())
            .map(|a| quote(&a))
            .collect::<Vec<_>>()
            .join(" ");
        let stdout_file = outdir.join("stdout");
        let line = format!("{line} >{}", quote(&stdout_file.display().to_string()));
        // The fixture environment of `command`, on `script`.
        let mut cmd = Command::new("script");
        cmd.env_clear();
        for (k, v) in ax.fx.command("ai-ask", &[], &tz).get_envs() {
            if let Some(v) = v {
                cmd.env(k, v);
            }
        }
        cmd.args(["-qec", &line, "/dev/null"])
            .current_dir(&cwd)
            .stdin(Stdio::null());
        let out = super::launcher::output_retrying(&mut cmd);
        let transcript: Vec<u8> = out.stdout.into_iter().filter(|&b| b != b'\r').collect();
        let stdout = fs::read(&stdout_file).unwrap_or_default();
        fs::remove_dir_all(&outdir).unwrap();
        return side(ax, &stdout, &transcript, out.status.code().unwrap_or(-1));
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cmd = ax.fx.command("ai-ask", &argv, &tz);
    cmd.current_dir(&cwd);
    let out = match &inv.stdin {
        None => {
            cmd.stdin(Stdio::null());
            super::launcher::output_retrying(&mut cmd)
        }
        Some(bytes) => {
            let tmp = ax.root().join("cwd/.stdin");
            fs::write(&tmp, bytes).unwrap();
            cmd.stdin(fs::File::open(&tmp).unwrap());
            let out = cmd.output().expect("run ai-ask");
            fs::remove_file(&tmp).unwrap();
            out
        }
    };
    side(
        ax,
        &out.stdout,
        &out.stderr,
        out.status.code().unwrap_or(-1),
    )
}

/// `ask::run` on the same invocation, with `local_time` at the zone's
/// offset, the invocation's clock, and the default agents root
/// `<root>/app/agents` (bash's `$SCRIPT_DIR/agents`).
pub fn rust_side(ax: &Ax, inv: &Inv) -> Side {
    rust_side_counting(ax, inv).0
}

/// `rust_side`, and how many times `ask::run` read stdin.
pub fn rust_side_counting(ax: &Ax, inv: &Inv) -> (Side, usize) {
    let ctx = ax.ctx();
    let question = inv.words.join(" ");
    let reads = std::cell::Cell::new(0);
    let read = || -> std::io::Result<Vec<u8>> {
        reads.set(reads.get() + 1);
        Ok(inv.stdin.clone().unwrap_or_default())
    };
    let args = AskArgs {
        agent: inv.agent.as_deref(),
        question: &question,
        context_only: inv.context,
        stdin: inv
            .stdin
            .as_ref()
            .map(|_| &read as &dyn Fn() -> std::io::Result<Vec<u8>>),
    };
    let east = inv.zone.east_secs;
    let local_time = move |e: i64| -> DateTime<FixedOffset> {
        DateTime::from_timestamp(e, 0)
            .expect("epoch in range")
            .with_timezone(&FixedOffset::east_opt(east).unwrap())
    };
    let fixed = inv.now;
    let now = move || fixed.unwrap_or_else(|| chrono::Utc::now().fixed_offset());
    let default_root = ax.root().join("app/agents");
    let deps = AskDeps {
        default_agents_root: &default_root,
        local_time: &local_time,
        stderr_tty: inv.tty,
        now: &now,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = run(&ctx, &args, &deps, &mut out, &mut err);
    (side(ax, &out, &err, i32::from(rc)), reads.get())
}
