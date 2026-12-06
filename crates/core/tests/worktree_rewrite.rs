//! `rewrite_workdir_paths`, `realpath_m` and `commit_message_from_report`:
//! the `test_worktree.sh` cases 9 and 10, and the properties the Review Focus
//! pins (symlinked temp directory, idempotence, final newline).
#[macro_use]
mod support;

use ai_core::worktree::*;
use pretty_assertions::assert_eq;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use support::launcher::Fixture;

/// `(canonical home, $HOME/Projects/demo, its worktree alpha)`.
fn layout(fx: &Fixture) -> (PathBuf, PathBuf, PathBuf) {
    let home = fs::canonicalize(fx.root()).unwrap();
    let repo = home.join("Projects/demo");
    fs::create_dir_all(repo.join("sub")).unwrap();
    let w = repo.join(".ai-worktrees/alpha");
    (home, repo, w)
}

fn rw(input: &str, workdir: &str, wt: &Path, container: &str, home: &Path) -> (String, String) {
    let mut err = Vec::new();
    let out = rewrite_workdir_paths(
        input.as_bytes(),
        Path::new(workdir),
        wt,
        container,
        home,
        &mut err,
    );
    (
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

#[test]
fn case_9_rewrite() {
    let fx = Fixture::new();
    let (home, repo, w) = layout(&fx);
    let (r, ws) = (repo.display().to_string(), w.display().to_string());
    let wd = format!("{r}/");
    let one = |line: &str, container: &str| rw(&format!("{line}\n"), &wd, &w, container, &home).0;
    let is = |line: &str, want: String| assert_eq!(one(line, ""), format!("{want}\n"), "{line}");
    is(
        "grep x ~/Projects/demo/app/A.php",
        format!("grep x {ws}/app/A.php"),
    );
    is(&format!("cat {r}/file.txt"), format!("cat {ws}/file.txt"));
    is("cd $HOME/Projects/demo && ls", format!("cd {ws} && ls"));
    is("cd ${HOME}/Projects/demo", format!("cd {ws}"));
    is(
        "`git -C ~/Projects/demo diff`",
        format!("`git -C {ws} diff`"),
    );
    is(
        "ls ~/Projects/demo-old/x",
        "ls ~/Projects/demo-old/x".into(),
    );
    is(&format!("ls {ws}/x"), format!("ls {ws}/x"));
    is(
        "a ~/Projects/demo b ~/Projects/demo/c",
        format!("a {ws} b {ws}/c"),
    );
    assert_eq!(
        one(
            r#"docker exec w bash -c "cd /var/www/demo && pest""#,
            "/var/www/demo"
        ),
        "docker exec w bash -c \"cd /var/www/demo/.ai-worktrees/alpha && pest\"\n"
    );
    assert_eq!(
        one("cd /srv/var/www/demo", "/var/www/demo"),
        "cd /srv/var/www/demo\n"
    );
    is("nothing to see", "nothing to see".into());
}

#[test]
fn case_10_subdirectory_container() {
    let fx = Fixture::new();
    let (home, repo, _) = layout(&fx);
    let wts = repo.join(".ai-worktrees/delta/sub");
    let wd = repo.join("sub").display().to_string();
    let (out, err) = rw("cd /var/www/demo\n", &wd, &wts, "/var/www/demo", &home);
    assert_eq!(out, "cd /var/www/demo\n");
    assert_eq!(
        err,
        format!("## Container Path ignored: {wd} is not the repository top\n")
    );
}

#[test]
fn rewrite_realpath_symlinked_tmp() {
    // The fixture root as given (on macOS `/var/...`, itself behind the
    // `/var` symlink), reached once more through a symlink of our own, so
    // the real path differs from the working directory on every platform.
    let fx = Fixture::new();
    let (_, repo, w) = layout(&fx);
    let link = fx.root().join("link");
    symlink(fx.root().join("Projects"), &link).unwrap();
    let wd = link.join("demo");
    assert_eq!(realpath_m(&wd), repo);
    assert_eq!(realpath_m(&wd.join("missing/../x/./y/")), repo.join("x/y"));
    let input = format!("cd {}\ncat {}/file.txt\n", wd.display(), repo.display());
    let (out, _) = rw(&input, &wd.display().to_string(), &w, "", fx.root());
    let ws = w.display();
    assert_eq!(out, format!("cd {ws}\ncat {ws}/file.txt\n"));
}

#[test]
fn realpath_m_cases() {
    let fx = Fixture::new();
    let root = fs::canonicalize(fx.root()).unwrap();
    assert_eq!(realpath_m(Path::new("/")), PathBuf::from("/"));
    assert_eq!(realpath_m(Path::new("//a//b/")), PathBuf::from("/a/b"));
    assert_eq!(realpath_m(Path::new("/a/../../b")), PathBuf::from("/b"));
    assert_eq!(realpath_m(Path::new("")), PathBuf::new());
    // A loop is not an error (gnulib CAN_MISSING): from the 21st symlink
    // on, a (symlink, rest) pair met again is kept as written. Expected
    // values are GNU coreutils 9.7's.
    symlink(root.join("l2"), root.join("l1")).unwrap();
    symlink(root.join("l1"), root.join("l2")).unwrap();
    assert_eq!(realpath_m(&root.join("l1/x")), root.join("l1/x"));
    assert_eq!(realpath_m(&root.join("l2/x")), root.join("l2/x"));
    symlink("self", root.join("self")).unwrap();
    assert_eq!(realpath_m(&root.join("self/y")), root.join("self/y"));
    assert_eq!(realpath_m(&root.join("self/../m")), root.join("m"));
    for (a, b) in [("a1", "a3"), ("a2", "a1"), ("a3", "a2")] {
        symlink(b, root.join(a)).unwrap();
    }
    assert_eq!(realpath_m(&root.join("a1/z")), root.join("a2/z"));
    assert_eq!(realpath_m(&root.join("a3")), root.join("a1"));
    for i in 1..=7 {
        symlink(format!("c{}", i % 7 + 1), root.join(format!("c{i}"))).unwrap();
    }
    assert_eq!(realpath_m(&root.join("c1/z")), root.join("c7/z"));
    // A dangling symlink is followed; `..` applies to the resolved path.
    symlink("gone/deeper", root.join("dangling")).unwrap();
    assert_eq!(realpath_m(&root.join("dangling/../z")), root.join("gone/z"));
    // A file followed by more components is kept as written.
    fs::write(root.join("f"), "").unwrap();
    assert_eq!(realpath_m(&root.join("f/x")), root.join("f/x"));
}

#[test]
fn rewrite_idempotent() {
    let fx = Fixture::new();
    let (home, repo, w) = layout(&fx);
    let r = repo.display();
    let input = format!(
        "cd ~/Projects/demo\ncat {r}/a {r}-old/b $HOME/Projects/demo/c\ndocker exec x \"cd /srv/app\"\nls {r}/.ai-worktrees/alpha/x\n"
    );
    let wd = format!("{r}/");
    let (once, _) = rw(&input, &wd, &w, "/srv/app", &home);
    let (twice, _) = rw(&once, &wd, &w, "/srv/app", &home);
    assert_ne!(once, input);
    assert_eq!(twice, once);
}

#[test]
fn rewrite_adds_final_newline() {
    let fx = Fixture::new();
    let (home, repo, w) = layout(&fx);
    let wd = repo.display().to_string();
    assert_eq!(rw("", &wd, &w, "", &home).0, "");
    assert_eq!(rw("\n", &wd, &w, "", &home).0, "\n");
    assert_eq!(rw("a\nb", &wd, &w, "", &home).0, "a\nb\n");
    assert_eq!(
        rw("cd ~/Projects/demo", &wd, &w, "", &home).0,
        format!("cd {}\n", w.display())
    );
}

fn msg(report: &str) -> String {
    String::from_utf8(commit_message_from_report(report.as_bytes())).unwrap()
}

#[test]
fn commit_message_cases() {
    // The section up to the next `## `.
    assert_eq!(
        msg("# R\n## Suggested Commit Message\n\nfix: a\n\nbody\n\n## Next\nx\n"),
        "fix: a\n\nbody\n"
    );
    // Up to a `---` rule; fences dropped; surrounding blank lines dropped.
    assert_eq!(
        msg("## Suggested Commit Message\n```text\n  \nfeat: b\n```\n\n---\nafter\n"),
        "feat: b\n"
    );
    // `### x` and `----` do not end it; `~~~` fences are dropped.
    assert_eq!(
        msg("## Suggested Commit Message\n~~~\nc\n### x\n----\n~~~"),
        "c\n### x\n----\n"
    );
    // No section: nothing.
    assert_eq!(msg("## Summary\nok\n"), "");
    assert_eq!(msg(""), "");
    // CRLF: `---\r` is a rule, `\r` lines are blank.
    assert_eq!(
        msg("## Suggested Commit Message\r\n\r\nd\r\n\r\n---\r\ne\r\n"),
        "d\r\n"
    );
    // A repeated heading is skipped, not a terminator.
    assert_eq!(
        msg("## Suggested Commit Messages\na\n## Suggested Commit Message\nb\n"),
        "a\nb\n"
    );
}
