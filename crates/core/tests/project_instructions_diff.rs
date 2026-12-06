//! `project_instructions` == bash `lib.sh`: stdout bytes and stderr.
#[macro_use]
mod support;

use ai_core::project::project_instructions;
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::path::Path;
use support::bashref::call;

/// `(project, project file body)`.
const PROJECTS: [(&str, &str); 19] = [
    ("inst", "# p\n## Instructions\ndocs/AGENTS.md\n"),
    ("claude-only", "# p\n## CLAUDE.md\n~/notes/claude.md\n"),
    (
        "both",
        "# p\n## CLAUDE.md\nnotes.md\n## Instructions\nABS\n",
    ),
    (
        "backticks",
        "# p\n## Instructions\n\n  `docs/AGENTS.md`  \n",
    ),
    (
        "backtick-inner-space",
        "## Instructions\n` docs/AGENTS.md `\n",
    ),
    ("lone-backtick", "## Instructions\n`\n"),
    ("tilde", "## Instructions\n~/notes/claude.md\n"),
    ("bare-tilde", "## Instructions\n~\n"),
    ("relative", "## Instructions\nnotes.md\n"),
    ("missing", "## Instructions\nnot-there.md\n"),
    ("dir-target", "## Instructions\ndocs\n"),
    ("double-newline", "## Instructions\ntwo.md\n"),
    ("empty-target", "## Instructions\nempty.md\n"),
    (
        "blank-instructions",
        "## Instructions\n   \n## CLAUDE.md\nnotes.md\n",
    ),
    (
        "empty-instructions",
        "## Instructions\n## CLAUDE.md\nnotes.md\n",
    ),
    ("heading-case-colon", "## instructions:\nnotes.md\n"),
    ("crlf", "# p\r\n## Instructions\r\n notes.md \r\n"),
    (
        "first-word-line",
        "## Instructions\n\t \nnotes.md and more\nignored.md\n",
    ),
    ("none", "# p\n## Working Directory\n/tmp\n"),
];

fn setup(root: &Path, home: &Path) {
    let projects = root.join("projects");
    std::fs::create_dir_all(projects.join("docs")).unwrap();
    std::fs::create_dir_all(home.join("notes")).unwrap();
    let abs = projects.join("docs/AGENTS.md");
    std::fs::write(&abs, "agents rules\n").unwrap();
    std::fs::write(home.join("notes/claude.md"), "home notes").unwrap();
    std::fs::write(projects.join("notes.md"), "local notes\n").unwrap();
    std::fs::write(projects.join("two.md"), "a\n\nb\n\n").unwrap();
    std::fs::write(projects.join("empty.md"), "").unwrap();
    for (name, body) in PROJECTS {
        let body = body.replace("ABS", abs.to_str().unwrap());
        std::fs::write(projects.join(format!("{name}.md")), body).unwrap();
    }
}

#[test]
fn project_instructions_match_bash() {
    bashref_test!();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("tasks");
    let home = tmp.path().join("home");
    setup(&root, &home);
    let tree = Tree::new(&root);
    let mut names: Vec<&str> = PROJECTS.iter().map(|(n, _)| *n).collect();
    names.extend(["", "no-such-project", "../tasks/projects/inst"]);
    let (mut blocks, mut warnings) = (0, 0);
    for name in names {
        let out = call(
            "project_instructions",
            &[name],
            &[
                ("TASKS_DIR", root.to_str().unwrap()),
                ("HOME", home.to_str().unwrap()),
            ],
        );
        assert_eq!(out.status, 0, "{name}");
        let mut err = Vec::new();
        let rust = project_instructions(&tree, name, &home, &mut err);
        assert_eq!(rust, out.stdout, "{name} stdout");
        assert_eq!(String::from_utf8(err).unwrap(), out.stderr, "{name} stderr");
        blocks += usize::from(!out.stdout.is_empty());
        warnings += usize::from(!out.stderr.is_empty());
    }
    // Not vacuous: most cases print a block, the unreadable ones warn.
    assert!(blocks >= 14, "{blocks} blocks");
    // Unreadable: missing, dir-target, bare-tilde, lone-backtick,
    // backtick-inner-space, first-word-line.
    assert_eq!(warnings, 6, "unreadable-file warnings");
}
