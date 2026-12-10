//! Eligibility and selection (the launcher's picker).
mod support;

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::picker::*;
use ai_core::providers::LoadError;
use ai_core::tree::Tree;
use std::collections::HashSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const NOOPS: &str = "ai_run() { :; }\nai_json_text() { :; }\nai_usage_table() { :; }\nai_is_auth_failure() { :; }\nai_model_alias() { :; }\nai_preamble_extra() { :; }\n";

struct FakeSessions(HashSet<String>);
impl Sessions for FakeSessions {
    fn is_live(&self, s: &str) -> bool {
        self.0.contains(s)
    }
}
fn live(names: &[&str]) -> FakeSessions {
    FakeSessions(names.iter().map(|s| s.to_string()).collect())
}

struct Env {
    _d: tempfile::TempDir,
    ctx: Ctx,
    precond: PathBuf,
    n: u64,
    now: SystemTime,
}

fn env_with(cfg: &str) -> Env {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("tasks");
    let t = Tree::new(&root);
    for p in [t.inbox(), t.run(), t.done(), t.review(), t.backlog_review()] {
        fs::create_dir_all(p).unwrap();
    }
    let prov = d.path().join("providers");
    fs::create_dir_all(&prov).unwrap();
    for r in ["alpha", "beta"] {
        fs::write(prov.join(format!("{r}.sh")), NOOPS).unwrap();
    }
    let precond = d.path().join("precond");
    fs::create_dir_all(&precond).unwrap();
    let home = d.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cfg = Config::parse(cfg, &home);
    Env {
        ctx: Ctx {
            tree: t,
            cfg,
            providers_dir: Some(prov),
            cli_path: None,
            home,
        },
        _d: d,
        precond,
        n: 0,
        now: SystemTime::now(),
    }
}

fn env() -> Env {
    env_with("default_runner=alpha\n")
}

impl Env {
    /// Writes an inbox task with an increasing mtime.
    fn task(&mut self, name: &str, runner: Option<&str>, extra: &str) -> PathBuf {
        let mut body = format!("# {name}\n");
        if let Some(r) = runner {
            body.push_str(&format!("\n## Runner\n{r}\n"));
        }
        body.push_str(extra);
        let p = self.ctx.tree.inbox().join(format!("{name}.md"));
        fs::write(&p, body).unwrap();
        self.n += 1;
        let m = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + self.n * 10);
        File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(m)
            .unwrap();
        p
    }
    fn cooldown(&self, runner: &str, age_secs: i64) {
        let p = self.ctx.tree.cooldown_path(runner).unwrap();
        fs::write(&p, "").unwrap();
        let m = if age_secs >= 0 {
            self.now - Duration::from_secs(age_secs as u64)
        } else {
            self.now + Duration::from_secs((-age_secs) as u64)
        };
        File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(m)
            .unwrap();
    }
    fn pick(&self, runner: Option<&str>, s: &FakeSessions) -> (Option<PathBuf>, String) {
        let mut err = Vec::new();
        let r = select_candidate(
            &self.ctx,
            &Invocation { runner },
            &self.precond,
            s,
            self.now,
            &mut err,
        );
        (r, String::from_utf8(err).unwrap())
    }
}

#[test]
fn explicit_filter_and_default_fallback() {
    let mut e = env();
    let other = e.task("first", Some("beta"), "");
    let default = e.task("second", None, "");
    let (r, _) = e.pick(Some("alpha"), &live(&[]));
    assert_eq!(r, Some(default));
    assert!(other.exists());
}

#[test]
fn cooldown_is_per_candidate() {
    let mut e = env();
    e.task("first", Some("alpha"), "");
    let second = e.task("second", Some("beta"), "");
    e.cooldown("alpha", 0);
    assert_eq!(e.pick(None, &live(&[])).0, Some(second));
    e.cooldown("beta", 0);
    assert_eq!(e.pick(None, &live(&[])).0, None);
}

#[test]
fn session_check_uses_task_runner() {
    let mut e = env();
    e.task("first", Some("beta"), "");
    let second = e.task("second", Some("alpha"), "");
    assert_eq!(e.pick(None, &live(&["ai-beta-first"])).0, Some(second));
}

#[test]
fn unknown_provider_does_not_block_others() {
    let mut e = env();
    let invalid = e.task("first", Some("missing"), "");
    let second = e.task("second", Some("beta"), "");
    let (r, err) = e.pick(None, &live(&[]));
    assert_eq!(r, Some(second));
    let base = e.ctx.providers_dir.as_ref().unwrap().parent().unwrap();
    assert_eq!(
        err,
        format!(
            "load_provider: unknown runner 'missing' (no providers/missing.sh under {})\n",
            base.display()
        )
    );
    assert!(invalid.exists());
}

#[test]
fn dependency_and_grader_cooldown_are_preserved() {
    let mut e = env_with("default_runner=alpha\neval_runner=alpha\n");
    e.task("first", Some("beta"), "\n## Depends-on\nmissing\n");
    e.task("second", Some("beta"), "\n## Awaiting-Eval\nreport.md\n");
    let third = e.task("third", Some("beta"), "");
    e.cooldown("alpha", 0);
    assert_eq!(e.pick(None, &live(&[])).0, Some(third));
}

#[test]
fn grader_defaults_to_task_runner() {
    let mut e = env();
    let t = e.task("first", Some("beta"), "\n## Awaiting-Eval\nr.md\n");
    e.cooldown("beta", 0);
    assert!(!grader_available(
        &e.ctx,
        &fs::read_to_string(&t).unwrap(),
        e.now
    ));
    assert_eq!(e.pick(None, &live(&[])).0, None);
}

#[test]
fn parent_result_preamble_does_not_satisfy_running_dependency() {
    let mut e = env();
    let child = e.task("child", Some("beta"), "\n## Depends-on\nparent\n");
    let t = &e.ctx.tree;
    fs::write(t.run().join("parent.task.md"), "# parent\n").unwrap();
    fs::write(t.done().join("2026-11-12_21-30_parent.task.md"), "# r\n").unwrap();
    assert_eq!(e.pick(None, &live(&[])).0, None);
    let t = &e.ctx.tree;
    fs::rename(
        t.run().join("parent.task.md"),
        t.review().join("parent.task.md"),
    )
    .unwrap();
    assert_eq!(e.pick(None, &live(&[])).0, None);
    let t = &e.ctx.tree;
    fs::remove_file(t.review().join("parent.task.md")).unwrap();
    fs::write(t.done().join("2026-11-12_21-31_parent.task.md"), "# r\n").unwrap();
    assert_eq!(e.pick(None, &live(&[])).0, Some(child));
}

#[test]
fn no_runner_message() {
    let mut e = env_with("");
    let t = e.task("first", None, "");
    let (r, err) = e.pick(None, &live(&[]));
    assert_eq!(r, None);
    assert_eq!(
        err,
        format!(
            "No runner for '{}': set ## Runner or default_runner.\n",
            t.display()
        )
    );
}

#[test]
fn precondition_marker_skips() {
    let mut e = env();
    e.task("first", Some("beta"), "");
    let second = e.task("second", Some("beta"), "");
    fs::write(e.precond.join("first"), "x").unwrap();
    assert_eq!(e.pick(None, &live(&[])).0, Some(second));
}

#[test]
fn worktree_blocker_skips() {
    use support::gitrepo::*;
    let f = fixture("worktree");
    let mut e = env();
    e.ctx.tree = f.tree.clone();
    e.ctx.home = f.home.clone();
    let brief = "\n## Project\niso\n\n## Brief\n`~/b/2026-09-12_big.md`\n";
    e.task("one", Some("beta"), brief);
    let second = e.task("two", Some("beta"), "");
    let wt = add_worktree(&f, "big");
    let gitdir = ai_core::worktree::worktree_gitdir(&wt).unwrap();
    fs::write(wt.join("new.txt"), "x").unwrap();
    fs::write(gitdir.join("ai-owner"), "other-task\n").unwrap();
    assert_eq!(e.pick(None, &live(&[])).0, Some(second));
    fs::write(gitdir.join("ai-owner"), "one\n").unwrap();
    assert_eq!(
        e.pick(None, &live(&[])).0,
        Some(e.ctx.tree.inbox().join("one.md"))
    );
}

#[test]
fn future_cooldown_marker_is_active() {
    let e = env();
    e.cooldown("alpha", -600);
    assert!(!runner_available(&e.ctx, "alpha", e.now));
    assert!(runner_available(&e.ctx, "beta", e.now));
}

#[test]
fn cooldown_expiry() {
    let e = env_with("default_runner=alpha\nauth_cooldown_min=30\n");
    e.cooldown("alpha", 29 * 60);
    assert!(!runner_available(&e.ctx, "alpha", e.now));
    e.cooldown("alpha", 31 * 60);
    assert!(runner_available(&e.ctx, "alpha", e.now));
}

#[test]
fn session_name_rules() {
    assert_eq!(session_name("beta", "a b/ç"), "ai-beta-a-b---");
    let long = "x".repeat(70);
    let s = session_name("beta", &long);
    assert_eq!(s.len(), 50);
    assert_eq!(s, format!("ai-beta-{}", "x".repeat(42)));
}

#[test]
fn resolve_runner_rules() {
    let mut e = env();
    let t = e.task("a", Some(" Beta "), "");
    assert_eq!(
        resolve_runner(&e.ctx, Some(" ALPHA\n"), Some(&t)).as_deref(),
        Some("alpha")
    );
    assert_eq!(
        resolve_runner(&e.ctx, None, Some(&t)).as_deref(),
        Some("beta")
    );
    assert_eq!(resolve_runner(&e.ctx, None, None).as_deref(), Some("alpha"));
    let e2 = env_with("");
    assert_eq!(resolve_runner(&e2.ctx, None, None), None);
    assert_eq!(resolve_runner(&e2.ctx, Some(""), None), None);
}

#[test]
fn providers_dir_defaults_under_ctx_home() {
    let mut e = env();
    let dir = e.ctx.home.join(".config/ai-utils/providers");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("gamma.sh"), NOOPS).unwrap();
    e.ctx.providers_dir = None;
    let t = e.task("first", Some("gamma"), "");
    assert_eq!(e.pick(None, &live(&[])).0, Some(t));
}

#[test]
fn providers_dir_from_config_when_unset() {
    let mut e = env();
    let dir = e.ctx.home.join("cfgprov");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("gamma.sh"), NOOPS).unwrap();
    e.ctx.cfg = Config::parse(
        &format!("default_runner=alpha\nproviders_dir={}\n", dir.display()),
        &e.ctx.home,
    );
    e.ctx.providers_dir = None;
    let t = e.task("first", Some("gamma"), "");
    assert_eq!(e.pick(None, &live(&[])).0, Some(t));
}

#[test]
fn load_error_unknown_message() {
    let e = LoadError::Unknown {
        runner: "x".into(),
        base: Path::new("/b/c").to_path_buf(),
    };
    assert_eq!(
        e.to_string(),
        "load_provider: unknown runner 'x' (no providers/x.sh under /b/c)"
    );
}
