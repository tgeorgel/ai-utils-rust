//! Base and branch helpers == bash `lib.sh` on twin fixtures: each helper runs
//! through `bash_lib` on one twin and through Rust on the other, comparing
//! stdout, stderr and exit status (masked) and, after every step, the
//! repository's `git config --get-regexp '^branch\.'`.
#[macro_use]
mod support;

use ai_core::tree::Tree;
use ai_core::worktree::*;
use pretty_assertions::assert_eq;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use support::gitrepo::{add_ai_worktree, base_branch_tree, branch_with_commit, commit_file};
use support::launcher::{Fixture, GIT_ENV, git_in};
use support::mask;

const REPO: &str = "Projects/demo";

/// One side's result: stdout, stderr, status.
type Out = (String, String, i32);

struct Twin {
    bash: Fixture,
    rust: Fixture,
}

impl Twin {
    /// Two fixtures, each with the `test_worktree.sh` repo, then `setup`.
    fn new(setup: impl Fn(&Fixture, &Path)) -> Twin {
        let t = Twin {
            bash: Fixture::new(),
            rust: Fixture::new(),
        };
        t.each(|fx, repo| {
            fx.git_repo(REPO);
            setup(fx, repo);
        });
        t
    }

    fn repo(fx: &Fixture) -> PathBuf {
        fs::canonicalize(fx.root()).unwrap().join(REPO)
    }

    /// The same step on both twins.
    fn each(&self, step: impl Fn(&Fixture, &Path)) {
        for fx in [&self.bash, &self.rust] {
            step(fx, &Twin::repo(fx));
        }
    }

    /// `script` (with `$REPO` set) in bash against `rust` in Rust.
    fn check(&self, label: &str, script: &str, rust: impl Fn(&Fixture, &Path) -> Out) {
        let repo = Twin::repo(&self.bash);
        let out = self
            .bash
            .bash_lib(&format!("REPO='{}'; {script}", repo.display()));
        let m = |fx: &Fixture, s: &str| {
            let canon = fs::canonicalize(fx.root()).unwrap();
            mask(&mask(s, &canon), fx.root())
        };
        let bash = (
            m(&self.bash, &String::from_utf8_lossy(&out.stdout)),
            m(&self.bash, &String::from_utf8_lossy(&out.stderr)),
            out.status.code().unwrap_or(-1),
        );
        let (o, e, s) = rust(&self.rust, &Twin::repo(&self.rust));
        let rust = (m(&self.rust, &o), m(&self.rust, &e), s);
        assert_eq!(bash, rust, "{label}: {script}");
        assert_eq!(
            branch_config(&Twin::repo(&self.bash)),
            branch_config(&Twin::repo(&self.rust)),
            "{label}: branch config after {script}"
        );
    }
}

/// `git config --get-regexp '^branch\.'`, empty when nothing matches.
fn branch_config(repo: &Path) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(["config", "--get-regexp", r"^branch\."]);
    for (k, v) in GIT_ENV {
        cmd.env(k, v);
    }
    String::from_utf8_lossy(&cmd.output().unwrap().stdout).into_owned()
}

fn line(s: &str) -> Out {
    (format!("{s}\n"), String::new(), 0)
}

fn status(ok: bool) -> Out {
    (String::new(), String::new(), if ok { 0 } else { 1 })
}

fn base_ref(repo: &Path, parent: &str, base: &str) -> Out {
    match worktree_base_ref(repo, parent, base) {
        Ok(r) => line(&r),
        Err(e) => (String::new(), format!("{e}\n"), 1),
    }
}

fn check_base_ref(t: &Twin, parent: &str, base: &str) {
    t.check(
        "worktree_base_ref",
        &format!("worktree_base_ref \"$REPO\" '{parent}' '{base}'"),
        |_, repo| base_ref(repo, parent, base),
    );
}

fn check_unmerged(t: &Twin, branch: &str, base: &str) {
    t.check(
        "branch_unmerged",
        &format!("branch_unmerged \"$REPO\" '{branch}' '{base}'"),
        |_, repo| status(branch_unmerged(repo, branch, base)),
    );
}

#[test]
fn case_7_base_ref() {
    bashref_test!();
    let t = Twin::new(|fx, repo| {
        branch_with_commit(repo, fx.root(), "ai/alpha", "main", "file.txt", "changed\n");
    });
    check_base_ref(&t, "alpha", "main");
    check_base_ref(&t, "", "main");
    check_base_ref(&t, "never-ran", "");
    check_base_ref(&t, "", "no-such-branch");
    // A parent that is not a usable slug is skipped, not an error.
    check_base_ref(&t, "@@@", "main");
    check_base_ref(&t, "@@@", "");
    check_unmerged(&t, "ai/alpha", "main");
    t.each(|_, repo| {
        git_in(repo, &["merge", "-q", "--ff-only", "ai/alpha"]);
    });
    check_base_ref(&t, "alpha", "main");
    check_unmerged(&t, "ai/alpha", "main");
}

#[test]
fn case_7b_merged_by_patch() {
    bashref_test!();
    let t = Twin::new(|fx, repo| {
        branch_with_commit(
            repo,
            fx.root(),
            "ai/rebased",
            "main",
            "rebased.txt",
            "rebased\n",
        );
    });
    check_unmerged(&t, "ai/rebased", "main");
    t.each(|_, repo| {
        commit_file(repo, "upstream.txt", "upstream\n", "someone else's commit");
        git_in(repo, &["cherry-pick", "ai/rebased"]);
    });
    check_unmerged(&t, "ai/rebased", "main");
    check_base_ref(&t, "rebased", "main");
    t.each(|fx, repo| {
        let two_back = git_in(repo, &["rev-parse", "main~2"]);
        branch_with_commit(
            repo,
            fx.root(),
            "ai/altered",
            &two_back,
            "altered.txt",
            "original\n",
        );
        commit_file(repo, "altered.txt", "edited-while-merging\n", "task commit");
    });
    check_unmerged(&t, "ai/altered", "main");
    check_base_ref(&t, "altered", "main");
    check_unmerged(&t, "no/such/branch", "main");
    check_unmerged(&t, "ai/rebased", "no-such-base");
}

#[test]
fn case_task_base_branch() {
    bashref_test!();
    let t = Twin::new(|fx, _| {
        let bt = base_branch_tree(fx);
        let brief = fx.tasks().join("briefs/done/based-brief.md");
        let w = |name: &str, body: String| fs::write(bt.join(name), body).unwrap();
        w(
            "2026-10-30_tick-base.md",
            "## Project\nbased\n\n## Base Branch\n`feature/tick`\n".into(),
        );
        w(
            "2026-10-30_only-ticks.md",
            format!(
                "## Project\nbased\n\n## Base Branch\n``\n\n## Brief\n{}\n",
                brief.display()
            ),
        );
        w(
            "2026-10-30_tick-brief.md",
            format!("## Project\nbased\n\n## Brief\n`{}`\n", brief.display()),
        );
        w(
            "2026-10-30_tilde-gone.md",
            "## Project\nbased\n\n## Brief\n~/no-such-brief.md\n".into(),
        );
    });
    for (name, proj) in [
        ("own", "based"),
        ("from-brief", "based"),
        ("tilde", "based"),
        ("plain", "based"),
        ("gone", "based"),
        ("none", "based"),
        ("unset", "plain"),
        ("unset", ""),
        ("tick-base", "based"),
        ("only-ticks", "based"),
        ("tick-brief", "based"),
        ("tilde-gone", "based"),
    ] {
        let file = format!("inbox/2026-10-30_{name}.md");
        t.check(
            "task_base_branch",
            &format!("task_base_branch \"$TASKS_DIR/{file}\" '{proj}'"),
            |fx, _| {
                let p = fx.tasks().join(&file);
                let c = fs::read_to_string(&p).unwrap();
                let tree = Tree::new(fx.tasks());
                line(&task_base_branch(&p, &c, &tree, proj, fx.root()))
            },
        );
    }
}

fn check_action(t: &Twin, key: &str, base: &str, live: usize, review: usize) {
    t.check(
        "worktree_action",
        &format!("worktree_action \"$REPO\" '{key}' '{base}' {live} {review}"),
        |_, repo| line(worktree_action(repo, key, base, live, review)),
    );
}

#[test]
fn case_worktree_action() {
    bashref_test!();
    let t = Twin::new(|_, repo| {
        add_ai_worktree(repo, "act-open");
    });
    for (live, review) in [(0, 1), (2, 1), (2, 0), (0, 0)] {
        check_action(&t, "act-open", "main", live, review);
    }
    t.each(|_, repo| fs::write(repo.join(".ai-worktrees/act-open/wip.txt"), "wip\n").unwrap());
    check_action(&t, "act-open", "main", 0, 0);
    check_action(&t, "act-open", "main", 1, 0);
    t.each(|_, repo| {
        let wa = repo.join(".ai-worktrees/act-open");
        git_in(&wa, &["add", "wip.txt"]);
        git_in(&wa, &["commit", "-q", "-m", "wip"]);
        git_in(repo, &["worktree", "remove", wa.to_str().unwrap()]);
    });
    check_action(&t, "act-open", "main", 0, 0);
    check_action(&t, "act-open", "", 0, 0);
    t.each(|_, repo| {
        git_in(repo, &["cherry-pick", "ai/act-open"]);
    });
    check_action(&t, "act-open", "main", 0, 0);
    check_action(&t, "no-such-key", "main", 0, 0);
}

fn check_branch_base(t: &Twin, fallback: Option<&str>) {
    let script = match fallback {
        Some(f) => format!("branch_base \"$REPO\" bb-key '{f}'"),
        None => "branch_base \"$REPO\" bb-key".to_owned(),
    };
    t.check("branch_base", &script, |_, repo| {
        line(&branch_base(repo, "bb-key", fallback.unwrap_or("HEAD")))
    });
}

fn check_record(t: &Twin, base: &str) {
    t.check(
        "branch_base_record",
        &format!("branch_base_record \"$REPO\" bb-key '{base}'"),
        |_, repo| status(branch_base_record(repo, "bb-key", base)),
    );
}

#[test]
fn case_branch_base() {
    bashref_test!();
    let t = Twin::new(|_, _| {});
    check_branch_base(&t, Some("main"));
    check_branch_base(&t, None);
    check_branch_base(&t, Some(""));
    check_record(&t, "");
    check_branch_base(&t, Some("main"));
    t.each(|_, repo| {
        git_in(repo, &["branch", "-q", "feature/x", "main"]);
        git_in(repo, &["branch", "-q", "ai/bb-key", "main"]);
    });
    check_record(&t, "feature/x");
    check_record(&t, "other");
    check_branch_base(&t, Some("main"));
    t.each(|_, repo| {
        let wt = repo.join(".ai-worktrees/bb-key");
        git_in(
            repo,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "ai/bb-key"],
        );
        commit_file(&wt, "b.txt", "b\n", "b");
        git_in(repo, &["worktree", "remove", wt.to_str().unwrap()]);
    });
    check_branch_base(&t, Some("main"));
    t.each(|_, repo| {
        git_in(repo, &["checkout", "-q", "feature/x"]);
        git_in(repo, &["merge", "-q", "ai/bb-key"]);
        git_in(repo, &["checkout", "-q", "main"]);
    });
    check_action(&t, "bb-key", "feature/x", 0, 0);
    check_action(&t, "bb-key", "main", 0, 0);
    t.each(|_, repo| {
        git_in(repo, &["branch", "-q", "-D", "ai/bb-key"]);
    });
    check_branch_base(&t, Some("main"));
    // A recorded empty value reads as unrecorded.
    t.each(|_, repo| {
        git_in(repo, &["config", "branch.ai/bb-key.aiBase", ""]);
    });
    check_branch_base(&t, Some("main"));
    check_record(&t, "other");
}

const STEP: &str = "## Project\niso\n\n## Brief\n/x/briefs/done/my-refactor-brief.md\n";

fn check_keys(t: &Twin, exclude: Option<&str>) {
    let script = match exclude {
        Some(e) => format!("active_task_keys \"$TASKS_DIR/{e}\""),
        None => "active_task_keys".to_owned(),
    };
    t.check("active_task_keys", &script, |fx, _| {
        let tree = Tree::new(fx.tasks());
        let ex = exclude.map(|e| fx.tasks().join(e));
        let keys = active_task_keys(&tree, ex.as_deref());
        let out: String = keys.iter().map(|k| format!("{k}\n")).collect();
        (out, String::new(), 0)
    });
}

#[test]
fn case_13_active_task_keys() {
    bashref_test!();
    let t = Twin::new(|fx, _| {
        let d = fx.tasks();
        for sub in ["run", "review"] {
            fs::create_dir_all(d.join(sub)).unwrap();
        }
        let w = |rel: &str, body: &str| fs::write(d.join(rel), body).unwrap();
        w("inbox/2026-10-30_step-2.md", STEP);
        w("run/2026-10-30_step-1.md", STEP);
        w("review/2026-10-29_alpha.md", "");
        w("inbox/2026-10-30_B-upper.md", "# t\n");
        w("inbox/2026-10-30_b-own.md", "# t\n");
        w("inbox/.hidden.md", "# t\n");
        w("inbox/notes.txt", "# t\n");
        w("inbox/@@@.md", "# t\n");
        w("inbox/2026-10-30_bad-brief.md", "## Brief\n@@@\n");
        fs::create_dir_all(d.join("inbox/dir.md")).unwrap();
    });
    check_keys(&t, None);
    check_keys(&t, Some("run/2026-10-30_step-1.md"));
    check_keys(&t, Some("run/../run/2026-10-30_step-1.md"));
    check_keys(&t, Some("inbox/no-such.md"));
    t.each(|fx, _| fs::remove_file(fx.tasks().join("inbox/2026-10-30_step-2.md")).unwrap());
    check_keys(&t, Some("run/2026-10-30_step-1.md"));
    // No run/ or review/ at all.
    t.each(|fx, _| {
        fs::remove_dir_all(fx.tasks().join("run")).unwrap();
        fs::remove_dir_all(fx.tasks().join("review")).unwrap();
    });
    check_keys(&t, None);
}
