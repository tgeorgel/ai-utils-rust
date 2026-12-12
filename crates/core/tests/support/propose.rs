//! `ai-propose` fixtures: the tree `test_propose.sh` builds, the scriptable
//! `stub` provider, and both sides of a comparison (bash `ai-propose` and
//! Rust `propose::run`), compared as bytes.
//!
//! The bash side runs a copy of `reference/ai-utils/ai-propose` next to
//! `lib.sh`, `providers/stub.sh` (`script.sh` plus a hook recording the
//! call's working directory listing) and `config`, with `HOME` the fixture
//! root and the `date` shim at the fixed instant.

use super::launcher::Fixture;
use super::run::LogNotifier;
use super::sched::fixed_now;
use ai_core::propose::{Mode, ProposeDeps, run};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The runner of every case.
pub const RUNNER: &str = "stub";

/// Appended to the provider: records `ls -A` of the call's working
/// directory (`calls/N.workdir`), so "empty at call time" is compared.
pub const WORKDIR_HOOK: &str =
    "\nstub_hook() { ls -A \"$3\" > \"$stub_dir/calls/$n.workdir\" 2>&1; }\n";

/// The directories `test_propose.sh` creates.
pub const DIRS: [&str; 7] = [
    "inbox",
    "review",
    "done",
    "run",
    "backlog-for-review",
    "briefs/done",
    ".locks",
];

/// A propose fixture: `app/ai-propose`, the `stub` provider, `config` =
/// `default_runner=stub` + `extra`, and the tree of `test_propose.sh`.
pub struct Px {
    pub fx: Fixture,
    pub cfg: String,
}

impl Px {
    pub fn new(extra: &str) -> Px {
        let fx = Fixture::new();
        let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils");
        fs::copy(
            reference.join("ai-propose"),
            fx.root().join("app/ai-propose"),
        )
        .expect("copy ai-propose");
        fx.script_provider(RUNNER);
        let p = fx.root().join(format!("app/providers/{RUNNER}.sh"));
        let mut f = fs::OpenOptions::new().append(true).open(p).unwrap();
        std::io::Write::write_all(&mut f, WORKDIR_HOOK.as_bytes()).unwrap();
        for d in DIRS {
            fs::create_dir_all(fx.tasks().join(d)).unwrap();
        }
        let cfg = fx.config(&format!("default_runner={RUNNER}\n{extra}"));
        Px { fx, cfg }
    }

    pub fn tasks(&self) -> &Path {
        self.fx.tasks()
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.tasks().join(rel)
    }

    /// Writes `tasks/<rel>`, creating its directory.
    pub fn put(&self, rel: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }

    pub fn read(&self, rel: &str) -> Vec<u8> {
        fs::read(self.path(rel)).unwrap()
    }

    /// Scripts the answer of call `n`: its status, an optional stderr
    /// line, and the response bytes.
    pub fn respond(&self, n: usize, rc: i32, stderr: Option<&str>, text: impl AsRef<[u8]>) {
        let mut body = format!("rc={rc}\n").into_bytes();
        if let Some(e) = stderr {
            body.extend_from_slice(format!("stderr={e}\n").as_bytes());
        }
        body.extend_from_slice(text.as_ref());
        fs::write(self.fx.root().join(format!("script/responses/{n}")), body).unwrap();
    }

    /// The number of calls recorded so far.
    pub fn call_count(&self) -> usize {
        self.fx.calls().len()
    }

    /// The Rust side's context.
    pub fn ctx(&self) -> ai_core::ctx::Ctx {
        super::eval::ctx(&self.fx, &self.cfg)
    }
}

/// One invocation's output and what it left behind, masked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub stdout: Bytes,
    pub stderr: Bytes,
    pub status: i32,
    pub notifications: Vec<String>,
    pub calls: Vec<Call>,
    /// Every file under `tasks/`: relative path to (bytes, mode).
    pub tree: BTreeMap<String, (Bytes, u32)>,
}

/// Bytes shown as text where they are UTF-8, escaped otherwise.
#[derive(Clone, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

impl std::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match std::str::from_utf8(&self.0) {
            Ok(s) => write!(f, "{s:?}"),
            Err(_) => write!(f, "b\"{}\"", self.0.escape_ascii()),
        }
    }
}

/// One `ai_run` call: prompt, args (model, `<WORKDIR>`, timeout), the
/// working directory's listing at call time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub prompt: Bytes,
    pub args: Vec<String>,
    pub workdir: String,
}

pub fn replace_bytes(b: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return b.to_vec();
    }
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

fn mask(px: &Px, b: &[u8]) -> Bytes {
    mask_root(px.fx.root(), b)
}

/// `b` with every occurrence of the fixture root as `<TREE>`.
pub fn mask_root(root: &Path, b: &[u8]) -> Bytes {
    Bytes(replace_bytes(b, root.as_os_str().as_bytes(), b"<TREE>"))
}

fn calls(px: &Px) -> Vec<Call> {
    calls_of(&px.fx)
}

/// Every call the `stub` provider recorded in `fx`, masked: the prompt
/// (`<TREE>`), the working directory as `<WORKDIR>`, and its listing at
/// call time (`WORKDIR_HOOK`).
pub fn calls_of(fx: &Fixture) -> Vec<Call> {
    let dir = fx.root().join("script/calls");
    fx.calls()
        .into_iter()
        .enumerate()
        .map(|(i, c)| Call {
            prompt: mask_root(fx.root(), &c.prompt),
            args: c
                .args
                .iter()
                .enumerate()
                .map(|(k, a)| {
                    if k == 1 {
                        "<WORKDIR>".to_owned()
                    } else {
                        a.clone()
                    }
                })
                .collect(),
            workdir: fs::read_to_string(dir.join(format!("{}.workdir", i + 1)))
                .unwrap_or_else(|_| "<none>".into()),
        })
        .collect()
}

/// Every file under `tasks/` (bytes masked, mode).
pub fn tree(px: &Px) -> BTreeMap<String, (Bytes, u32)> {
    fn go(px: &Px, dir: &Path, out: &mut BTreeMap<String, (Bytes, u32)>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let meta = fs::symlink_metadata(&p).unwrap();
            if meta.is_dir() {
                go(px, &p, out);
                continue;
            }
            let rel = p.strip_prefix(px.tasks()).unwrap();
            let bytes = fs::read(&p).unwrap_or_else(|_| b"<unreadable>".to_vec());
            out.insert(
                rel.as_os_str().as_bytes().escape_ascii().to_string(),
                (mask(px, &bytes), meta.permissions().mode() & 0o7777),
            );
        }
    }
    let mut out = BTreeMap::new();
    go(px, px.tasks(), &mut out);
    out
}

fn side(px: &Px, stdout: &[u8], stderr: &[u8], status: i32, notes: Vec<String>) -> Side {
    Side {
        stdout: mask(px, stdout),
        stderr: mask(px, stderr),
        status,
        notifications: notes
            .iter()
            .map(|n| String::from_utf8_lossy(&mask(px, n.as_bytes()).0).into_owned())
            .collect(),
        calls: calls(px),
        tree: tree(px),
    }
}

fn cli(mode: Mode, slug: &str) -> Vec<String> {
    let mut v = Vec::new();
    match mode {
        Mode::Draft => {}
        Mode::Apply => v.push("--apply".to_owned()),
        Mode::Context => v.push("--context".to_owned()),
    }
    v.push(slug.to_owned());
    v
}

/// bash `ai-propose [--apply|--context] <slug>`.
pub fn bash_side(px: &Px, mode: Mode, slug: &str) -> Side {
    let args = cli(mode, slug);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cmd = px.fx.command("ai-propose", &args, &[]);
    let cwd = px.fx.root().join("cwd");
    fs::create_dir_all(&cwd).unwrap();
    cmd.current_dir(&cwd);
    let log = px.fx.root().join("notify.txt");
    let _ = fs::remove_file(&log);
    let out = super::launcher::output_retrying(&mut cmd);
    let notes = fs::read_to_string(&log)
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    side(
        px,
        &out.stdout,
        &out.stderr,
        out.status.code().unwrap_or(-1),
        notes,
    )
}

/// `propose::run` on the same arguments, at the fixed instant.
pub fn rust_side_wait(px: &Px, mode: Mode, slug: &str, lock_wait: Duration) -> Side {
    let ctx = px.ctx();
    let notifier = LogNotifier::default();
    let utc = |e: i64| {
        chrono::DateTime::from_timestamp(e, 0)
            .unwrap()
            .fixed_offset()
    };
    let deps = ProposeDeps {
        notifier: &notifier,
        now: &fixed_now,
        local_time: &utc,
        lock_wait,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = run(&ctx, mode, slug, &deps, &mut out, &mut err);
    let notes = notifier.0.take();
    side(px, &out, &err, i32::from(rc), notes)
}

pub fn rust_side(px: &Px, mode: Mode, slug: &str) -> Side {
    rust_side_wait(px, mode, slug, Duration::from_secs(30))
}

impl Side {
    pub fn out(&self) -> String {
        String::from_utf8_lossy(&self.stdout.0).into_owned()
    }
    pub fn err(&self) -> String {
        String::from_utf8_lossy(&self.stderr.0).into_owned()
    }
}

/// `test_propose.sh`'s brief path (`$T/briefs/done/demo-brief.md`).
pub fn brief(px: &Px) -> String {
    format!("{}/briefs/done/demo-brief.md", px.tasks().display())
}

/// `test_propose.sh`'s three tasks: `review/2026-11-06_first.md`, its
/// sibling `inbox/2026-11-06_second.md`, and `inbox/2026-11-06_other.md`
/// of another brief.
pub fn shell_tree(px: &Px) {
    let b = brief(px);
    let t = px.tasks().display().to_string();
    px.put(
        "review/2026-11-06_first.md",
        format!(
            "## Project\ndemo\n\n## Brief\n{b}\n\n## Acceptance Criteria\n- sed -n '31,62p' cols prints 32 names\n- dup line\n- dup line\n\n## Evaluator Feedback (Attempt 1)\n- [FAIL] sed -n '31,62p' starts at the CREATE line\n\n## Retries\n1\n"
        ),
    );
    px.put(
        "inbox/2026-11-06_second.md",
        format!("## Brief\n{b}\n\n## Acceptance Criteria\n- sed -n '31,62p' cols again\n"),
    );
    px.put(
        "inbox/2026-11-06_other.md",
        format!(
            "## Brief\n{t}/briefs/done/another-brief.md\n\n## Acceptance Criteria\n- sed -n '31,62p' unrelated\n"
        ),
    );
}

/// `test_propose.sh`'s first answer: three edits to keep, three to reject.
pub const ANSWER: &str = "===CAUSE===
category: bad-criterion
Line 31 is the CREATE TABLE line; the columns are on 32-63.
===EDIT 2026-11-06_first.md===
---OLD---
- sed -n '31,62p' cols prints 32 names
---NEW---
- sed -n '32,63p' cols prints 32 names
===END EDIT===
===EDIT 2026-11-06_second.md===
---OLD---
- sed -n '31,62p' cols again
---NEW---
- sed -n '32,63p' cols again
===END EDIT===
===EDIT 2026-11-06_first.md===
---OLD---
- dup line
---NEW---
- single line
===END EDIT===
===EDIT 2026-11-06_other.md===
---OLD---
- sed -n '31,62p' unrelated
---NEW---
- changed
===END EDIT===
===EDIT 2026-11-06_first.md===
---OLD---
- [FAIL] sed -n '31,62p' starts at the CREATE line
---NEW---
- [PASS] rewritten history
===END EDIT===
===EDIT ../../etc/2026-11-06_first.md===
---OLD---
## Project
demo
---NEW---
## Project
DEMO
===END EDIT===
===COMMANDS===
none
===END===
";
