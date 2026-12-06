//! Worktree queries == bash `lib.sh` on real repos.
#[macro_use]
mod support;

use ai_core::worktree::*;
use std::fs;
use support::bashref::call;
use support::gitrepo::*;

#[test]
fn slug_matches_bash() {
    bashref_test!();
    for n in [
        "2026-10-29_step-2.md",
        ".hidden",
        "a..b",
        "x.lock",
        "///",
        "",
        "we ird!name",
        "..",
        "a@{b",
        "2026-09-12_08-15_x.md",
    ] {
        let out = call("worktree_slug", &[n], &[]);
        let r = worktree_slug(n);
        assert_eq!(r.is_none(), out.status != 0, "{n:?} status");
        assert_eq!(
            r.unwrap_or_default(),
            out.stdout.trim_end_matches('\n'),
            "{n:?}"
        );
    }
}

#[test]
fn key_and_blocker_match_bash() {
    bashref_test!();
    let f = fixture("worktree");
    let home = f.home.to_str().unwrap().to_owned();
    let tasks = f.tree.root.to_str().unwrap().to_owned();
    let env = [("TASKS_DIR", tasks.as_str()), ("HOME", home.as_str())];
    let brief = "# t\n\n## Project\niso\n\n## Brief\n`~/b/2026-09-12_08-15_big.md`\n";
    let tasks_: Vec<_> = [
        ("2026-10-29_one.md", brief),
        ("2026-10-29_nobrief.md", "# t\n\n## Project\niso\n"),
        (
            "2026-10-29_dotted.md",
            "# t\n\n## Project\niso\n\n## Brief\n..\n",
        ),
    ]
    .iter()
    .map(|(n, b)| task(&f, n, b))
    .collect();

    let check = |label: &str| {
        for t in &tasks_ {
            let p = t.to_str().unwrap();
            let c = fs::read_to_string(t).unwrap();
            let out = call("worktree_key", &[p], &env);
            let r = worktree_key(t, &c);
            assert_eq!(r.is_none(), out.status != 0, "{label} key status {p}");
            assert_eq!(
                r.unwrap_or_default(),
                out.stdout.trim_end_matches('\n'),
                "{label} key {p}"
            );
            let out = call("worktree_blocker", &[p], &env);
            let r = worktree_blocker(&f.tree, t, &f.home);
            assert_eq!(r.is_none(), out.status != 0, "{label} blocker status {p}");
            assert_eq!(
                r.unwrap_or_default(),
                out.stdout.trim_end_matches('\n'),
                "{label} blocker {p}"
            );
        }
    };
    check("unregistered");
    let wt = add_worktree(&f, "08-15_big");
    let gitdir = worktree_gitdir(&wt).unwrap();
    fs::write(gitdir.join("ai-owner"), "other-task\n").unwrap();
    check("owned clean");
    fs::write(wt.join("new.txt"), "x").unwrap();
    check("owned dirty");
    fs::write(gitdir.join("ai-setup-paths"), "new.txt\n").unwrap();
    check("setup path");
    fs::write(gitdir.join("ai-setup-paths"), "").unwrap();
    fs::write(gitdir.join("ai-owner"), "one\n").unwrap();
    check("own owner");

    for p in [&wt, &f.top] {
        let a = call("worktree_gitdir", &[p.to_str().unwrap()], &env);
        let r = worktree_gitdir(p);
        assert_eq!(
            r.unwrap().to_str().unwrap(),
            a.stdout.trim_end_matches('\n')
        );
    }
}
