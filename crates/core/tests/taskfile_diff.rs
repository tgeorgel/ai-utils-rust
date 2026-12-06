//! Every task fixture × every reader: Rust output == bash `lib.sh` output.
#[macro_use]
mod support;

use ai_core::taskfile::*;
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};
use support::bashref::call;

const FIELDS: [&str; 10] = [
    "Base Branch",
    "Runner",
    "Model",
    "Project",
    "Kind",
    "Schedule",
    "Agent",
    "Permission",
    "Base",
    "Branch",
];
const SECTIONS: [&str; 4] = [
    "Aliases",
    "Relationships",
    "Precondition",
    "Acceptance Criteria",
];

fn fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tasks");
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    v.sort();
    assert!(v.len() >= 20, "fixtures missing");
    v
}

/// What `$(...)` keeps of a bash function's stdout.
fn captured(func: &str, args: &[&str], env: &[(&str, &str)]) -> (String, i32) {
    let out = call(func, args, env);
    (out.stdout.trim_end_matches('\n').to_owned(), out.status)
}

#[test]
fn all_fixtures_match_bash() {
    bashref_test!();
    for f in fixtures() {
        let path = f.to_str().unwrap();
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let ctx = |r: &str| format!("{name} / {r}");

        let (out, st) = captured("runner_from_task", &[path], &[("default_runner", "claude")]);
        let rust = runner_from_task_file(&f, Some("claude"));
        assert_eq!(rust.is_none(), st == 1, "{}", ctx("runner status"));
        assert_eq!(rust.unwrap_or_default(), out, "{}", ctx("runner_from_task"));

        let (out, _) = captured("model_from_task", &[path], &[]);
        assert_eq!(model_from_task_file(&f), out, "{}", ctx("model_from_task"));

        let (out, _) = captured("project_from_task", &[path], &[]);
        assert_eq!(
            project_from_task_file(&f),
            out,
            "{}",
            ctx("project_from_task")
        );

        let (out, _) = captured("depends_on_from_task", &[path], &[]);
        assert_eq!(
            depends_on_from_task_file(&f).unwrap_or_default(),
            out,
            "{}",
            ctx("depends_on")
        );

        let (out, _) = captured("retries_from_task", &[path], &[]);
        let rust = retries_from_task_file(&f)
            .map(|n| n.to_string())
            .unwrap_or_default();
        assert_eq!(rust, out, "{}", ctx("retries_from_task"));

        for fld in FIELDS {
            let (out, _) = captured("field_from_task", &[fld, path], &[]);
            assert_eq!(field_file(&f, fld), out, "{}", ctx(&format!("field {fld}")));
        }
        for sec in SECTIONS {
            let out = call("section_from_task", &[sec, path], &[]).stdout;
            assert_eq!(
                section_file(&f, sec),
                out,
                "{}",
                ctx(&format!("section {sec}"))
            );
        }

        let (out, _) = captured("task_slug_from_name", &[path], &[]);
        assert_eq!(
            task_slug_from_name(path),
            out,
            "{}",
            ctx("task_slug_from_name")
        );
    }
}

#[test]
fn set_retries_matches_bash() {
    bashref_test!();
    let tmp = tempfile::tempdir().unwrap();
    for f in fixtures() {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let ours = tmp.path().join(format!("rust-{name}"));
        let theirs = tmp.path().join(format!("bash-{name}"));
        std::fs::copy(&f, &ours).unwrap();
        std::fs::copy(&f, &theirs).unwrap();
        set_retries(&ours, 2).unwrap();
        let out = call("set_retries", &[theirs.to_str().unwrap(), "2"], &[]);
        assert_eq!(out.status, 0, "{name}: {}", out.stderr);
        assert_eq!(
            std::fs::read(&ours).unwrap(),
            std::fs::read(&theirs).unwrap(),
            "{name}"
        );
    }
}

#[test]
fn task_slug_names_match_bash() {
    bashref_test!();
    for n in [
        "2026-08-13_c1-ch01.md",
        "c1.md",
        "/x/y/2026-01-02_z.md",
        "dir/",
        ".md",
        "a.md.md",
        "2026-1-02_x.md",
    ] {
        let (out, _) = captured("task_slug_from_name", &[n], &[]);
        assert_eq!(task_slug_from_name(n), out, "{n}");
    }
}
