//! Project readers == bash `lib.sh`, over the fixture tree.
#[macro_use]
mod support;

use ai_core::project::*;
use ai_core::tree::Tree;
use std::path::Path;
use support::bashref::call;

const NAMES: [&str; 14] = [
    "demo-proj",
    "demoproj",
    "DemoProj",
    "DEMO-PROJECT",
    "other-alias",
    "plain-alias",
    "hidden-alias",
    "totally-unknown",
    "../etc/x",
    "a b!",
    "///",
    "",
    "crlf-alias",
    "demo-proj.md",
];
const PROJECTS: [&str; 11] = [
    "demo-proj",
    "other",
    "bad-iso",
    "iso-backticks",
    "nowd",
    "wd-tilde",
    "wd-spaces",
    "rel-edge",
    "crlf",
    "missing",
    "",
];

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tree")
}

fn bash(func: &str, arg: &str) -> support::bashref::BashOut {
    let r = root();
    call(
        func,
        &[arg],
        &[("TASKS_DIR", r.to_str().unwrap()), ("HOME", "/home/u")],
    )
}

#[test]
fn canonical_project_matches_bash() {
    bashref_test!();
    let t = Tree::new(root());
    for n in NAMES {
        let out = bash("canonical_project", n);
        let rust = canonical_project(&t, n);
        assert_eq!(rust.is_none(), out.status == 1, "{n:?} status");
        assert_eq!(
            rust.unwrap_or_default(),
            out.stdout.trim_end_matches('\n'),
            "{n:?}"
        );
    }
}

#[test]
fn project_readers_match_bash() {
    bashref_test!();
    let t = Tree::new(root());
    for p in PROJECTS {
        let out = bash("project_working_dir", p);
        let rust = project_working_dir_with_home(&t, p, Path::new("/home/u"));
        assert_eq!(rust.is_none(), out.status == 1, "{p:?} working dir status");
        let rust = rust
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default();
        assert_eq!(rust, out.stdout.trim_end_matches('\n'), "{p:?} working dir");

        let out = bash("project_relationship_targets", p);
        let rust: String = project_relationship_targets(&t, p)
            .iter()
            .map(|(v, a)| format!("{v}\t{a}\n"))
            .collect();
        assert_eq!(rust, out.stdout, "{p:?} relationships");

        let out = bash("project_isolation", p);
        match project_isolation(&t, p) {
            Ok(i) => {
                assert_eq!(out.status, 0, "{p:?} isolation status");
                assert_eq!(
                    i.as_str(),
                    out.stdout.trim_end_matches('\n'),
                    "{p:?} isolation"
                );
            }
            Err(e) => {
                assert_eq!(out.status, 1, "{p:?} isolation status");
                assert_eq!(out.stdout, "", "{p:?} isolation");
                assert_eq!(
                    e.to_string(),
                    out.stderr.trim_end_matches('\n'),
                    "{p:?} isolation message"
                );
            }
        }
    }
}
