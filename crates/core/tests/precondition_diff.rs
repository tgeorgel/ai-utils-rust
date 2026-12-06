//! `precondition_check` == bash `precondition_check`.
#[macro_use]
mod support;

use ai_core::precondition::precondition_check;
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::fs;
use support::bashref::call;

#[test]
fn check_matches_bash() {
    bashref_test!();
    let d = tempfile::tempdir().unwrap();
    let tree = Tree::new(d.path());
    let home = d.path().join("home");
    let work = d.path().join("work");
    for p in [&home, &work, &tree.inbox(), &tree.projects()] {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(
        tree.projects().join("proj.md"),
        format!("## Working Directory\n{}\n", work.display()),
    )
    .unwrap();
    std::os::unix::fs::symlink(&work, d.path().join("link")).unwrap();
    fs::write(
        tree.projects().join("linked.md"),
        format!("## Working Directory\n{}/link\n", d.path().display()),
    )
    .unwrap();
    let cases = [
        (
            "symlink",
            "## Project\nlinked\n\n## Precondition\npwd; false\n",
        ),
        ("pass", "## Precondition\ntrue\n# c\n\ntest 1 = 1\n"),
        ("fail", "## Precondition\necho hi\nfalse\n"),
        ("multi", "## Precondition\necho a; echo b >&2; exit 7\n"),
        ("timeout", "## Precondition\nsleep 10\n"),
        ("comment", "## Precondition\n# only\n\n"),
        ("absent", "# t\n\n## Other\nfalse\n"),
        (
            "project",
            "## Project\nproj\n\n## Precondition\npwd; false\n",
        ),
        (
            "no-home-proj",
            "## Project\nnope\n\n## Precondition\npwd; false\n",
        ),
    ];
    for (name, body) in cases {
        let f = tree.inbox().join(format!("{name}.md"));
        fs::write(&f, body).unwrap();
        let b = call(
            "precondition_check",
            &[f.to_str().unwrap(), "1"],
            &[
                ("TASKS_DIR", d.path().to_str().unwrap()),
                ("HOME", home.to_str().unwrap()),
            ],
        );
        let (stdout, status) = match precondition_check(&tree, &f, 1, &home) {
            Ok(()) => (String::new(), 0),
            Err(e) => (format!("{e}\n"), 1),
        };
        assert_eq!((stdout, status), (b.stdout, b.status), "{name}");
    }
}
