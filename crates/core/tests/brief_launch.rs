//! `brief::launch`: the `ai-brief` launcher (no `--run`) and the `ai-briefs`
//! fan-out, against a recording spawner and a scripted session check.
#[macro_use]
mod support;

use ai_core::brief::launch::*;
use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::picker::Sessions;
use ai_core::tree::Tree;
use chrono::{Local, NaiveDateTime};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tempfile::TempDir;

const CONFIG: &str = "default_runner=alpha\n";
const PROVIDER: &str = "ai_run() { :; }\nai_json_text() { :; }\nai_usage_table() { :; }\n\
ai_is_auth_failure() { :; }\nai_model_alias() { :; }\nai_preamble_extra() { :; }\n";

fn now() -> (SystemTime, NaiveDateTime) {
    (SystemTime::now(), Local::now().naive_local())
}

/// Live when the queried name equals `live`; every query is recorded.
#[derive(Default)]
struct Live {
    live: Option<String>,
    asked: RefCell<Vec<String>>,
}
impl Sessions for Live {
    fn is_live(&self, s: &str) -> bool {
        self.asked.borrow_mut().push(s.to_owned());
        self.live.as_deref() == Some(s)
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

struct Failing;
impl BriefSpawner for Failing {
    fn spawn(&self, _: &BriefLaunch) -> io::Result<()> {
        Err(io::Error::other("no server"))
    }
}

struct Fx {
    dir: TempDir,
    ctx: Ctx,
}

impl Fx {
    fn new(cfg: &str) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let providers = home.join("app/providers");
        fs::create_dir_all(&providers).unwrap();
        for r in ["alpha", "beta"] {
            fs::write(providers.join(format!("{r}.sh")), PROVIDER).unwrap();
        }
        fs::create_dir_all(home.join("tasks/briefs")).unwrap();
        let ctx = Ctx {
            tree: Tree::new(home.join("tasks")),
            cfg: Config::parse(cfg, &home),
            providers_dir: Some(providers),
            cli_path: None,
            home,
        };
        Fx { dir, ctx }
    }

    fn tasks(&self) -> PathBuf {
        self.dir.path().join("tasks")
    }

    fn put(&self, rel: &str, body: &str, mtime: u64) -> PathBuf {
        let p = self.tasks().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, body).unwrap();
        fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(mtime))
            .unwrap();
        p
    }

    fn launch_with(
        &self,
        flag: Option<&str>,
        brief: Option<&Path>,
        sessions: &dyn Sessions,
        spawner: &dyn BriefSpawner,
    ) -> (LaunchOutcome, String, String) {
        let deps = LaunchDeps {
            sessions,
            spawner,
            now,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let arg = brief.map(|p| BriefArg {
            path: p,
            as_typed: p.as_os_str(),
        });
        let o = launch(&self.ctx, flag, arg, &deps, &mut out, &mut err);
        (
            o,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn launch(&self, flag: Option<&str>, brief: Option<&Path>) -> (LaunchOutcome, String, String) {
        self.launch_with(flag, brief, &Live::default(), &Rec::default())
    }

    fn all(&self, flag: Option<&str>, spawner: &Rec) -> (u8, String, String) {
        let sessions = Live::default();
        let deps = LaunchDeps {
            sessions: &sessions,
            spawner,
            now,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let s = launch_all(&self.ctx, flag, &deps, &mut out, &mut err);
        (
            s,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }
}

fn started(o: LaunchOutcome) -> BriefLaunch {
    match o {
        LaunchOutcome::Started(l) => l,
        o => panic!("not started: {o:?}"),
    }
}

#[test]
fn oldest_brief_first() {
    let fx = Fx::new(CONFIG);
    fx.put("briefs/new.md", "x\n", 300);
    fx.put("briefs/b.md", "x\n", 100);
    fx.put("briefs/a.md", "x\n", 100);
    fx.put("briefs/notes.txt", "x\n", 1);
    let (o, out, err) = fx.launch(None, None);
    assert_eq!(err, "");
    let l = started(o);
    // Same mtime: path bytes decide.
    assert_eq!(l.brief_file, fx.tasks().join("run/a.md"));
    assert_eq!(l.runner, "alpha");
    assert_eq!(l.session, "ai-brief-alpha-a");
    let t = fx.tasks();
    assert_eq!(
        out,
        format!(
            "Decomposing 'a' in tmux session 'ai-brief-alpha-a' (runner: alpha).\n\
             Tasks will be stamped: ## Runner alpha\n\
             Monitor : tmux attach -t ai-brief-alpha-a\n\
             Result  : {}/backlog-for-review/ (review it, then move what you want into {}/inbox/)\n",
            t.display(),
            t.display()
        )
    );
    assert!(!t.join("briefs/a.md").exists());
    assert!(t.join("briefs/b.md").exists());
    assert_eq!(exit_code(&LaunchOutcome::Started(l)), 0);
}

#[test]
fn dotfile_brief_is_listed_by_launcher() {
    let fx = Fx::new(CONFIG);
    fx.put("briefs/.hidden.md", "x\n", 100);
    fx.put("briefs/plain.md", "x\n", 200);
    let l = started(fx.launch(None, None).0);
    assert_eq!(l.brief_file, fx.tasks().join("run/.hidden.md"));
    assert_eq!(l.session, "ai-brief-alpha--hidden");
}

#[test]
fn symlink_brief_is_not_listed_by_launcher() {
    let fx = Fx::new(CONFIG);
    let target = fx.put("elsewhere/t.md", "x\n", 50);
    std::os::unix::fs::symlink(&target, fx.tasks().join("briefs/link.md")).unwrap();
    let (o, out, _) = fx.launch(None, None);
    assert_eq!(o, LaunchOutcome::NoBrief);
    assert_eq!(exit_code(&o), 1);
    assert!(
        out.ends_with(&format!(
            "\nNo .md brief file found in {}\n",
            fx.tasks().join("briefs").display()
        )),
        "{out}"
    );
    assert!(out.starts_with("Usage:\n  ai-brief [--runner NAME] [brief.md]"));
    fx.put("briefs/real.md", "x\n", 900);
    let l = started(fx.launch(None, None).0);
    assert_eq!(l.brief_file, fx.tasks().join("run/real.md"));
}

#[test]
fn cooldown_skips_without_argument() {
    let fx = Fx::new(CONFIG);
    fx.put("briefs/a.md", "x\n", 100);
    let marker = fx.tasks().join(".auth-cooldown-alpha");
    fs::write(&marker, "").unwrap();
    let spawner = Rec::default();
    let (o, out, err) = fx.launch_with(None, None, &Live::default(), &spawner);
    assert_eq!(o, LaunchOutcome::CooldownSkip);
    assert_eq!(exit_code(&o), 0);
    assert_eq!(err, "");
    assert_eq!(
        out,
        format!(
            "Auth cooldown active for runner 'alpha' (last failure < 30m ago). Skipping.\n\
             Re-authenticate, then run a brief manually or: rm {}\n",
            marker.display()
        )
    );
    assert!(spawner.0.borrow().is_empty());
    assert!(fx.tasks().join("briefs/a.md").exists());
    // Another runner's marker does not pause this one.
    let l = started(fx.launch(Some("beta"), None).0);
    assert_eq!(l.runner, "beta");
}

#[test]
fn argument_bypasses_cooldown() {
    let fx = Fx::new(CONFIG);
    let brief = fx.put("briefs/a.md", "x\n", 100);
    fs::write(fx.tasks().join(".auth-cooldown-alpha"), "").unwrap();
    let l = started(fx.launch(None, Some(&brief)).0);
    assert_eq!(l.brief_file, fx.tasks().join("run/a.md"));
}

#[test]
fn session_name_bytes() {
    assert_eq!(session_name("alpha", "my brief"), "ai-brief-alpha-my-brief");
    // é is two bytes: two dashes.
    assert_eq!(session_name("alpha", "café.v2"), "ai-brief-alpha-caf---v2");
    let long = "x".repeat(60);
    let s = session_name("alpha", &long);
    assert_eq!(s.len(), 50);
    assert_eq!(s, format!("ai-brief-alpha-{}", "x".repeat(35)));
    // The cut lands on bytes, after the substitution.
    let s = session_name("alpha", &format!("{}é", "y".repeat(34)));
    assert_eq!(s, format!("ai-brief-alpha-{}-", "y".repeat(34)));
}

#[test]
fn live_session_refuses() {
    let fx = Fx::new(CONFIG);
    let brief = fx.put("briefs/my brief.md", "x\n", 100);
    let sessions = Live {
        live: Some("=ai-brief-alpha-my-brief".to_owned()),
        ..Live::default()
    };
    let spawner = Rec::default();
    let (o, out, err) = fx.launch_with(None, Some(&brief), &sessions, &spawner);
    assert_eq!(o, LaunchOutcome::SessionLive);
    assert_eq!(exit_code(&o), 1);
    assert_eq!(err, "");
    assert_eq!(
        out,
        "Session 'ai-brief-alpha-my-brief' already running. Attach: tmux attach -t ai-brief-alpha-my-brief\n"
    );
    assert_eq!(*sessions.asked.borrow(), ["=ai-brief-alpha-my-brief"]);
    assert!(brief.exists());
    assert!(spawner.0.borrow().is_empty());
}

#[test]
fn brief_in_run_is_not_moved() {
    let fx = Fx::new(CONFIG);
    let brief = fx.put("run/x.md", "x\n", 100);
    let l = started(fx.launch(None, Some(&brief)).0);
    assert_eq!(l.brief_file, brief);
    assert!(brief.exists());
    // Through a path that is not the canonical one.
    let odd = fx.tasks().join("run/../run/x.md");
    let l = started(fx.launch(None, Some(&odd)).0);
    assert_eq!(l.brief_file, odd);
    assert!(brief.exists());
}

#[test]
fn stamp_falls_back_to_invocation_runner() {
    let fx = Fx::new(CONFIG);
    let plain = fx.put("briefs/plain.md", "## Project\ndemo\n", 100);
    let (o, out, _) = fx.launch(Some("Beta"), Some(&plain));
    assert_eq!(started(o).runner, "beta");
    assert!(
        out.contains("\nTasks will be stamped: ## Runner beta\n"),
        "{out}"
    );
    let routed = fx.put("briefs/routed.md", "## Runner\nGamma\n", 100);
    let (o, out, _) = fx.launch(None, Some(&routed));
    // The session and the spawn use the invocation runner; only the stamp
    // line names the brief's.
    let l = started(o);
    assert_eq!(
        (l.runner.as_str(), l.session.as_str()),
        ("alpha", "ai-brief-alpha-routed")
    );
    assert!(
        out.contains("\nTasks will be stamped: ## Runner gamma\n"),
        "{out}"
    );
}

#[test]
fn refusals_before_the_move() {
    // No runner.
    let fx = Fx::new("");
    let brief = fx.put("briefs/a.md", "x\n", 100);
    let (o, out, err) = fx.launch(None, Some(&brief));
    assert_eq!(o, LaunchOutcome::NoRunner);
    assert_eq!(out, "");
    assert_eq!(
        err,
        format!(
            "No runner: pass --runner NAME or set default_runner in {}/app/config\n",
            fx.dir.path().display()
        )
    );
    // A runner with no provider.
    let (o, out, err) = fx.launch(Some("ghost"), Some(&brief));
    assert!(matches!(o, LaunchOutcome::ProviderLoad(_)), "{o:?}");
    assert_eq!(exit_code(&o), 1);
    assert_eq!(out, "");
    assert!(
        err.starts_with("load_provider: unknown runner 'ghost'"),
        "{err}"
    );
    // A missing brief argument.
    let gone = fx.tasks().join("briefs/gone.md");
    let (o, _, err) = fx.launch(Some("alpha"), Some(&gone));
    assert_eq!(o, LaunchOutcome::NotFound);
    assert_eq!(err, format!("Brief file not found: {}\n", gone.display()));
    assert!(brief.exists());
}

#[test]
fn spawn_failure_aborts_with_brief_claimed() {
    let fx = Fx::new(CONFIG);
    let brief = fx.put("briefs/a.md", "x\n", 100);
    let (o, out, err) = fx.launch_with(None, Some(&brief), &Live::default(), &Failing);
    assert!(
        matches!(o, LaunchOutcome::Aborted { status: 1, .. }),
        "{o:?}"
    );
    assert_eq!(exit_code(&o), 1);
    assert_eq!(out, "");
    assert!(err.starts_with("ai-brief: "), "{err}");
    // As in bash: the move happened before tmux failed.
    assert!(fx.tasks().join("run/a.md").exists());
}

#[test]
fn move_failure_aborts() {
    use std::os::unix::fs::PermissionsExt;
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root ignores directory permissions");
        return;
    }
    let fx = Fx::new(CONFIG);
    let brief = fx.put("briefs/a.md", "x\n", 100);
    let run = fx.tasks().join("run");
    fs::create_dir_all(&run).unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o555)).unwrap();
    let spawner = Rec::default();
    let (o, out, err) = fx.launch_with(None, Some(&brief), &Live::default(), &spawner);
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        matches!(o, LaunchOutcome::Aborted { status: 1, .. }),
        "{o:?}"
    );
    assert_eq!(out, "");
    assert!(err.starts_with("ai-brief: "), "{err}");
    assert!(brief.exists());
    assert!(spawner.0.borrow().is_empty());
}

#[test]
fn fan_out_empty_is_silent() {
    let fx = Fx::new("");
    fs::remove_dir(fx.tasks().join("briefs")).unwrap();
    // Only names the glob skips.
    let (s, out, err) = fx.all(None, &Rec::default());
    assert_eq!((s, out.as_str(), err.as_str()), (0, "", ""));
    assert!(fx.tasks().join("briefs").is_dir());
    fx.put("briefs/.dot.md", "x\n", 1);
    fx.put("briefs/notes.txt", "x\n", 1);
    let (s, out, err) = fx.all(None, &Rec::default());
    assert_eq!((s, out.as_str(), err.as_str()), (0, "", ""));
}

#[test]
fn fan_out_counts_failures() {
    let fx = Fx::new(CONFIG);
    // Byte order, not mtime order; the directory fails its own launch.
    fx.put("briefs/b.md", "x\n", 100);
    fx.put("briefs/a.md", "x\n", 200);
    fs::create_dir_all(fx.tasks().join("briefs/x.md")).unwrap();
    fx.put("briefs/.dot.md", "x\n", 1);
    let spawner = Rec::default();
    let (s, out, err) = fx.all(Some("beta"), &spawner);
    assert_eq!(s, 0);
    let t = fx.tasks();
    let x = t.join("briefs/x.md");
    assert_eq!(
        err,
        format!(
            "Brief file not found: {}\nFailed to launch: {}\n",
            x.display(),
            x.display()
        )
    );
    let launched: Vec<_> = spawner
        .0
        .borrow()
        .iter()
        .map(|l| (l.brief_file.clone(), l.runner.clone()))
        .collect();
    assert_eq!(
        launched,
        [
            (t.join("run/a.md"), "beta".to_owned()),
            (t.join("run/b.md"), "beta".to_owned())
        ]
    );
    assert!(
        out.starts_with("Decomposing 'a' in tmux session 'ai-brief-beta-a'"),
        "{out}"
    );
    assert!(
        out.ends_with(&format!(
            "\n\n2 brief(s) launched in parallel, 1 failed to launch.\n\
             List sessions : tmux ls\n\
             Review queue  : {}/backlog-for-review/\n\
             Review gate   : nothing runs until you move a task into {}/inbox/\n",
            t.display(),
            t.display()
        )),
        "{out}"
    );
    assert!(t.join("briefs/.dot.md").exists());

    // Everything launched: the short summary line.
    fx.put("briefs/c.md", "x\n", 100);
    fs::remove_dir(&x).unwrap();
    let (s, out, err) = fx.all(None, &Rec::default());
    assert_eq!((s, err.as_str()), (0, ""));
    assert!(
        out.contains("\n\n1 brief(s) launched in parallel.\nList sessions"),
        "{out}"
    );
}

#[test]
fn mkdir_failure_aborts_after_trying_all() {
    let fx = Fx::new(CONFIG);
    fx.put("briefs/a.md", "x\n", 100);
    let run = fx.put("run", "not a directory\n", 100);
    let spawner = Rec::default();
    let (o, out, err) = fx.launch_with(None, None, &Live::default(), &spawner);
    assert!(
        matches!(o, LaunchOutcome::Aborted { status: 1, .. }),
        "{o:?}"
    );
    assert_eq!(out, "");
    assert_eq!(
        err,
        format!(
            "mkdir: cannot create directory '{}': File exists\n",
            run.display()
        )
    );
    // mkdir -p went on to the next directory.
    assert!(fx.tasks().join("backlog-for-review").is_dir());
    assert!(fx.tasks().join("briefs/a.md").exists());
    assert!(spawner.0.borrow().is_empty());
}

#[test]
fn fan_out_mkdir_failure() {
    let fx = Fx::new(CONFIG);
    fs::remove_dir(fx.tasks().join("briefs")).unwrap();
    let briefs = fx.put("briefs", "not a directory\n", 100);
    let (s, out, err) = fx.all(None, &Rec::default());
    assert_eq!((s, out.as_str()), (1, ""));
    assert_eq!(
        err,
        format!(
            "mkdir: cannot create directory '{}': File exists\n",
            briefs.display()
        )
    );
}

#[test]
fn symlink_in_run_to_elsewhere_aborts() {
    let fx = Fx::new(CONFIG);
    let target = fx.put("elsewhere/t.md", "x\n", 50);
    fs::create_dir_all(fx.tasks().join("run")).unwrap();
    let link = fx.tasks().join("run/link.md");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let spawner = Rec::default();
    let (o, out, err) = fx.launch_with(None, Some(&link), &Live::default(), &spawner);
    assert!(
        matches!(o, LaunchOutcome::Aborted { status: 1, .. }),
        "{o:?}"
    );
    assert_eq!(out, "");
    assert_eq!(
        err,
        format!(
            "ai-brief: '{}' and '{}' are the same file\n",
            link.display(),
            link.display()
        )
    );
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert!(spawner.0.borrow().is_empty());
}

/// Overrides `announce` and `list_hint`.
struct Custom(Rec);
impl BriefSpawner for Custom {
    fn spawn(&self, l: &BriefLaunch) -> io::Result<()> {
        self.0.spawn(l)
    }
    fn announce(&self, l: &BriefLaunch, _: &OsStr, _: &str, _: &Tree, out: &mut dyn Write) {
        let _ = writeln!(out, "custom announce {}", l.session);
    }
    fn list_hint(&self, out: &mut dyn Write) {
        let _ = writeln!(out, "custom hint");
    }
}

/// `ready` refuses, printing `X`.
#[derive(Default)]
struct Refusing(RefCell<u32>, Rec);
impl BriefSpawner for Refusing {
    fn spawn(&self, l: &BriefLaunch) -> io::Result<()> {
        self.1.spawn(l)
    }
    fn ready(&self, err: &mut dyn Write) -> Result<(), u8> {
        *self.0.borrow_mut() += 1;
        let _ = writeln!(err, "X");
        Err(1)
    }
}

fn run_all(fx: &Fx, flag: Option<&str>, spawner: &dyn BriefSpawner) -> (u8, String, String) {
    let sessions = Live::default();
    let deps = LaunchDeps {
        sessions: &sessions,
        spawner,
        now,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let s = launch_all(&fx.ctx, flag, &deps, &mut out, &mut err);
    (
        s,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn announce_default_is_bash_text() {
    let fx = Fx::new(CONFIG);
    fx.put("briefs/a.md", "x\n", 100);
    let (_, out, _) = fx.launch(None, None);
    let t = fx.tasks();
    assert_eq!(
        out,
        format!(
            "Decomposing 'a' in tmux session 'ai-brief-alpha-a' (runner: alpha).\n\
             Tasks will be stamped: ## Runner alpha\n\
             Monitor : tmux attach -t ai-brief-alpha-a\n\
             Result  : {}/backlog-for-review/ (review it, then move what you want into {}/inbox/)\n",
            t.display(),
            t.display()
        )
    );
}

#[test]
fn custom_announce_replaces_lines() {
    let fx = Fx::new(CONFIG);
    fx.put("briefs/a.md", "x\n", 100);
    fx.put("briefs/b.md", "x\n", 200);
    let (_, out, _) = fx.launch_with(None, None, &Live::default(), &Custom(Rec::default()));
    assert_eq!(out, "custom announce ai-brief-alpha-a\n");
    let (s, out, _) = run_all(&fx, None, &Custom(Rec::default()));
    assert_eq!(s, 0);
    assert!(out.contains("custom announce ai-brief-alpha-b\n"));
    assert!(out.contains("custom hint\n"));
    assert!(!out.contains("List sessions : tmux ls"));
    assert!(!out.contains("Decomposing"));
    assert!(!out.contains("Monitor :"));
}

#[test]
fn fan_out_ready_refusal() {
    let fx = Fx::new(CONFIG);
    fx.put("briefs/a.md", "x\n", 100);
    fx.put("briefs/b.md", "x\n", 200);
    let sp = Refusing::default();
    let (s, out, err) = run_all(&fx, None, &sp);
    assert_eq!((s, out.as_str(), err.as_str()), (1, "", "X\n"));
    assert!(sp.1.0.borrow().is_empty());
    assert!(fx.tasks().join("briefs/a.md").exists());
    assert!(fx.tasks().join("briefs/b.md").exists());

    let empty = Fx::new(CONFIG);
    let sp = Refusing::default();
    let (s, out, err) = run_all(&empty, None, &sp);
    assert_eq!((s, out.as_str(), err.as_str()), (0, "", ""));
    assert_eq!(*sp.0.borrow(), 0);
}

#[test]
fn fan_out_empty_runner_flag() {
    let fx = Fx::new(CONFIG);
    let a = fx.put("briefs/a.md", "x\n", 100);
    let b = fx.put("briefs/b.md", "x\n", 200);
    let sp = Rec::default();
    let (s, out, err) = run_all(&fx, Some(""), &sp);
    assert_eq!(s, 0);
    let msg = "ai-brief: 2: --runner requires a runner name\nFailed to launch: ";
    assert_eq!(err, format!("{msg}{}\n{msg}{}\n", a.display(), b.display()));
    let t = fx.tasks();
    assert_eq!(
        out,
        format!(
            "\n0 brief(s) launched in parallel, 2 failed to launch.\n\
             List sessions : tmux ls\n\
             Review queue  : {}/backlog-for-review/\n\
             Review gate   : nothing runs until you move a task into {}/inbox/\n",
            t.display(),
            t.display()
        )
    );
    assert!(sp.0.borrow().is_empty());
    assert!(a.exists() && b.exists());
}

#[test]
fn not_found_prints_as_typed() {
    use ai_core::brief::decompose::{BriefDeps, DecomposeArgs, decompose};
    use ai_core::notify::Notifier;
    let fx = Fx::new(CONFIG);
    let sessions = Live::default();
    let spawner = Rec::default();
    let deps = LaunchDeps {
        sessions: &sessions,
        spawner: &spawner,
        now,
    };
    let abs = fx.tasks().join("x/b.md");
    let arg = BriefArg {
        path: &abs,
        as_typed: OsStr::new("x/b.md"),
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let o = launch(&fx.ctx, Some("alpha"), Some(arg), &deps, &mut out, &mut err);
    assert_eq!(exit_code(&o), 1);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "Brief file not found: x/b.md\n"
    );

    struct Quiet;
    impl Notifier for Quiet {
        fn critical(&self, _: &str, _: &str) {}
        fn normal(&self, _: &str, _: &str) {}
    }
    let bd = BriefDeps {
        notifier: &Quiet,
        now: &now,
        local_time: &|_| chrono::DateTime::UNIX_EPOCH.fixed_offset(),
    };
    let args = DecomposeArgs {
        brief_file: &abs,
        brief_display: Some(OsStr::new("x/b.md")),
        runner_flag: Some("alpha"),
    };
    let mut err = Vec::new();
    let o = decompose(&fx.ctx, &args, &bd, &mut Vec::new(), &mut err);
    assert_eq!(ai_core::brief::decompose::exit_code(&o), 1);
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "Brief file not found: x/b.md\n"
    );
}
