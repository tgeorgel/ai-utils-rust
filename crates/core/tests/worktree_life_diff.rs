//! The worktree lifecycle == bash `lib.sh` (and `ai-task`'s
//! `prune_isolated_worktrees`) on twin fixtures: every step runs as a bash
//! script on one twin and as the Rust call on the other. Compared after each
//! step: stdout, stderr and exit status (paths masked to `<TREE>`, commit
//! hashes to `<SHA>`), `git worktree list --porcelain`, the files under
//! `.ai-worktrees/`, `git log --format=%T%n%B` of every `ai/*` branch,
//! `info/exclude`, the git-dir bookkeeping files, the main tree's status and
//! the hooks' mark files.
#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::ctx::Ctx;
use ai_core::locks::try_lock;
use ai_core::tree::Tree;
use ai_core::worktree::*;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use support::launcher::{Fixture, git_in};
use support::mask;

const REPO: &str = "Projects/demo";

/// One side's result: stdout, stderr, status.
type Out = (String, String, i32);

struct Twin {
    bash: Fixture,
    rust: Fixture,
}

/// Every `[0-9a-f]{7,40}` word becomes `<SHA>`.
fn mask_hex(s: &str) -> String {
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let hex = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        let n = b[i..].iter().take_while(|&&c| hex(c)).count();
        let at_start = i == 0 || !word(b[i - 1]);
        let at_end = b.get(i + n).is_none_or(|&c| !word(c));
        if at_start && at_end && (7..=40).contains(&n) {
            out.push_str(&s[copied..i]);
            out.push_str("<SHA>");
            copied = i + n;
        }
        i += n.max(1);
    }
    out.push_str(&s[copied..]);
    out
}

fn canon(fx: &Fixture) -> PathBuf {
    fs::canonicalize(fx.root()).unwrap()
}

fn m(fx: &Fixture, s: &str) -> String {
    mask_hex(&mask(&mask(s, &canon(fx)), fx.root()))
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (k, v) in support::launcher::GIT_ENV {
        cmd.env(k, v);
    }
    String::from_utf8_lossy(&cmd.output().unwrap().stdout).into_owned()
}

fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
        let meta = fs::symlink_metadata(&p).unwrap();
        let mode = meta.permissions().mode() & 0o777;
        let v = if meta.file_type().is_symlink() {
            format!("-> {}", fs::read_link(&p).unwrap().display())
        } else if meta.is_dir() {
            if e.file_name() != ".git" {
                walk(base, &p, out);
            }
            format!("dir {mode:o}")
        } else {
            format!(
                "{mode:o} {}",
                String::from_utf8_lossy(&fs::read(&p).unwrap())
            )
        };
        out.insert(rel, v);
    }
}

/// Everything git-visible the lifecycle can change, masked.
fn state(fx: &Fixture) -> BTreeMap<String, String> {
    let repo = canon(fx).join(REPO);
    let mut s = BTreeMap::new();
    s.insert(
        "worktree list".into(),
        git_out(&repo, &["worktree", "list", "--porcelain"]),
    );
    s.insert("status".into(), git_out(&repo, &["status", "--porcelain"]));
    let mut files = BTreeMap::new();
    walk(
        &repo.join(".ai-worktrees"),
        &repo.join(".ai-worktrees"),
        &mut files,
    );
    for (k, v) in files {
        s.insert(format!("wt:{k}"), v);
    }
    for r in git_out(
        &repo,
        &["for-each-ref", "--format=%(refname)", "refs/heads/ai/"],
    )
    .lines()
    {
        s.insert(
            format!("log:{r}"),
            git_out(&repo, &["log", "--format=%T%n%B", r]),
        );
    }
    let gd = repo.join(".git");
    s.insert(
        "exclude".into(),
        fs::read_to_string(gd.join("info/exclude")).unwrap_or_else(|_| "<none>".into()),
    );
    if let Ok(entries) = fs::read_dir(gd.join("worktrees")) {
        for e in entries.flatten() {
            for f in ["ai-owner", "ai-setup-done", "ai-setup-paths"] {
                let v = fs::read_to_string(e.path().join(f)).unwrap_or_else(|_| "<none>".into());
                s.insert(format!("gitdir:{}/{f}", e.file_name().to_string_lossy()), v);
            }
        }
    }
    for f in ["Projects/setup-count", "teardown-marks"] {
        if let Ok(v) = fs::read_to_string(fx.root().join(f)) {
            s.insert(format!("mark:{f}"), v);
        }
    }
    s.into_iter().map(|(k, v)| (k, m(fx, &v))).collect()
}

impl Twin {
    /// Two fixtures, each with the `test_worktree.sh` repo, `tasks/inbox`,
    /// `run`, `review` and `projects`, then `setup`.
    fn new(setup: impl Fn(&Fixture, &Path)) -> Twin {
        let t = Twin {
            bash: Fixture::new(),
            rust: Fixture::new(),
        };
        t.each(|fx, _| {
            fx.git_repo(REPO);
            for d in ["inbox", "run", "review", "projects"] {
                fs::create_dir_all(fx.tasks().join(d)).unwrap();
            }
        });
        t.each(setup);
        t
    }

    fn repo(fx: &Fixture) -> PathBuf {
        canon(fx).join(REPO)
    }

    /// The same step on both twins.
    fn each(&self, step: impl Fn(&Fixture, &Path)) {
        for fx in [&self.bash, &self.rust] {
            step(fx, &Twin::repo(fx));
        }
    }

    /// `script` (with `$REPO` and `$TD`, the teardown script, set) in bash
    /// against `rust` in Rust, then the two states.
    fn check(&self, label: &str, script: &str, rust: impl Fn(&Fixture, &Path, &Tree) -> Out) {
        let repo = Twin::repo(&self.bash);
        let out = self.bash.bash_lib(&format!(
            "REPO='{}'; TD=$(cat \"$HOME/td.sh\" 2>/dev/null); SETUP=$(cat \"$HOME/setup.sh\" 2>/dev/null); {script}",
            repo.display()
        ));
        let bash = (
            m(&self.bash, &String::from_utf8_lossy(&out.stdout)),
            m(&self.bash, &String::from_utf8_lossy(&out.stderr)),
            out.status.code().unwrap_or(-1),
        );
        let tree = Tree::new(self.rust.tasks());
        let (o, e, s) = rust(&self.rust, &Twin::repo(&self.rust), &tree);
        let rust = (m(&self.rust, &o), m(&self.rust, &e), s);
        assert_eq!(bash, rust, "{label}: {script}");
        assert_eq!(
            state(&self.bash),
            state(&self.rust),
            "{label}: state after {script}"
        );
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn status(ok: bool, err: Vec<u8>) -> Out {
    (String::new(), text(&err), if ok { 0 } else { 1 })
}

fn lines(v: &[String]) -> String {
    v.iter().map(|l| format!("{l}\n")).collect()
}

/// A path argument as the bash script spells it: `$REPO<rest>`.
fn at(repo: &Path, rest: &str) -> PathBuf {
    PathBuf::from(format!("{}{rest}", repo.display()))
}

fn check_ensure(t: &Twin, dir: &str, name: &str, base: &str) {
    t.check(
        "worktree_ensure",
        &format!("worktree_ensure \"$REPO{dir}\" '{name}' '{base}'"),
        |_, repo, _| {
            let mut err = Vec::new();
            match worktree_ensure(&at(repo, dir), name, base, &mut err) {
                Ok(p) => (format!("{}\n", p.display()), text(&err), 0),
                Err(e) => {
                    let last = text(&err)
                        .trim_end_matches('\n')
                        .rsplit('\n')
                        .next()
                        .unwrap_or("")
                        .to_owned();
                    assert_eq!(e.message, last, "message is the last err line");
                    (String::new(), text(&err), i32::from(e.code))
                }
            }
        },
    );
}

/// `bash_script` is `None` for `"$SETUP"`, else the script, single-quoted.
fn check_setup(t: &Twin, key: &str, bash_script: Option<&str>, rust_script: &str) {
    let word = bash_script.map_or_else(|| "\"$SETUP\"".to_owned(), |s| format!("'{s}'"));
    t.check(
        "worktree_setup",
        &format!("worktree_setup \"$REPO/.ai-worktrees/{key}\" \"$REPO\" {word}"),
        |_, repo, _| {
            let mut err = Vec::new();
            let ok = worktree_setup(
                &at(repo, &format!("/.ai-worktrees/{key}")),
                repo,
                rust_script,
                600,
                &mut err,
            );
            (String::new(), text(&err), if ok { 0 } else { 2 })
        },
    );
}

fn check_dirty(t: &Twin, key: &str) {
    t.check(
        "worktree_dirty",
        &format!("worktree_dirty \"$REPO/.ai-worktrees/{key}\""),
        |_, repo, _| match worktree_dirty(&at(repo, &format!("/.ai-worktrees/{key}"))) {
            Some(s) if s.is_empty() => (String::new(), String::new(), 0),
            Some(s) => (format!("{s}\n"), String::new(), 0),
            None => (String::new(), String::new(), 1),
        },
    );
}

fn check_commit(t: &Twin, key: &str, msg: &str) {
    t.each(|fx, _| fs::write(fx.root().join("msg"), msg).unwrap());
    t.check(
        "worktree_commit",
        &format!("worktree_commit \"$REPO/.ai-worktrees/{key}\" \"$HOME/msg\" 2>/dev/null"),
        |fx, repo, _| {
            let ok = worktree_commit(
                &at(repo, &format!("/.ai-worktrees/{key}")),
                &fx.root().join("msg"),
                &[],
            );
            status(ok, Vec::new())
        },
    );
}

fn check_claim(t: &Twin, key: &str, slug: &str) {
    t.check(
        "worktree_claim",
        &format!("worktree_claim \"$REPO/.ai-worktrees/{key}\" '{slug}'"),
        |_, repo, _| match worktree_claim(&at(repo, &format!("/.ai-worktrees/{key}")), slug) {
            Ok(()) => (String::new(), String::new(), 0),
            Err(ClaimError::Held(o)) => (format!("{o}\n"), String::new(), 1),
            Err(ClaimError::NoGitDir) => (String::new(), String::new(), 2),
        },
    );
}

/// `worktree_remove "$REPO<dir>" <name> [$TD|<teardown>] <container> <proj>`;
/// `td` `None` passes `$TD`.
fn check_remove(t: &Twin, dir: &str, name: &str, td: Option<&str>, container: &str, proj: &str) {
    let td_arg = match td {
        None => "\"$TD\"".to_owned(),
        Some(s) => format!("'{s}'"),
    };
    t.check(
        "worktree_remove",
        &format!("worktree_remove \"$REPO{dir}\" '{name}' {td_arg} '{container}' '{proj}'"),
        |fx, repo, _| {
            let td = td.map_or_else(|| read(fx, "td.sh"), str::to_owned);
            let mut err = Vec::new();
            let ok = worktree_remove(&at(repo, dir), name, &td, container, proj, &[], &mut err);
            status(ok, err)
        },
    );
}

fn check_prune(t: &Twin, dir: &str, with_td: bool, container: &str, proj: &str) {
    let td_arg = if with_td { "\"$TD\"" } else { "''" };
    t.check(
        "worktree_prune",
        &format!("worktree_prune \"$REPO{dir}\" {td_arg} '{container}' '{proj}'"),
        |fx, repo, tree| {
            let td = if with_td {
                read(fx, "td.sh")
            } else {
                String::new()
            };
            let mut err = Vec::new();
            let pruned = worktree_prune(tree, &at(repo, dir), &td, container, proj, &mut err);
            (lines(&pruned), text(&err), 0)
        },
    );
}

fn read(fx: &Fixture, rel: &str) -> String {
    fs::read_to_string(fx.root().join(rel)).unwrap_or_default()
}

/// `test_worktree.sh`'s `$TEARDOWN` in `$HOME/td.sh`, marking into
/// `$HOME/teardown-marks`.
fn write_teardown(fx: &Fixture) {
    let marks = fx.root().join("teardown-marks");
    let td = format!(
        "```bash\necho \"td $(basename \"$AI_WORKTREE\") main=$AI_MAIN_WORKDIR cwt=${{AI_CONTAINER_WORKTREE:-none}} pwd=$(basename \"$PWD\") gitfile=$([ -e .git ] && echo yes || echo no)\" >> {}\n```",
        marks.display()
    );
    fs::write(fx.root().join("td.sh"), td).unwrap();
}

const SETUP: &str =
    "```sh\nln -s ../../vendor-src vendor\necho run >> \"$AI_MAIN_WORKDIR/../setup-count\"\n```";

fn write_setup(fx: &Fixture, repo: &Path) {
    fs::write(fx.root().join("setup.sh"), SETUP).unwrap();
    fs::create_dir_all(repo.join("vendor-src")).unwrap();
}

#[test]
fn case_3_ensure() {
    bashref_test!();
    let t = Twin::new(|_, _| {});
    check_ensure(&t, "/", "2026-10-29_alpha.md", "");
    t.each(|_, repo| {
        fs::write(repo.join(".ai-worktrees/alpha/file.txt"), "one\nchanged\n").unwrap()
    });
    check_ensure(&t, "", "alpha", "");
    t.each(|_, repo| fs::create_dir_all(repo.join(".ai-worktrees/squatter")).unwrap());
    check_ensure(&t, "", "squatter", "");
    t.each(|_, repo| fs::remove_dir(repo.join(".ai-worktrees/squatter")).unwrap());
    t.each(|fx, _| fs::create_dir_all(fx.root().join("norepo")).unwrap());
    t.check(
        "worktree_ensure non-repository",
        "worktree_ensure \"$HOME/norepo\" x",
        |fx, _, _| {
            let mut err = Vec::new();
            let e = worktree_ensure(&fx.root().join("norepo"), "x", "", &mut err).unwrap_err();
            (String::new(), text(&err), i32::from(e.code))
        },
    );
    check_ensure(&t, "", "@@@", "");
    t.each(|_, repo| {
        git_in(repo, &["branch", "-q", "feature/x", "main"]);
    });
    check_ensure(&t, "", "2026-10-30_based.md", "feature/x");
    check_ensure(&t, "", "bad-base", "no-such-ref");
    // A squatting symlink, dangling or not, is refused like a directory
    // only when it resolves.
    t.each(|fx, repo| {
        std::os::unix::fs::symlink(
            fx.root().join("nowhere"),
            repo.join(".ai-worktrees/dangling"),
        )
        .unwrap();
    });
    check_ensure(&t, "", "dangling", "");
}

#[test]
fn ensure_exclude_without_newline() {
    bashref_test!();
    let t = Twin::new(|_, repo| fs::write(repo.join(".git/info/exclude"), "# local").unwrap());
    check_ensure(&t, "", "alpha", "");
    check_ensure(&t, "", "alpha", "");
    t.each(|_, repo| fs::remove_dir_all(repo.join(".git/info")).unwrap());
    check_ensure(&t, "", "beta", "");
}

#[test]
fn case_4_setup() {
    bashref_test!();
    let t = Twin::new(write_setup);
    check_ensure(&t, "", "alpha", "");
    check_setup(&t, "alpha", None, SETUP);
    check_setup(&t, "alpha", None, SETUP);
    check_ensure(&t, "", "failing", "");
    check_setup(&t, "failing", Some("false"), "false");
    check_ensure(&t, "", "empty", "");
    check_setup(&t, "empty", Some("```\n  \n```"), "```\n  \n```");
    check_ensure(&t, "", "noisy", "");
    check_setup(
        &t,
        "noisy",
        Some("echo out; echo e >&2; mkdir -p a/b; touch a/b/c x; exit 0"),
        "echo out; echo e >&2; mkdir -p a/b; touch a/b/c x; exit 0",
    );
    check_dirty(&t, "noisy");
    check_setup(&t, "nowhere", Some("true"), "true");
    t.check(
        "worktree_setup timeout",
        "worktree_setup \"$REPO/.ai-worktrees/failing\" \"$REPO\" 'echo slow; sleep 5' 1",
        |_, repo, _| {
            let mut err = Vec::new();
            let ok = worktree_setup(
                &repo.join(".ai-worktrees/failing"),
                repo,
                "echo slow; sleep 5",
                1,
                &mut err,
            );
            (String::new(), text(&err), if ok { 0 } else { 2 })
        },
    );
}

#[test]
fn case_5_dirty_commit() {
    bashref_test!();
    let t = Twin::new(write_setup);
    check_ensure(&t, "", "alpha", "");
    check_setup(&t, "alpha", None, SETUP);
    check_dirty(&t, "alpha");
    t.each(|_, repo| {
        fs::write(repo.join(".ai-worktrees/alpha/file.txt"), "one\nchanged\n").unwrap()
    });
    check_claim(&t, "alpha", "alpha");
    check_dirty(&t, "alpha");
    check_commit(&t, "alpha", "Add change\n\nbody\n");
    check_dirty(&t, "alpha");
    check_commit(&t, "alpha", "Add change\n\nbody\n");
    // Paths file without a final newline: its last line is not read.
    t.each(|_, repo| {
        let wt = repo.join(".ai-worktrees/alpha");
        fs::write(wt.join("one.txt"), "1\n").unwrap();
        fs::write(wt.join("two.txt"), "2\n").unwrap();
        let gd = PathBuf::from(git_in(
            &wt,
            &["rev-parse", "--path-format=absolute", "--git-dir"],
        ));
        fs::write(gd.join("ai-setup-paths"), "vendor\none.txt\ntwo.txt").unwrap();
    });
    check_dirty(&t, "alpha");
    check_commit(&t, "alpha", "Second\n");
    check_commit(&t, "nowhere", "x\n");
}

#[test]
fn case_6_remove_recheckout() {
    bashref_test!();
    let t = Twin::new(|_, _| {});
    check_ensure(&t, "", "alpha", "");
    t.each(|_, repo| {
        fs::write(repo.join(".ai-worktrees/alpha/file.txt"), "one\nchanged\n").unwrap()
    });
    check_commit(&t, "alpha", "Add change\n");
    t.each(|_, repo| fs::write(repo.join(".ai-worktrees/alpha/new.txt"), "wip\n").unwrap());
    check_remove(&t, "", "alpha", Some(""), "", "");
    t.each(|_, repo| fs::remove_file(repo.join(".ai-worktrees/alpha/new.txt")).unwrap());
    check_remove(&t, "", "alpha", Some(""), "", "");
    check_remove(&t, "", "alpha", Some(""), "", "");
    check_remove(&t, "", "@@@", Some(""), "", "");
    check_ensure(&t, "", "alpha", "");
    // Deleted by hand while registered: ensure prunes and re-adds it.
    t.each(|_, repo| fs::remove_dir_all(repo.join(".ai-worktrees/alpha")).unwrap());
    check_ensure(&t, "", "alpha", "");
}

#[test]
fn case_8_prune() {
    bashref_test!();
    let t = Twin::new(|_, _| {});
    check_ensure(&t, "", "alpha", "");
    check_ensure(&t, "", "failing", "");
    check_setup(&t, "failing", Some("false"), "false");
    t.each(|fx, _| fs::write(fx.tasks().join("review/2026-10-29_alpha.md"), "").unwrap());
    check_ensure(&t, "", "beta", "");
    check_ensure(&t, "", "gamma", "");
    t.each(|_, repo| fs::write(repo.join(".ai-worktrees/gamma/wip.txt"), "wip\n").unwrap());
    check_prune(&t, "", false, "", "");
    check_prune(&t, "", false, "", "");
    t.each(|fx, _| fs::create_dir_all(fx.root().join("norepo")).unwrap());
    t.check(
        "worktree_prune non-repository",
        "worktree_prune \"$HOME/norepo\"",
        |fx, _, tree| {
            let mut err = Vec::new();
            let p = worktree_prune(tree, &fx.root().join("norepo"), "", "", "", &mut err);
            (lines(&p), text(&err), 0)
        },
    );
}

#[test]
fn case_10_subdirectory_ensure() {
    bashref_test!();
    let t = Twin::new(|_, _| {});
    check_ensure(&t, "/sub", "delta", "");
    check_ensure(&t, "/sub/", "delta", "");
    for (dir, c) in [
        ("/sub", "/var/www/demo"),
        ("", "/var/www/demo/"),
        ("", ""),
        ("/nope", "/x"),
    ] {
        t.check(
            "worktree_container_path",
            &format!("worktree_container_path \"$REPO{dir}\" '{c}'"),
            |_, repo, _| {
                let s = worktree_container_path(&at(repo, dir), c);
                let out = if s.is_empty() { s } else { format!("{s}\n") };
                (out, String::new(), 0)
            },
        );
    }
}

#[test]
fn case_12_claim_owner() {
    bashref_test!();
    let t = Twin::new(|_, _| {});
    check_ensure(&t, "", "my-refactor-brief", "");
    let k = "my-refactor-brief";
    check_claim(&t, k, "step-1");
    t.each(|_, repo| {
        fs::write(
            repo.join(".ai-worktrees/my-refactor-brief/step1.txt"),
            "step1\n",
        )
        .unwrap()
    });
    check_claim(&t, k, "step-1");
    check_claim(&t, k, "step-2");
    check_commit(&t, k, "Step 1\n");
    check_claim(&t, k, "step-2");
    t.each(|_, repo| {
        fs::write(
            repo.join(".ai-worktrees/my-refactor-brief/step2.txt"),
            "step2\n",
        )
        .unwrap()
    });
    check_commit(&t, k, "Step 2\n");
    check_claim(&t, k, "step-3");
    check_claim(&t, k, "step-4");
    check_claim(&t, "nowhere", "x");
}

const STEP: &str = "## Project\niso\n\n## Brief\n/x/briefs/done/my-refactor-brief.md\n";

fn check_blocker(t: &Twin, name: &str) {
    t.check(
        "worktree_blocker",
        &format!("worktree_blocker \"$TASKS_DIR/inbox/{name}\""),
        |fx, _, tree| match worktree_blocker(tree, &fx.tasks().join("inbox").join(name), fx.root())
        {
            Some(o) => (format!("{o}\n"), String::new(), 0),
            None => (String::new(), String::new(), 1),
        },
    );
}

#[test]
fn case_14_blocker() {
    bashref_test!();
    let t = Twin::new(|fx, _| {
        let d = fx.tasks();
        let w = |rel: &str, body: &str| fs::write(d.join(rel), body).unwrap();
        w(
            "projects/plain.md",
            "## Working Directory\n`~/Projects/demo/`\n",
        );
        w(
            "projects/iso.md",
            "## Working Directory\n`~/Projects/demo/`\n\n## Aliases\n- `iso-alias`\n\n## Isolation: worktree\n",
        );
        w("inbox/2026-10-30_step-1.md", STEP);
        w("inbox/2026-10-30_step-2.md", STEP);
        w(
            "inbox/2026-10-30_shared.md",
            "## Project\nplain\n\n## Brief\n/x/my-refactor-brief.md\n",
        );
        w("inbox/2026-10-30_hand-written.md", "## Project\niso\n");
    });
    check_blocker(&t, "2026-10-30_step-2.md");
    check_ensure(&t, "", "my-refactor-brief", "");
    check_claim(&t, "my-refactor-brief", "step-1");
    check_blocker(&t, "2026-10-30_step-2.md");
    t.each(|_, repo| {
        fs::write(
            repo.join(".ai-worktrees/my-refactor-brief/wip.txt"),
            "wip\n",
        )
        .unwrap()
    });
    for n in ["step-2", "step-1", "shared", "hand-written"] {
        check_blocker(&t, &format!("2026-10-30_{n}.md"));
    }
}

#[test]
fn case_10_teardown_a() {
    bashref_test!();
    let t = Twin::new(|fx, _| write_teardown(fx));
    check_ensure(&t, "", "td-a", "");
    check_remove(&t, "", "td-a", None, "/srv/demo", "iso");
    check_ensure(&t, "", "td-sub", "");
    check_remove(&t, "/sub", "td-sub", None, "/srv/demo/", "");
    check_ensure(&t, "", "td-dirty", "");
    t.each(|_, repo| {
        fs::write(
            repo.join(".ai-worktrees/td-dirty/td-uncommitted.txt"),
            "wip\n",
        )
        .unwrap()
    });
    check_remove(&t, "", "td-dirty", None, "", "");
    // Trailing slash on the working directory: AI_MAIN_WORKDIR loses it.
    check_ensure(&t, "", "td-slash", "");
    check_remove(&t, "/", "td-slash", None, "/srv/demo", "iso");
}

#[test]
fn case_10_teardown_b() {
    bashref_test!();
    let t = Twin::new(|_, _| {});
    check_ensure(&t, "", "td-b", "");
    check_remove(&t, "", "td-b", Some("echo trying; exit 7"), "", "iso");
    check_ensure(&t, "", "td-b2", "");
    check_remove(
        &t,
        "",
        "td-b2",
        Some("```\necho e >&2\nexit 3\n```"),
        "",
        "",
    );
    for (key, label) in [("td-b3", "iso"), ("td-b4", "")] {
        t.check(
            "worktree_teardown",
            &format!("mkdir -p \"$HOME/{key}\"; worktree_teardown \"$HOME/{key}/\" \"$REPO/\" 'pwd; exit 2' '/c/' '{label}'"),
            |fx, repo, _| {
                fs::create_dir_all(fx.root().join(key)).unwrap();
                let mut err = Vec::new();
                worktree_teardown(&at(&canon(fx), &format!("/{key}/")), &at(repo, "/"), "pwd; exit 2", "/c/", label, &[], &mut err);
                (String::new(), text(&err), 0)
            },
        );
    }
}

#[test]
fn case_10_teardown_c() {
    bashref_test!();
    let t = Twin::new(|fx, repo| {
        write_teardown(fx);
        let left = repo.join(".ai-worktrees/td-left/storage");
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join("laravel.log"), "log\n").unwrap();
    });
    check_ensure(&t, "", "gamma", "");
    t.each(|_, repo| fs::write(repo.join(".ai-worktrees/gamma/wip.txt"), "wip\n").unwrap());
    check_prune(&t, "", true, "/srv/demo", "iso");
}

#[test]
fn case_10_teardown_d() {
    bashref_test!();
    let t = Twin::new(|fx, repo| {
        write_teardown(fx);
        let base = repo.join(".ai-worktrees");
        fs::create_dir_all(base.join("td-clone")).unwrap();
        git_in(&base.join("td-clone"), &["init", "-q"]);
        fs::create_dir_all(base.join("td-gitfile")).unwrap();
        fs::write(base.join("td-gitfile/.git"), "gitdir: /nowhere\n").unwrap();
        fs::create_dir_all(base.join("td-active")).unwrap();
        fs::write(fx.tasks().join("inbox/2026-11-25_td-active.md"), "").unwrap();
    });
    check_prune(&t, "", true, "/srv/demo", "iso");
}

#[test]
fn case_10_teardown_e() {
    bashref_test!();
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root ignores mode bits (as test_worktree.sh)");
        return;
    }
    let t = Twin::new(|_, _| {});
    let mode = |p: &Path, m: u32| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    check_ensure(&t, "", "td-e", "");
    t.each(|_, repo| {
        let wt = repo.join(".ai-worktrees/td-e");
        fs::create_dir_all(wt.join("cache")).unwrap();
        fs::write(wt.join("cache/services.php"), "x\n").unwrap();
        git_in(&wt, &["add", "-A"]);
        git_in(&wt, &["commit", "-qm", "cache"]);
        mode(&wt.join("cache"), 0o555);
    });
    check_remove(&t, "", "td-e", Some(""), "", "");
    t.each(|_, repo| mode(&repo.join(".ai-worktrees/td-e/cache"), 0o755));
    check_prune(&t, "", false, "", "");
    t.each(|_, repo| {
        let e2 = repo.join(".ai-worktrees/td-e2/cache");
        fs::create_dir_all(&e2).unwrap();
        fs::write(e2.join("packages.php"), "x\n").unwrap();
        mode(&e2, 0o555);
    });
    check_prune(&t, "", false, "", "");
    t.each(|_, repo| mode(&repo.join(".ai-worktrees/td-e2/cache"), 0o755));
    check_prune(&t, "", false, "", "");
    t.each(|_, repo| {
        let _ = fs::remove_dir_all(repo.join(".ai-worktrees/td-e"));
    });
}

#[test]
fn prune_guards_match_bash() {
    bashref_test!();
    let t = Twin::new(|fx, repo| {
        write_teardown(fx);
        let base = repo.join(".ai-worktrees");
        fs::create_dir_all(base.join("has-gitfile")).unwrap();
        fs::write(base.join("has-gitfile/.git"), "gitdir: /nowhere\n").unwrap();
        fs::create_dir_all(base.join("has-gitdir/.git")).unwrap();
        fs::create_dir_all(base.join("has-gitlink")).unwrap();
        std::os::unix::fs::symlink("/nowhere", base.join("has-gitlink/.git")).unwrap();
        let outside = fx.root().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), "keep\n").unwrap();
        std::os::unix::fs::symlink(&outside, base.join("a-symlink")).unwrap();
        fs::create_dir_all(base.join("leftover/storage")).unwrap();
        fs::write(base.join("leftover/storage/x.log"), "x\n").unwrap();
        fs::create_dir_all(base.join(".dotted")).unwrap();
        fs::write(base.join("plain-file"), "f\n").unwrap();
        fs::create_dir_all(base.join("2026-10-29_dated")).unwrap();
        fs::write(
            fx.tasks().join("run/2026-11-01_busy.md"),
            "## Brief\n/x/active-key.md\n",
        )
        .unwrap();
    });
    for key in ["dirty", "active-key", "finished", "Upper"] {
        check_ensure(&t, "", key, "");
    }
    t.each(|_, repo| fs::write(repo.join(".ai-worktrees/dirty/wip.txt"), "wip\n").unwrap());
    check_prune(&t, "", true, "/srv/demo", "iso");
    t.each(|fx, _| {
        assert!(
            fx.root().join("outside/keep.txt").is_file(),
            "symlink target untouched"
        );
    });
    // Busy run gone: its key is pruned next time.
    t.each(|fx, _| fs::remove_file(fx.tasks().join("run/2026-11-01_busy.md")).unwrap());
    check_prune(&t, "/sub", true, "/srv/demo", "iso");
}

/// Projects `iso-a`, `iso-b` and `iso-busy` (worktree) and `plain`
/// (shared), each on its own repo with one clean finished worktree; `iso-b`
/// has a failing teardown and a container path, `iso-a` a dirty worktree.
fn prune_tree(fx: &Fixture) {
    let t = Tree::new(fx.tasks());
    fs::create_dir_all(t.projects()).unwrap();
    for (proj, extra) in [
        ("iso-a", "\n## Isolation: worktree\n"),
        (
            "iso-b",
            "\n## Isolation\n`Worktree`\n\n## Container Path\n`/srv/b/`\n\n## Worktree Teardown\n```\necho \"bye $AI_CONTAINER_WORKTREE\"\necho oops >&2\nexit 4\n```\n\n## Description\nx\n",
        ),
        ("iso-busy", "\n## Isolation: worktree\n"),
        ("plain", ""),
    ] {
        let repo = fx.git_repo(&format!("Projects/{proj}"));
        let mut err = Vec::new();
        worktree_ensure(&repo, &format!("done-{proj}"), "", &mut err).unwrap();
        let body = format!("## Working Directory\n`~/Projects/{proj}/`\n{extra}");
        fs::write(t.projects().join(format!("{proj}.md")), body).unwrap();
    }
    let a = fx.root().join("Projects/iso-a");
    worktree_ensure(&a, "dirty", "", &mut Vec::new()).unwrap();
    fs::write(a.join(".ai-worktrees/dirty/wip.txt"), "wip\n").unwrap();
    // A project whose working directory is gone, and one with none.
    fs::write(
        t.projects().join("iso-gone.md"),
        "## Working Directory\n`~/Projects/gone`\n\n## Isolation: worktree\n",
    )
    .unwrap();
    fs::write(t.projects().join("iso-nowd.md"), "## Isolation: worktree\n").unwrap();
    fs::write(t.projects().join("bogus.md"), "## Isolation: sandbox\n").unwrap();
}

fn pruned_state(fx: &Fixture) -> BTreeMap<String, String> {
    let mut s = BTreeMap::new();
    for proj in ["iso-a", "iso-b", "iso-busy", "plain"] {
        let repo = canon(fx).join("Projects").join(proj);
        s.insert(
            proj.to_owned(),
            m(fx, &git_out(&repo, &["worktree", "list", "--porcelain"])),
        );
    }
    let mut locks: Vec<String> = fs::read_dir(fx.tasks().join(".locks"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    locks.sort();
    s.insert("locks".into(), locks.join(","));
    s
}

#[test]
fn prune_isolated_worktrees_output() {
    bashref_test!();
    let (bash, rust) = (Fixture::new(), Fixture::new());
    prune_tree(&bash);
    prune_tree(&rust);
    // Held by "another process": a separate open file description.
    let _busy_b = try_lock(&Tree::new(bash.tasks()).project_lock("iso-busy"))
        .unwrap()
        .unwrap();
    let _busy_r = try_lock(&Tree::new(rust.tasks()).project_lock("iso-busy"))
        .unwrap()
        .unwrap();
    let out = bash.bash_lib(
        "eval \"$(sed -n '/^prune_isolated_worktrees() {/,/^}/p' \"$HOME/app/ai-task\")\"; prune_isolated_worktrees",
    );
    let ctx = Ctx {
        tree: Tree::new(rust.tasks()),
        cfg: Config::default(),
        providers_dir: None,
        cli_path: None,
        home: rust.root().to_path_buf(),
    };
    let (mut o, mut e) = (Vec::new(), Vec::new());
    prune_isolated_worktrees(&ctx, &mut o, &mut e);
    let b = (
        m(&bash, &text(&out.stdout)),
        m(&bash, &text(&out.stderr)),
        out.status.code().unwrap_or(-1),
    );
    let r = (m(&rust, &text(&o)), m(&rust, &text(&e)), 0);
    assert!(
        !b.0.is_empty() && !b.1.is_empty(),
        "the case proves something: {b:?}"
    );
    assert_eq!(b, r);
    assert_eq!(pruned_state(&bash), pruned_state(&rust));
    let _ = std::io::stderr().flush();
}

/// `ai-task --prune-worktrees` == `prune_command`: stdout, stderr, status
/// and the worktrees left, once with work to do and once with none.
#[test]
fn prune_command_matches_bash() {
    bashref_test!();
    let (bash, rust) = (Fixture::new(), Fixture::new());
    bash.config("");
    prune_tree(&bash);
    prune_tree(&rust);
    let ctx = Ctx {
        tree: Tree::new(rust.tasks()),
        cfg: Config::default(),
        providers_dir: None,
        cli_path: None,
        home: rust.root().to_path_buf(),
    };
    let mut seen = Vec::new();
    for round in 0..2 {
        let b = bash.bash(&["--prune-worktrees"], &support::launcher::GIT_ENV);
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let code = prune_command(&ctx, &mut o, &mut e);
        let b = (m(&bash, &b.stdout), m(&bash, &b.stderr), b.status);
        let r = (m(&rust, &text(&o)), m(&rust, &text(&e)), i32::from(code));
        assert_eq!(b, r, "round {round}");
        assert_eq!(pruned_state(&bash), pruned_state(&rust), "round {round}");
        assert_eq!(bash.snapshot(), rust.snapshot(), "round {round}");
        seen.push(b.0);
    }
    assert!(seen[0].contains("ai-task: pruned worktree "), "{seen:?}");
    assert_eq!(seen[1], "No finished worktree to prune.\n");
}
