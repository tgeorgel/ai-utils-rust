use ai_core::project::*;
use ai_core::tree::Tree;
use std::path::{Path, PathBuf};

const HOME: &str = "/home/u";

fn tree() -> Tree {
    Tree::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tree"))
}

#[test]
fn canonical_cases() {
    let t = tree();
    let c = |s: &str| canonical_project(&t, s);
    assert_eq!(c("demo-proj").as_deref(), Some("demo-proj"));
    assert_eq!(c("demoproj").as_deref(), Some("demo-proj"));
    assert_eq!(c("DemoProj").as_deref(), Some("demo-proj"));
    assert_eq!(c("DEMO-PROJECT").as_deref(), Some("demo-proj"));
    assert_eq!(c("other-alias").as_deref(), Some("other"));
    assert_eq!(
        c("plain-alias").as_deref(),
        Some("other"),
        "a non-bullet line still counts"
    );
    assert_eq!(
        c("hidden-alias").as_deref(),
        Some("hidden-alias"),
        "dotfiles are not globbed"
    );
    assert_eq!(c("totally-unknown").as_deref(), Some("totally-unknown"));
    assert_eq!(c("../etc/x").as_deref(), Some("x"));
    assert_eq!(c("a b!").as_deref(), Some("ab"));
    assert_eq!(c("///").as_deref(), Some("_unnamed"));
    assert_eq!(c("@@@").as_deref(), Some("_unnamed"));
    assert_eq!(c(""), None);
}

#[test]
fn canonical_missing_projects_dir_passes_through() {
    let dir = tempfile::tempdir().unwrap();
    let t = Tree::new(dir.path().join("absent"));
    assert_eq!(canonical_project(&t, "Demo/Proj!").as_deref(), Some("Proj"));
    assert!(!dir.path().join("absent").exists());
}

#[test]
fn working_dir_tilde_and_backticks() {
    let t = tree();
    let h = Path::new(HOME);
    assert_eq!(
        project_working_dir_with_home(&t, "demo-proj", h),
        Some(PathBuf::from("/home/u/Projects/demo/"))
    );
    assert_eq!(
        project_working_dir_with_home(&t, "wd-tilde", h),
        Some(PathBuf::from("/home/u"))
    );
    assert_eq!(
        project_working_dir_with_home(&t, "wd-spaces", h),
        Some(PathBuf::from("/srv/withspace/app")),
        "every whitespace character is removed"
    );
    assert_eq!(
        project_working_dir_with_home(&t, "crlf", h),
        Some(PathBuf::from("/srv/crlf"))
    );
    assert_eq!(
        project_working_dir_with_home(&t, "nowd", h),
        None,
        "stops at the next heading"
    );
    assert_eq!(project_working_dir_with_home(&t, "missing", h), None);
}

#[test]
fn relationships_both_arrows() {
    let t = tree();
    let pairs = |v: Vec<(String, String)>| v;
    assert_eq!(
        pairs(project_relationship_targets(&t, "demo-proj")),
        vec![
            ("mirror".to_owned(), "demo-mobile".to_owned()),
            ("content".to_owned(), "demo-site".to_owned()),
        ]
    );
    assert_eq!(
        project_relationship_targets(&t, "rel-edge"),
        vec![
            ("a-".to_owned(), "b".to_owned()),
            ("host".to_owned(), "demo-site".to_owned()),
            ("tab".to_owned(), "t.x".to_owned()),
        ]
    );
    assert!(project_relationship_targets(&t, "missing").is_empty());
    assert!(project_relationship_targets(&t, "").is_empty());
    assert_eq!(
        project_relationship_targets(&t, "../projects/crlf").len(),
        1
    );
}

#[test]
fn isolation_values() {
    let t = tree();
    assert_eq!(project_isolation(&t, "demo-proj"), Ok(Isolation::Shared));
    assert_eq!(project_isolation(&t, "other"), Ok(Isolation::Worktree));
    assert_eq!(
        project_isolation(&t, "iso-backticks"),
        Ok(Isolation::Worktree)
    );
    assert_eq!(project_isolation(&t, "crlf"), Ok(Isolation::Shared));
    assert_eq!(project_isolation(&t, "missing"), Ok(Isolation::Shared));
    assert_eq!(project_isolation(&t, ""), Ok(Isolation::Shared));
}

#[test]
fn isolation_unknown_is_error() {
    let err = project_isolation(&tree(), "bad-iso").unwrap_err();
    assert_eq!(
        err.to_string(),
        "project 'bad-iso': unrecognised ## Isolation 'sometimes' (expected worktree or shared)"
    );
}

fn instructions_tree(body: &str) -> (tempfile::TempDir, Tree) {
    let tmp = tempfile::tempdir().unwrap();
    let projects = tmp.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(projects.join("p.md"), body).unwrap();
    std::fs::write(projects.join("notes.md"), "a\n\nb\n\n").unwrap();
    let t = Tree::new(tmp.path());
    (tmp, t)
}

#[test]
fn project_instructions_block() {
    let (tmp, t) = instructions_tree("## Instructions\n `notes.md` \n");
    let mut err = Vec::new();
    let out = project_instructions(&t, "p", Path::new(HOME), &mut err);
    let src = tmp.path().join("projects/notes.md");
    assert_eq!(
        out,
        format!(
            "\n--- BEGIN PROJECT INSTRUCTIONS ---\nSource: {}\n\na\n\nb\n\n--- END PROJECT INSTRUCTIONS ---\n",
            src.display()
        )
    );
    assert!(err.is_empty());
}

#[test]
fn project_instructions_unreadable_file_warns() {
    let (_tmp, t) = instructions_tree("## Instructions\n~/gone.md\n");
    let mut err = Vec::new();
    let out = project_instructions(&t, "p", Path::new(HOME), &mut err);
    assert!(out.contains("Source: /home/u/gone.md\n"), "{out}");
    assert!(out.contains("could not be read"), "{out}");
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "Project instructions unavailable: /home/u/gone.md\n"
    );
}

/// bash quirk: an `## Instructions` section holding only blanks is not
/// empty to `[ -n "$raw" ]`, so the legacy heading is never read and
/// nothing is printed.
#[test]
fn blank_instructions_mask_the_legacy_heading() {
    let (_tmp, t) = instructions_tree("## Instructions\n   \n## CLAUDE.md\nnotes.md\n");
    let mut err = Vec::new();
    assert_eq!(project_instructions(&t, "p", Path::new(HOME), &mut err), "");
    let (_tmp, t) = instructions_tree("## Instructions\n\n## CLAUDE.md\nnotes.md\n");
    assert!(project_instructions(&t, "p", Path::new(HOME), &mut err).contains("Source: "));
}
