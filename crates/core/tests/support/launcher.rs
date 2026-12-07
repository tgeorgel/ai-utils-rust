//! Runs the bash `ai-task` against a throwaway task tree, for parity tests.
//!
//! Modelled on `reference/ai-utils/tests/test_task_picker.py`: copies of
//! `ai-task`, `ai-eval`, `ai-brief`, `ai-briefs` and `lib.sh` in an app dir, a `config`, stub providers, and stub
//! `tmux` and `notify-send` on `PATH`. No agent is ever executed.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tempfile::TempDir;

const TMUX_STUB: &str = r#"#!/bin/bash
if [ "$1" = has-session ]; then
    [ "$3" = "${ACTIVE_SESSION:-}" ]
else
    printf '%s\n' "$@" > "$TMUX_CAPTURE"
fi
"#;

const NOTIFY_STUB: &str = "#!/bin/bash\nprintf \"%s\\n\" \"$*\" >> \"$NOTIFY_LOG\"\n";

/// The instant every bash run of a fixture sees (`date` shim, `TZ=UTC`):
/// 2026-12-06 09:41:00 UTC. The Rust side of a parity test uses the same.
pub const FIXED_EPOCH: i64 = 1_796_550_060;

/// `date` on the fixture `PATH`: the real (GNU) `date` at `AIU_FIXED_EPOCH`.
/// A call naming its own date (`-d`, `-r`, `-f`) passes through unchanged,
/// so it is never handed two dates.
const DATE_SHIM: &str = r#"#!/bin/bash
if [ -n "${AIU_FIXED_EPOCH:-}" ]; then
    for a in "$@"; do
        case "$a" in
            -d*|--date*|-r*|--reference*|-f*|--file*) exec "$AIU_REAL_DATE" "$@" ;;
        esac
    done
    exec "$AIU_REAL_DATE" -d "@$AIU_FIXED_EPOCH" "$@"
fi
exec "$AIU_REAL_DATE" "$@"
"#;

const PROVIDER_FUNCTIONS: [&str; 6] = [
    "ai_run",
    "ai_json_text",
    "ai_usage_table",
    "ai_is_auth_failure",
    "ai_model_alias",
    "ai_preamble_extra",
];

/// One `ai_run` call recorded by the `script.sh` provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StubCall {
    /// The prompt, raw.
    pub prompt: Vec<u8>,
    /// Model, workdir, timeout.
    pub args: Vec<String>,
    /// The provider that made the call: its file name without `.sh`
    /// (`calls/N.runner`), empty when not recorded.
    pub runner: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BashRun {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
    /// Arguments of the last non-`has-session` tmux call, if any.
    pub tmux_args: Option<Vec<String>>,
    /// One entry per `notify-send` call.
    pub notifications: Vec<String>,
}

pub struct Fixture {
    dir: TempDir,
    tasks: PathBuf,
}

impl Fixture {
    pub fn new() -> Fixture {
        let dir = tempfile::Builder::new()
            .prefix("aiu-launcher-")
            .tempdir()
            .expect("create fixture dir");
        let root = dir.path();
        for sub in [
            "tasks/inbox",
            "app/providers",
            "bin",
            "script/calls",
            "script/responses",
        ] {
            fs::create_dir_all(root.join(sub)).expect("create fixture subdir");
        }
        let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils");
        for name in ["ai-task", "ai-eval", "ai-briefs", "lib.sh"] {
            fs::copy(reference.join(name), root.join("app").join(name)).expect("copy reference");
        }
        // `ai-brief` with the example-name substitution (`bashref::ai_brief_source`).
        write_executable(
            &root.join("app/ai-brief"),
            &super::bashref::ai_brief_source(),
        );
        write_executable(&root.join("bin/tmux"), TMUX_STUB);
        write_executable(&root.join("bin/notify-send"), NOTIFY_STUB);
        let date_shim = DATE_SHIM.replace("$AIU_REAL_DATE", &real_date().to_string_lossy());
        write_executable(&root.join("bin/date"), &date_shim);
        let tasks = root.join("tasks");
        Fixture { dir, tasks }
    }

    /// The fixture root: `HOME` of the bash run, and what `snapshot` and
    /// `mask_run` mask as `<TREE>`.
    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    /// `run` with stdout, stderr, tmux arguments and notifications masked
    /// against this fixture's root.
    pub fn mask_run(&self, run: &BashRun) -> BashRun {
        let m = |s: &str| super::mask(s, self.root());
        BashRun {
            stdout: m(&run.stdout),
            stderr: m(&run.stderr),
            status: run.status,
            tmux_args: run
                .tmux_args
                .as_ref()
                .map(|v| v.iter().map(|a| m(a)).collect()),
            notifications: run.notifications.iter().map(|n| m(n)).collect(),
        }
    }

    pub fn tasks(&self) -> &Path {
        &self.tasks
    }

    /// Writes `app/config` and returns the text for the Rust `Config::parse`
    /// (with this fixture's root as home). A `stub_dir=$HOME/script` line
    /// comes first, for the `script.sh` provider; `text` may override it.
    pub fn config(&self, text: &str) -> String {
        let text = format!("stub_dir=$HOME/script\n{text}");
        fs::write(self.root().join("app/config"), &text).expect("write config");
        text
    }

    /// Installs `providers/<runner>.sh` as the scriptable `script.sh`
    /// provider: see `respond` and `calls`.
    pub fn script_provider(&self, runner: &str) {
        let src =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/providers/script.sh");
        fs::copy(src, self.root().join(format!("app/providers/{runner}.sh")))
            .expect("copy script provider");
    }

    /// Scripts the outcome of `ai_run` call `n` (1-based): its status, an
    /// optional stderr line, and the response text.
    pub fn respond(&self, n: usize, rc: i32, stderr: Option<&str>, text: &str) {
        let mut body = format!("rc={rc}\n");
        if let Some(e) = stderr {
            body.push_str(&format!("stderr={e}\n"));
        }
        body.push_str(text);
        fs::write(self.root().join(format!("script/responses/{n}")), body).expect("write response");
    }

    /// Every `ai_run` call recorded so far, in call order.
    pub fn calls(&self) -> Vec<StubCall> {
        let dir = self.root().join("script/calls");
        (1..)
            .map_while(|n| {
                let prompt = fs::read(dir.join(format!("{n}.prompt"))).ok()?;
                let args = fs::read_to_string(dir.join(format!("{n}.args")))
                    .expect("read call args")
                    .lines()
                    .map(str::to_string)
                    .collect();
                let runner = fs::read_to_string(dir.join(format!("{n}.runner")))
                    .map(|r| r.trim_end().to_owned())
                    .unwrap_or_default();
                Some(StubCall {
                    prompt,
                    args,
                    runner,
                })
            })
            .collect()
    }

    /// Installs a provider whose six functions all do nothing.
    pub fn provider(&self, runner: &str) {
        let body: String = PROVIDER_FUNCTIONS
            .iter()
            .map(|f| format!("{f}() {{ :; }}"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(self.root().join(format!("app/providers/{runner}.sh")), body)
            .expect("write provider");
    }

    /// Creates `inbox/<name>.md` with the given mtime (seconds since epoch).
    pub fn task(&self, name: &str, body: &str, mtime_secs: i64) -> PathBuf {
        let path = self.root().join("tasks/inbox").join(format!("{name}.md"));
        fs::write(&path, body).expect("write task");
        set_mtime(&path, mtime_secs);
        path
    }

    pub fn bash(&self, args: &[&str], env: &[(&str, &str)]) -> BashRun {
        self.bash_from("ai-task", None, args, env)
    }

    /// `bash`, then waits until every process it started has exited,
    /// detached ones included (`setsid … &`): each inherits the write end of
    /// a pipe the test reads to EOF. Panics after 30 s.
    pub fn bash_waiting(&self, args: &[&str], env: &[(&str, &str)]) -> BashRun {
        use rustix::io::{FdFlags, fcntl_dupfd_cloexec, fcntl_setfd};
        use std::io::Read;
        use std::os::fd::{AsRawFd, BorrowedFd};
        use std::os::unix::process::CommandExt;

        let (mut reader, writer) = std::io::pipe().expect("pipe");
        // Above 9: bash closes 7, 8 and 9 for the detached launch.
        let writer = {
            let low = writer;
            fcntl_dupfd_cloexec(&low, 10).expect("dup pipe")
        };
        let raw = writer.as_raw_fd();
        let mut cmd = self.command("ai-task", args, env);
        // SAFETY: only clears FD_CLOEXEC on an fd the child inherited.
        unsafe {
            cmd.pre_exec(move || {
                fcntl_setfd(BorrowedFd::borrow_raw(raw), FdFlags::empty())?;
                Ok(())
            });
        }
        let run = self.bash_cmd(cmd);
        drop(writer);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = reader.read_to_end(&mut Vec::new());
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(30))
            .expect("a process bash started is still running after 30 s");
        run
    }

    /// `bash` run with `cwd` as the working directory, so a relative task
    /// argument resolves against it.
    pub fn bash_in(&self, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> BashRun {
        self.bash_from("ai-task", Some(cwd), args, env)
    }

    /// Runs the bash `ai-eval` (next to `ai-task`, sourcing the same `lib.sh`
    /// and `config`) with the fixture environment of `bash`.
    pub fn eval(&self, args: &[&str], env: &[(&str, &str)]) -> BashRun {
        self.bash_from("ai-eval", None, args, env)
    }

    fn bash_from(
        &self,
        script: &str,
        cwd: Option<&Path>,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> BashRun {
        let mut cmd = self.command(script, args, env);
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        self.bash_cmd(cmd)
    }

    /// Runs `cmd` (from `command`) and collects its output and stub logs.
    fn bash_cmd(&self, mut cmd: Command) -> BashRun {
        let root = self.root();
        let tmux_capture = root.join("tmux.txt");
        let notify_log = root.join("notify.txt");
        let _ = fs::remove_file(&tmux_capture);
        let _ = fs::remove_file(&notify_log);

        let out = output_retrying(&mut cmd);

        BashRun {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            status: out.status.code().unwrap_or(-1),
            tmux_args: fs::read_to_string(&tmux_capture)
                .ok()
                .map(|s| s.lines().map(str::to_string).collect()),
            notifications: fs::read_to_string(&notify_log)
                .map(|s| s.lines().map(str::to_string).collect())
                .unwrap_or_default(),
        }
    }

    /// The command `bash` runs: `app/<script> <args>` in the fixture
    /// environment (cleared, then `HOME`, `TASKS_DIR`, `PATH` with the stubs
    /// first, `TZ=UTC`, the fixed epoch, the stub logs, and `env`).
    pub fn command(&self, script: &str, args: &[&str], env: &[(&str, &str)]) -> Command {
        let root = self.root();
        let system_path = std::env::var("PATH").unwrap_or_default();
        let mut cmd = Command::new(root.join("app").join(script));
        cmd.args(args)
            .env_clear()
            .env("HOME", root)
            .env("TASKS_DIR", root.join("tasks"))
            .env(
                "PATH",
                format!("{}:{system_path}", root.join("bin").display()),
            )
            .env("TZ", "UTC")
            .env("AIU_FIXED_EPOCH", FIXED_EPOCH.to_string())
            .env("TMUX_CAPTURE", root.join("tmux.txt"))
            .env("NOTIFY_LOG", root.join("notify.txt"));
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd
    }

    /// Every file under `tasks/`: relative path to bytes, timestamps masked.
    pub fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        let tasks = self.root().join("tasks");
        let mut files = BTreeMap::new();
        collect(&tasks, &tasks, self.root(), &mut files);
        files
    }

    /// A git repository at `$HOME/<rel>` (canonical path): branch `main`, the
    /// local config of the Global Constraints plus `core.hooksPath` (its own
    /// `.git/hooks`, absolute), and one commit of `file.txt`
    /// and `sub/inner.txt`, as `test_worktree.sh` builds its `$REPO`.
    pub fn git_repo(&self, rel: &str) -> PathBuf {
        let repo = self.root().join(rel);
        fs::create_dir_all(repo.join("sub")).expect("create repo dir");
        let repo = fs::canonicalize(&repo).expect("canonical repo");
        git_in(&repo, &["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("user.name", "test"),
            ("user.email", "test@example.invalid"),
            ("commit.gpgsign", "false"),
        ] {
            git_in(&repo, &["config", k, v]);
        }
        // A developer's global `core.hooksPath` must not change results. An
        // absolute path: a relative one is resolved inside each linked
        // worktree, whose `.git` is a file, and its hooks would never run.
        let hooks = repo.join(".git/hooks");
        git_in(
            &repo,
            &["config", "core.hooksPath", &hooks.to_string_lossy()],
        );
        fs::write(repo.join("file.txt"), "one\n").expect("write file.txt");
        fs::write(repo.join("sub/inner.txt"), "sub\n").expect("write inner.txt");
        git_in(&repo, &["add", "-A"]);
        git_in(&repo, &["commit", "-q", "-m", "init"]);
        repo
    }

    /// `source lib.sh; <script>` in bash, from `$HOME`, in the environment of
    /// `command` plus `test_worktree.sh`'s git variables.
    pub fn bash_lib(&self, script: &str) -> std::process::Output {
        let root = self.root();
        let system_path = std::env::var("PATH").unwrap_or_default();
        let mut cmd = Command::new("bash");
        cmd.arg("-c")
            .arg(format!("source \"$AIU_LIB\"; {script}"))
            .current_dir(root)
            .env_clear()
            .env("AIU_LIB", root.join("app/lib.sh"))
            .env("HOME", root)
            .env("TASKS_DIR", root.join("tasks"))
            .env(
                "PATH",
                format!("{}:{system_path}", root.join("bin").display()),
            )
            .env("TZ", "UTC")
            .env("AIU_FIXED_EPOCH", FIXED_EPOCH.to_string());
        for (k, v) in GIT_ENV {
            cmd.env(k, v);
        }
        output_retrying(&mut cmd)
    }

    /// A new fixture with the same tree and the same file mtimes.
    pub fn clone_tree(&self) -> Fixture {
        let copy = Fixture::new();
        for sub in ["tasks", "app", "bin", "script"] {
            let _ = fs::remove_dir_all(copy.root().join(sub));
            copy_tree(&self.root().join(sub), &copy.root().join(sub));
        }
        copy
    }
}

/// The git environment of `test_worktree.sh`: no global or system config,
/// a fixed identity.
pub const GIT_ENV: [(&str, &str); 6] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_AUTHOR_NAME", "test"),
    ("GIT_AUTHOR_EMAIL", "test@example.invalid"),
    ("GIT_COMMITTER_NAME", "test"),
    ("GIT_COMMITTER_EMAIL", "test@example.invalid"),
];

/// `git -C <dir> <args>` in the `GIT_ENV` environment; stdout, trailing
/// newlines dropped. Panics when git fails.
pub fn git_in(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (k, v) in GIT_ENV {
        cmd.env(k, v);
    }
    let out = cmd
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .trim_end_matches('\n')
        .to_owned()
}

/// `cmd.output()`, retried on ETXTBSY: another test thread may have forked
/// while one of our executables was still open for writing, and the child
/// holds that descriptor until it execs.
pub fn output_retrying(cmd: &mut Command) -> std::process::Output {
    const ETXTBSY: i32 = 26;
    let mut tries = 0;
    loop {
        match cmd.output() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) && tries < 50 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            r => return r.expect("run ai-task"),
        }
    }
}

/// The system `date`, resolved on the test process `PATH` (never the
/// fixture's own `bin/`), `/bin/date` when none is found.
fn real_date() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|d| d.join("date"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("/bin/date"))
}

fn write_executable(path: &Path, text: &str) {
    fs::write(path, text).expect("write stub");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod stub");
}

fn set_mtime(path: &Path, secs: i64) {
    let time = if secs >= 0 {
        UNIX_EPOCH + Duration::from_secs(secs as u64)
    } else {
        UNIX_EPOCH - Duration::from_secs(secs.unsigned_abs())
    };
    set_mtime_to(path, time);
}

fn set_mtime_to(path: &Path, time: SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(time))
        .expect("set mtime");
}

fn collect(base: &Path, dir: &Path, tree: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    for entry in fs::read_dir(dir).expect("read dir").flatten() {
        let path = entry.path();
        let kind = entry.file_type().expect("file type");
        if kind.is_dir() {
            collect(base, &path, tree, out);
        } else if kind.is_file() {
            let rel = path.strip_prefix(base).expect("under base");
            let bytes = fs::read(&path).expect("read file");
            let bytes = match String::from_utf8(bytes) {
                Ok(text) => super::mask(&text, tree).into_bytes(),
                Err(e) => e.into_bytes(),
            };
            out.insert(rel.to_string_lossy().into_owned(), bytes);
        }
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create dir");
    for entry in fs::read_dir(from).expect("read dir").flatten() {
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let kind = entry.file_type().expect("file type");
        if kind.is_dir() {
            copy_tree(&src, &dst);
        } else if kind.is_file() {
            fs::copy(&src, &dst).expect("copy file");
            let mtime = fs::metadata(&src)
                .and_then(|m| m.modified())
                .expect("mtime");
            set_mtime_to(&dst, mtime);
        }
    }
}
