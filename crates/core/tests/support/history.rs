//! `ai-history` fixtures: the tree `test_history.sh` builds (three
//! projects, an alias, a worktree project with its git repository), and
//! both sides of a comparison (bash `ai-history` and Rust `history::run`)
//! on the SAME tree: the list and `--facts` write nothing, so one tree
//! serves both, and both read the same directory order.
//!
//! The bash side runs a copy of `reference/ai-utils/ai-history` next to
//! `lib.sh`, `providers/stub.sh` (`script.sh`) and `config`, with `HOME`
//! the fixture root, from an empty working directory.

use super::launcher::{Fixture, git_in};
use super::propose::{Bytes, mask_root};
use ai_core::history::{HistoryArgs, HistoryDeps, Palette, run};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `test_history.sh`'s config, on the `stub` runner.
pub const BASE: &str = "default_runner=nonexistent\nhistory_runner=stub\nauth_cooldown_min=30\n";

/// The pipeline directories `test_history.sh` creates.
pub const DIRS: [&str; 8] = [
    "projects",
    "inbox",
    "run",
    "review",
    "done",
    "briefs/done",
    "backlog-for-review",
    "suggestions",
];

/// A history fixture: `app/ai-history`, the `stub` provider, `config`.
pub struct Hx {
    pub fx: Fixture,
    pub cfg: String,
}

impl Hx {
    /// The tree of `test_history.sh` before any task: the directories only.
    pub fn new(cfg: &str) -> Hx {
        let hx = Hx::bare(cfg);
        for d in DIRS {
            fs::create_dir_all(hx.fx.tasks().join(d)).unwrap();
        }
        hx
    }

    /// No pipeline directory at all (`tasks/inbox` aside, which the
    /// launcher fixture always makes; removed here).
    pub fn bare(cfg: &str) -> Hx {
        let fx = Fixture::new();
        let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils");
        fs::copy(
            reference.join("ai-history"),
            fx.root().join("app/ai-history"),
        )
        .expect("copy ai-history");
        fx.script_provider("stub");
        fs::remove_dir_all(fx.tasks().join("inbox")).unwrap();
        fs::create_dir_all(fx.root().join("cwd")).unwrap();
        let cfg = fx.config(cfg);
        Hx { fx, cfg }
    }

    pub fn root(&self) -> &Path {
        self.fx.root()
    }

    pub fn tasks(&self) -> &Path {
        self.fx.tasks()
    }

    /// `<tasks>/<rel>`.
    pub fn t(&self, rel: &str) -> PathBuf {
        self.tasks().join(rel)
    }

    /// Writes `<tasks>/<rel>`, creating its directory.
    pub fn put(&self, rel: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let p = self.t(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }

    /// `task <file> <project token> [brief]` of `test_history.sh`.
    pub fn task(&self, rel: &str, project: &str, brief: Option<&str>) -> PathBuf {
        let mut s = format!("# t\n\n## Project\n{project}\n");
        if let Some(b) = brief {
            s.push_str(&format!("\n## Brief\n{b}\n"));
        }
        s.push_str("\n## Context\nx\n");
        self.put(rel, s)
    }

    pub fn call_count(&self) -> usize {
        self.fx.calls().len()
    }

    pub fn ctx(&self) -> ai_core::ctx::Ctx {
        super::eval::ctx(&self.fx, &self.cfg)
    }
}

/// `$B` of `test_history.sh`: the stamped brief path of the demo tasks.
pub fn brief_b(hx: &Hx) -> String {
    hx.t("briefs/done/demo-feature-brief.md")
        .display()
        .to_string()
}

/// `test_history.sh`'s fixtures, in its order.
pub fn shell_tree(hx: &Hx) {
    let b = brief_b(hx);
    hx.put(
        "projects/demo.md",
        "## Working Directory\n`~/Projects/demo/`\n\n## Aliases\n- `demo-alias`\n",
    );
    hx.put(
        "projects/other.md",
        "## Working Directory\n`~/Projects/other/`\n",
    );
    hx.put(
        "projects/idle.md",
        "## Working Directory\n`~/Projects/idle/`\n",
    );

    hx.task(
        "done/2026-10-01_10-00_2026-10-01_first-step.task.md",
        "demo",
        Some(&b),
    );
    hx.put(
        "done/2026-10-01_10-00_2026-10-01_first-step.md",
        "# r\n\n## Summary\n- **Done:** long summary. More text.\n\n## Suggested Commit Message\n```\ndemo: add the first step\n\nbody\n```\n",
    );
    hx.task(
        "done/2026-10-02_09-30_2026-10-02_second-step.task.md",
        "DEMO-Alias",
        Some(&format!("`{b}`")),
    );
    hx.put(
        "done/2026-10-02_09-30_2026-10-02_second-step.md",
        "# r\n\n## Summary\nThe second step works. Details follow.\n",
    );
    hx.put(
        "done/2026-10-02_08-00_2026-10-02_second-step.md",
        "# r\n\n## Summary\nattempt that failed.\n",
    );
    hx.task(
        "done/2026-09-01_08-00_2026-09-01_old-task.task.md",
        "demo",
        Some("see the dossier brief, task 2"),
    );
    hx.put(
        "done/2026-09-01_08-00_2026-09-01_old-task.md",
        "# r\n\n## Summary\nOld.\n",
    );
    hx.task("inbox/2026-10-03_third-step.md", "demo", Some(&b));
    hx.task("review/2026-10-02_broken.md", "demo", None);
    hx.task("backlog-for-review/2026-10-03_proposal.md", "demo", None);
    hx.put(
        "suggestions/follow-up.md",
        "# Suggested follow-up\n\n## Project\ndemo-alias\n",
    );
    hx.task(
        "done/2026-10-05_12-00_2026-10-05_elsewhere.task.md",
        "other",
        None,
    );
    hx.put(
        "done/2026-10-05_12-00_2026-10-05_elsewhere.md",
        "# r\n\n## Summary\nOther.\n",
    );
    hx.task(
        "done/2026-10-05_12-30_2026-10-05_stray.task.md",
        "../@@@",
        None,
    );
    hx.task(
        "done/2026-10-05_12-40_2026-10-05_unknown.task.md",
        "not-a-project",
        None,
    );

    // The worktree project: a hotfix brief started from its own base.
    let repo = hx.root().join("Projects/iso");
    fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
    git_in(&repo, &["branch", "feature/x"]);
    git_in(
        &repo,
        &["checkout", "-q", "-b", "ai/iso-hotfix-brief", "feature/x"],
    );
    git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "fix"]);
    git_in(&repo, &["checkout", "-q", "main"]);
    hx.put(
        "projects/iso.md",
        "## Working Directory\n`~/Projects/iso/`\n\n## Isolation: worktree\n\n## Base Branch: main\n",
    );
    hx.put(
        "briefs/done/iso-hotfix-brief.md",
        "# brief\n\n## Base Branch: feature/x\n",
    );
    hx.task(
        "done/2026-10-04_10-00_2026-10-04_hotfix.task.md",
        "iso",
        Some("~/tasks/briefs/done/iso-hotfix-brief.md"),
    );
}

/// One invocation.
#[derive(Debug, Clone)]
pub struct Inv {
    /// The project argument; `None` lists.
    pub project: Option<String>,
    /// `-n`'s value, when given.
    pub n: Option<String>,
    pub facts: bool,
    /// Stdout is a terminal, colours from the marker `tput` (`MARKERS`).
    pub tty: bool,
}

impl Inv {
    pub fn list() -> Inv {
        Inv {
            project: None,
            n: None,
            facts: false,
            tty: false,
        }
    }
    pub fn facts(project: &str) -> Inv {
        Inv {
            project: Some(project.to_owned()),
            facts: true,
            ..Inv::list()
        }
    }
    pub fn n(mut self, n: &str) -> Inv {
        self.n = Some(n.to_owned());
        self
    }
    pub fn tty(mut self) -> Inv {
        self.tty = true;
        self
    }
    fn cli(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(p) = &self.project {
            v.push(p.clone());
        }
        if self.facts {
            v.push("--facts".to_owned());
        }
        if let Some(n) = &self.n {
            v.push("-n".to_owned());
            v.push(n.clone());
        }
        v
    }
}

/// A `tput` that prints a marker per capability, so the coloured layout
/// can be compared byte for byte.
const TPUT: &str = r#"#!/bin/bash
case "$*" in
    bold) printf '<B>' ;;
    "setaf 1") printf '<R>' ;;
    "setaf 2") printf '<G>' ;;
    "setaf 3") printf '<Y>' ;;
    "setaf 6") printf '<C>' ;;
    dim) printf '<D>' ;;
    sgr0) printf '<0>' ;;
    *) exit 1 ;;
esac
"#;

/// The palette the marker `tput` gives bash.
pub fn markers() -> Palette {
    Palette {
        bold: "<B>".into(),
        red: "<R>".into(),
        green: "<G>".into(),
        yellow: "<Y>".into(),
        cyan: "<C>".into(),
        dim: "<D>".into(),
        reset: "<0>".into(),
    }
}

/// One invocation's output, masked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub stdout: Bytes,
    pub stderr: Bytes,
    pub status: i32,
}

impl Side {
    pub fn out(&self) -> String {
        String::from_utf8_lossy(&self.stdout.0).into_owned()
    }
    pub fn err(&self) -> String {
        String::from_utf8_lossy(&self.stderr.0).into_owned()
    }
}

/// One file under `tasks/`: bytes, mode, mtime (nanoseconds).
pub type Snap = BTreeMap<String, (Vec<u8>, u32, i128)>;

/// Every file, directory and symlink under `tasks/`.
pub fn snapshot(hx: &Hx) -> Snap {
    fn go(root: &Path, dir: &Path, out: &mut Snap) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let meta = fs::symlink_metadata(&p).unwrap();
            let bytes = if meta.file_type().is_symlink() {
                fs::read_link(&p).unwrap().as_os_str().as_bytes().to_vec()
            } else if meta.is_dir() {
                b"<dir>".to_vec()
            } else {
                fs::read(&p).unwrap_or_else(|_| b"<unreadable>".to_vec())
            };
            let mtime = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
            let rel = p.strip_prefix(root).unwrap();
            out.insert(
                rel.as_os_str().as_bytes().escape_ascii().to_string(),
                (bytes, meta.permissions().mode() & 0o7777, mtime),
            );
            if meta.is_dir() {
                go(root, &p, out);
            }
        }
    }
    let mut out = Snap::new();
    go(hx.tasks(), hx.tasks(), &mut out);
    out
}

/// Panics when `f` changed anything under `tasks/` (bytes, mode, mtime)
/// or made an agent call.
pub fn assert_untouched<T>(hx: &Hx, what: &str, f: impl FnOnce() -> T) -> T {
    let (before, calls) = (snapshot(hx), hx.call_count());
    let r = f();
    pretty_assertions::assert_eq!(before, snapshot(hx), "{what}: ai-history wrote something");
    assert_eq!(hx.call_count(), calls, "{what}: an agent call was made");
    r
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn side(hx: &Hx, stdout: &[u8], stderr: &[u8], status: i32) -> Side {
    Side {
        stdout: mask_root(hx.root(), stdout),
        stderr: mask_root(hx.root(), stderr),
        status,
    }
}

/// bash `ai-history <inv>`. Under `tty` it runs inside `script` with the
/// marker `tput` on `PATH`; the transcript (stdout and stderr, `\r`
/// dropped) is its stdout.
pub fn bash_side(hx: &Hx, inv: &Inv) -> Side {
    let args = inv.cli();
    let cwd = hx.root().join("cwd");
    if inv.tty {
        let tput = hx.root().join("bin/tput");
        fs::write(&tput, TPUT).unwrap();
        fs::set_permissions(&tput, fs::Permissions::from_mode(0o755)).unwrap();
        let line = std::iter::once(hx.root().join("app/ai-history").display().to_string())
            .chain(args.iter().cloned())
            .map(|a| quote(&a))
            .collect::<Vec<_>>()
            .join(" ");
        let mut cmd = Command::new("script");
        cmd.env_clear();
        for (k, v) in hx.fx.command("ai-history", &[], &[]).get_envs() {
            if let Some(v) = v {
                cmd.env(k, v);
            }
        }
        cmd.args(["-qec", &line, "/dev/null"])
            .current_dir(&cwd)
            .stdin(Stdio::null());
        let out = super::launcher::output_retrying(&mut cmd);
        fs::remove_file(&tput).unwrap();
        let transcript: Vec<u8> = out.stdout.into_iter().filter(|&b| b != b'\r').collect();
        return side(hx, &transcript, b"", out.status.code().unwrap_or(-1));
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cmd = hx.fx.command("ai-history", &argv, &[]);
    cmd.current_dir(&cwd).stdin(Stdio::null());
    let out = super::launcher::output_retrying(&mut cmd);
    side(
        hx,
        &out.stdout,
        &out.stderr,
        out.status.code().unwrap_or(-1),
    )
}

/// `history::run` on the same invocation: the plain palette, or the marker
/// palette under `tty` (stdout and stderr then read as one transcript).
pub fn rust_side(hx: &Hx, inv: &Inv) -> Side {
    let ctx = hx.ctx();
    let args = HistoryArgs {
        project: inv.project.as_deref(),
        recent_raw: inv.n.as_deref().unwrap_or("15"),
        facts_only: inv.facts,
        refresh: false,
    };
    let palette = if inv.tty { markers() } else { Palette::plain() };
    let now = || chrono::Utc::now().fixed_offset();
    let deps = HistoryDeps {
        now: &now,
        stderr_tty: false,
        palette: &palette,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let rc = run(&ctx, &args, &deps, &mut out, &mut err);
    if inv.tty {
        out.extend_from_slice(&err);
        return side(hx, &out, b"", i32::from(rc));
    }
    side(hx, &out, &err, i32::from(rc))
}
