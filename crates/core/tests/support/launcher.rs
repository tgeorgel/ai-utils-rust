//! Runs the bash `ai-task` against a throwaway task tree, for parity tests.
//!
//! Modelled on `reference/ai-utils/tests/test_task_picker.py`: copies of
//! `ai-task` and `lib.sh` in an app dir, a `config`, stub providers, and stub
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

const PROVIDER_FUNCTIONS: [&str; 6] = [
    "ai_run",
    "ai_json_text",
    "ai_usage_table",
    "ai_is_auth_failure",
    "ai_model_alias",
    "ai_preamble_extra",
];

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
        for sub in ["tasks/inbox", "app/providers", "bin"] {
            fs::create_dir_all(root.join(sub)).expect("create fixture subdir");
        }
        let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils");
        for name in ["ai-task", "lib.sh"] {
            fs::copy(reference.join(name), root.join("app").join(name)).expect("copy reference");
        }
        write_executable(&root.join("bin/tmux"), TMUX_STUB);
        write_executable(&root.join("bin/notify-send"), NOTIFY_STUB);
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

    /// Writes `app/config` and returns the text for the Rust `Config::parse`.
    pub fn config(&self, text: &str) -> String {
        fs::write(self.root().join("app/config"), text).expect("write config");
        text.to_string()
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
        self.bash_from(None, args, env)
    }

    /// `bash` run with `cwd` as the working directory, so a relative task
    /// argument resolves against it.
    pub fn bash_in(&self, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> BashRun {
        self.bash_from(Some(cwd), args, env)
    }

    fn bash_from(&self, cwd: Option<&Path>, args: &[&str], env: &[(&str, &str)]) -> BashRun {
        let root = self.root();
        let tmux_capture = root.join("tmux.txt");
        let notify_log = root.join("notify.txt");
        let _ = fs::remove_file(&tmux_capture);
        let _ = fs::remove_file(&notify_log);

        let system_path = std::env::var("PATH").unwrap_or_default();
        let mut cmd = Command::new(root.join("app/ai-task"));
        cmd.args(args)
            .env_clear()
            .env("HOME", root)
            .env("TASKS_DIR", root.join("tasks"))
            .env(
                "PATH",
                format!("{}:{system_path}", root.join("bin").display()),
            )
            .env("TMUX_CAPTURE", &tmux_capture)
            .env("NOTIFY_LOG", &notify_log);
        for (k, v) in env {
            cmd.env(k, v);
        }
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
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

    /// Every file under `tasks/`: relative path to bytes, timestamps masked.
    pub fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        let tasks = self.root().join("tasks");
        let mut files = BTreeMap::new();
        collect(&tasks, &tasks, self.root(), &mut files);
        files
    }

    /// A new fixture with the same tree and the same file mtimes.
    pub fn clone_tree(&self) -> Fixture {
        let copy = Fixture::new();
        for sub in ["tasks", "app", "bin"] {
            let _ = fs::remove_dir_all(copy.root().join(sub));
            copy_tree(&self.root().join(sub), &copy.root().join(sub));
        }
        copy
    }
}

/// `cmd.output()`, retried on ETXTBSY: another test thread may have forked
/// while one of our executables was still open for writing, and the child
/// holds that descriptor until it execs.
fn output_retrying(cmd: &mut Command) -> std::process::Output {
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
