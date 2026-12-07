//! `brief::decompose::decompose` == bash `ai-brief --run`.
//!
//! Each case builds twin fixtures from one setup (`tasks/inbox` removed).
//! bash runs `--run` on one, `decompose` on the other at the instant of the
//! bash `date` shim. stdout, stderr, the exit status, the notifications,
//! the stub's calls (prompt, model, workdir, timeout, runner, env), every
//! file under `tasks/` (the `.raw` file included, `<TS>` masked) and every
//! directory must be equal. The slug of a cycle line is masked in both
//! (bash walks hash order).
//!
//! Provider stderr: the shell provider's functions write to the process
//! stderr, not to `err`. A case where bash's stderr equals `err` shows the
//! stub printed nothing there.
#[macro_use]
mod support;

use ai_core::brief::decompose::{BriefFailure, DecomposeOutcome};
use pretty_assertions::assert_eq;
use support::briefrun::{
    BAD, BRIEF, Case, NAME, Side, assert_inbox_absent, assert_rejected, bash_side, bash_side_env,
    case, draft, draft_named, ok, raw, rust_side, setup,
};

fn sides(c: &Case) -> (Side, Side, DecomposeOutcome) {
    let (bx, _, bpath) = setup(c);
    let bash = bash_side(&bx, &bpath, c.runner_flag);
    let (rx, cfg, rpath) = setup(c);
    let (rust, outcome) = rust_side(&rx, &cfg, &rpath, c.runner_flag);
    (bash, rust, outcome)
}

/// Runs both sides; asserts they agree on everything and that `inbox/`
/// never exists.
fn compare(name: &str, c: &Case) -> (Side, DecomposeOutcome) {
    let (bash, rust, outcome) = sides(c);
    assert_eq!(rust, bash, "{name}");
    assert_inbox_absent(&rust);
    (rust, outcome)
}

fn published(tasks: usize, warned: usize, stripped: bool) -> DecomposeOutcome {
    DecomposeOutcome::Published {
        tasks,
        warned,
        stripped,
    }
}

fn failed(f: BriefFailure) -> DecomposeOutcome {
    DecomposeOutcome::Failed(f)
}

/// A task block with a `## Depends-on` (empty `dep`: none).
fn task(name: &str, dep: &str) -> String {
    let dep = if dep.is_empty() {
        String::new()
    } else {
        format!("## Depends-on\n{dep}\n")
    };
    format!(
        "===TASK_FILE_BEGIN: {name}===\n# {name}\n\n## Project\ndemo\n\n{dep}## Tasks\n1. Do it.\n\n## Acceptance Criteria\n- `test -f out.txt` succeeds\n===TASK_FILE_END===\n"
    )
}

#[test]
fn run_matches_bash() {
    bashref_test!();
    let good = || draft("- `test -f report.md` succeeds");

    // The eight cases of test_brief_criteria.py.
    let (s, o) = compare("valid_draft_uses_one_call", &case(vec![ok(good())]));
    assert_eq!(o, published(1, 0, false));
    assert_eq!(s.calls.len(), 1);
    assert!(s.tree.contains_key("briefs/done/example.md"));

    let (s, o) = compare(
        "repair_publishes_only_corrected_tasks",
        &case(vec![
            ok(draft(BAD)),
            ok(draft(
                "- Record matching execution-time fingerprints for config",
            )),
        ]),
    );
    assert_eq!(o, published(1, 0, false));
    assert_eq!(s.calls.len(), 2);
    assert!(
        s.stdout
            .contains("Acceptance criteria repair passed validation.\n")
    );

    let rejected: Vec<(&str, Case)> = vec![
        (
            "failed_validation_restores_brief",
            case(vec![ok(draft(BAD)), ok(draft(BAD))]),
        ),
        (
            "empty_repair_is_rejected",
            case(vec![ok(draft(BAD)), ok(String::new())]),
        ),
        (
            "renamed_repair_is_rejected",
            case(vec![
                ok(draft(BAD)),
                ok(draft_named("- Report exists", "different.md")),
            ]),
        ),
        (
            "repair_timeout_does_not_publish",
            case(vec![
                ok(draft(BAD)),
                (124, Some("timed out"), draft("- Report exists")),
            ]),
        ),
        (
            "exhausted_budget_does_not_start_repair",
            Case {
                config: "default_runner=fake\nbrief_timeout_min=0\n",
                ..case(vec![ok(draft(BAD))])
            },
        ),
        (
            "repair_auth_sets_cooldown",
            case(vec![
                ok(draft(BAD)),
                (0, Some("STUB-AUTH-FAIL"), draft("- Report exists")),
            ]),
        ),
        // The validator finds nothing in the repair, but it renamed a task:
        // the prefix line keeps its trailing newline.
        (
            "renamed_clean_repair",
            case(vec![
                ok(draft(BAD)),
                ok(draft_named("- `test -f report.md` succeeds", "other.md")),
            ]),
        ),
        // A failed repair with `\r` in its text: the `## Repair output` is
        // the raw text, `\r` kept.
        (
            "failed_repair_keeps_cr",
            case(vec![
                ok(draft(BAD)),
                (3, None, draft("- Report exists").replace('\n', "\r\n")),
            ]),
        ),
    ];
    for (name, c) in &rejected {
        let (s, o) = compare(name, c);
        assert_rejected(&s);
        assert_eq!(o, failed(BriefFailure::CriteriaRejected), "{name}");
    }

    // The model chain reaches both calls (`big` → `stub-large`).
    let c = Case {
        brief: "## Project\ndemo\n## Model\nbig\n## Tasks\nWrite a report.\n",
        ..case(vec![ok(draft(BAD)), ok(draft(BAD))])
    };
    let (s, _) = compare("repair_model_alias", &c);
    assert_eq!(s.calls[0].args, ["stub-large", "", "60"]);
    assert_eq!(s.calls[1].args, ["stub-large", "", "60"]);

    // One task name emitted twice, with a criterion the lint warns on: the
    // manifest names it twice, so one file, stamped once (the second stamp
    // replaces the first), two warnings blocks, both counts at 2.
    let twice = draft_named("- `grep -c '^Q' out.txt` returns 3", NAME)
        .replace("## Project\ndemo\n", "## Project\ndemo\n\n")
        .repeat(2);
    let (s, o) = compare("repeated_name_linted", &case(vec![ok(twice)]));
    assert_eq!(o, published(2, 2, false));
    let file = &s.tree[&format!("backlog-for-review/{NAME}")];
    assert_eq!(file.matches("## Runner\nfake\n").count(), 1, "{file}");
    assert_eq!(file.matches("## Criteria Warnings\n").count(), 2, "{file}");
    assert!(s.stdout.contains("Wrote 2 task(s) to "));
    assert!(s.stdout.contains("All 2 task(s) stamped: ## Runner fake\n"));
    assert!(s.stdout.contains("Criteria lint: 2 task(s) carry"));
    assert_eq!(
        s.tree
            .keys()
            .filter(|k| k.starts_with("backlog-for-review/"))
            .count(),
        1
    );

    // A task named `../../inbox/x.md`: reduced to `x.md` in the review
    // queue; nothing under `inbox/`.
    let escape = draft_named("- `test -f report.md` succeeds", "../../inbox/x.md");
    let (s, o) = compare("traversal_name", &case(vec![ok(escape)]));
    assert_eq!(o, published(1, 0, false));
    assert!(s.tree.contains_key("backlog-for-review/x.md"), "{s:#?}");
    assert!(!s.tree.keys().any(|k| k.contains("inbox")), "{s:#?}");
    assert!(!s.dirs.iter().any(|d| d.contains("inbox")), "{s:#?}");
}

#[test]
fn run_failures_match_bash() {
    bashref_test!();

    // Auth on the first call: exit 0, cooldown set, brief restored, the
    // `.raw` holds the text and the stderr capture.
    let (s, o) = compare(
        "auth_first_call",
        &case(vec![(
            0,
            Some("STUB-AUTH-FAIL"),
            "partial\r\ntext\n".into(),
        )]),
    );
    assert_eq!(o, DecomposeOutcome::AuthDeferred);
    assert_eq!(s.status, 0);
    assert!(s.tree.contains_key(".auth-cooldown-fake"));
    assert!(s.tree.contains_key("briefs/example.md"));
    assert!(raw(&s).contains("_stderr:_"));

    // A 124 with no text; the stderr capture lands in the `.raw`.
    let (s, o) = compare(
        "timeout_no_text",
        &case(vec![(124, Some("killed by timeout"), String::new())]),
    );
    assert_eq!(o, failed(BriefFailure::Interrupted { status: 124 }));
    assert!(raw(&s).contains("killed by timeout"));
    let (_, o) = compare("exit_7_no_text", &case(vec![(7, None, String::new())]));
    assert_eq!(o, failed(BriefFailure::Interrupted { status: 7 }));

    // A non-zero status with text carries on and publishes.
    let (s, o) = compare(
        "nonzero_with_text",
        &case(vec![(3, None, draft("- `test -f report.md` succeeds"))]),
    );
    assert_eq!(o, published(1, 0, false));
    assert!(s.stdout.contains("Runner finished (exit 3)."));

    // Empty answer: stdout kept in the `.raw`.
    let (s, o) = compare(
        "empty_answer",
        &case(vec![(0, Some("a warning"), "\n\n".into())]),
    );
    assert_eq!(o, failed(BriefFailure::Empty));
    assert!(raw(&s).contains("_stdout:_"));

    // No usable block (a name that sanitises to nothing passes the
    // validator and is skipped by the extraction): stderr was deleted
    // before the `.raw` is written.
    let (s, o) = compare(
        "no_blocks",
        &case(vec![(
            0,
            Some("a warning"),
            draft_named("- `test -f out.txt` succeeds", "dir/"),
        )]),
    );
    assert_eq!(o, failed(BriefFailure::NoTaskFiles));
    assert!(!raw(&s).contains("_stderr:_"));

    // Prose with no block at all reads as malformed delimiters: repaired,
    // and rejected when the repair is prose too.
    let (_, o) = compare(
        "prose_answer",
        &case(vec![
            ok("Just prose.\n".into()),
            ok("Still prose.\n".into()),
        ]),
    );
    assert_eq!(o, failed(BriefFailure::CriteriaRejected));

    // A missing brief file; no runner; providers missing.
    let c = Case {
        path: Some("run/nope.md"),
        ..case(vec![])
    };
    let (_, o) = compare("missing_brief", &c);
    assert_eq!(o, DecomposeOutcome::NotFound);

    let c = Case {
        config: "brief_timeout_min=1\n",
        ..case(vec![])
    };
    let (s, o) = compare("no_runner", &c);
    assert_eq!(o, DecomposeOutcome::NoRunner);
    assert!(s.stderr.contains("<TREE>/app/config"), "{}", s.stderr);

    let c = Case {
        brief: "## Project\ndemo\n## Runner\nghost\n## Tasks\nWrite.\n",
        ..case(vec![ok(String::new())])
    };
    let (s, o) = compare("stamp_runner_without_provider", &c);
    assert_eq!(o, DecomposeOutcome::StampProviderMissing);
    assert!(s.calls.is_empty());
    assert_eq!(s.dirs, ["run"]);

    let c = Case {
        brief: "## Project\ndemo\n## Runner\nfake\n## Tasks\nWrite.\n",
        runner_flag: Some("ghost"),
        ..case(vec![ok(String::new())])
    };
    let (s, o) = compare("decomposing_runner_without_provider", &c);
    assert!(matches!(o, DecomposeOutcome::ProviderLoad(_)), "{o:?}");
    assert!(s.calls.is_empty());

    // A broken stamp provider (missing functions) and an invalid name.
    let c = Case {
        brief: "## Project\ndemo\n## Runner\nhalf\n## Tasks\nWrite.\n",
        prepare: |fx| {
            std::fs::write(fx.root().join("app/providers/half.sh"), "ai_run() { :; }\n").unwrap()
        },
        ..case(vec![ok(String::new())])
    };
    let (_, o) = compare("stamp_runner_broken", &c);
    assert_eq!(o, DecomposeOutcome::StampProviderMissing);
    let c = Case {
        runner_flag: Some("Bad.Name"),
        ..case(vec![ok(String::new())])
    };
    let (_, o) = compare("invalid_runner_name", &c);
    assert_eq!(o, DecomposeOutcome::StampProviderMissing);
}

#[test]
fn run_graph_and_stamp_match_bash() {
    bashref_test!();

    // No root.
    let text = format!(
        "{}{}",
        task("2026-12-06_a.md", "b"),
        task("2026-12-06_b.md", "a")
    );
    let (s, o) = compare("no_root", &case(vec![ok(text)]));
    assert_eq!(o, failed(BriefFailure::InvalidGraph));
    assert!(raw(&s).contains("## Graph validation"));
    assert!(s.stdout.contains("Dependency graph:\n"));

    // A cycle beside a root; the slug is masked.
    let text = format!(
        "{}{}{}",
        task("2026-12-06_a.md", ""),
        task("2026-12-06_b.md", "c"),
        task("2026-12-06_c.md", "b")
    );
    let (s, o) = compare("cycle", &case(vec![ok(text)]));
    assert_eq!(o, failed(BriefFailure::InvalidGraph));
    assert!(s.stdout.contains("dependency cycle involving '<SLUG>'"));

    // A dangling dependency is stripped.
    let text = format!(
        "{}{}",
        task("2026-12-06_a.md", ""),
        task("2026-12-06_b.md", "ghost")
    );
    let (s, o) = compare("dangling", &case(vec![ok(text)]));
    assert_eq!(o, published(2, 0, true));
    assert!(s.stdout.contains(" (dangling Depends-on stripped)\n"));
    assert!(s.notifications[0].ends_with(" (dangling Depends-on stripped)"));

    // A model-written `## Runner` is replaced by the stamp.
    let text =
        draft("- `test -f report.md` succeeds").replace("## Tasks", "## Runner\nother\n\n## Tasks");
    let (s, _) = compare("model_written_runner", &case(vec![ok(text)]));
    let file = &s.tree[&format!("backlog-for-review/{NAME}")];
    assert!(!file.contains("other"), "{file}");

    // Lint warnings on two of three tasks.
    let lint = |name: &str, criterion: &str| {
        draft_named(criterion, name).replace("## Project\ndemo\n", "## Project\ndemo\n\n")
    };
    let text = format!(
        "{}{}{}",
        lint("2026-12-06_a.md", "- `grep -c '^Q' out.txt` returns 3"),
        lint("2026-12-06_b.md", "- `test -f report.md` succeeds"),
        lint("2026-12-06_c.md", "- `grep -c '^R' out.txt` returns 4"),
    );
    let (s, o) = compare("lint_two_of_three", &case(vec![ok(text)]));
    assert_eq!(o, published(3, 2, false));
    assert!(s.stdout.contains("Criteria lint: 2 task(s) carry"));
}

/// A brief whose name is not UTF-8 (`caf\xe9`): every path built from it
/// (`.raw`, archive, restore) keeps the raw bytes, as bash does. Skipped
/// where the filesystem refuses the name (macOS).
#[test]
fn non_utf8_brief_name_matches_bash() {
    bashref_test!();
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let name = OsStr::from_bytes(b"caf\xe9.md");

    // Runs `c` with its brief renamed to `name` (same directory); `None`
    // when the filesystem refuses the name.
    let renamed = |label: &str, c: &Case| -> Option<(Side, DecomposeOutcome)> {
        let (bx, _, bpath) = setup(c);
        let bnew = bpath.with_file_name(name);
        if std::fs::rename(&bpath, &bnew).is_err() {
            return None;
        }
        let bash = bash_side(&bx, &bnew, c.runner_flag);
        let (rx, cfg, rpath) = setup(c);
        let rnew = rpath.with_file_name(name);
        std::fs::rename(&rpath, &rnew).unwrap();
        let (rust, outcome) = rust_side(&rx, &cfg, &rnew, c.runner_flag);
        assert_eq!(rust, bash, "{label}");
        assert_inbox_absent(&rust);
        Some((rust, outcome))
    };

    // Claimed into `run/`, the draft fails validation: back to
    // `briefs/caf\xe9.md`, the `.raw` under the raw name.
    let Some((s, o)) = renamed(
        "non_utf8_rejected",
        &case(vec![ok(draft(BAD)), ok(draft(BAD))]),
    ) else {
        eprintln!("skipped: filesystem refuses a non-UTF-8 name");
        return;
    };
    assert_eq!(o, failed(BriefFailure::CriteriaRejected));
    assert_eq!(s.tree[r"briefs/caf\xe9.md"], BRIEF);
    assert!(
        s.tree
            .keys()
            .any(|k| k.starts_with("run/") && k.ends_with(r"_caf\xe9.raw")),
        "{s:#?}"
    );

    // A success archives under the raw name.
    let (s, o) = renamed(
        "non_utf8_published",
        &case(vec![ok(draft("- `test -f report.md` succeeds"))]),
    )
    .unwrap();
    assert_eq!(o, published(1, 0, false));
    assert_eq!(s.tree[r"briefs/done/caf\xe9.md"], BRIEF);

    // A direct `--run` on `briefs/caf\xe9.md`: the restore is a no-op.
    let c = Case {
        brief_at: "briefs/example.md",
        ..case(vec![ok(String::new())])
    };
    let (s, o) = renamed("non_utf8_direct_run", &c).unwrap();
    assert_eq!(o, failed(BriefFailure::Empty));
    assert_eq!(s.tree[r"briefs/caf\xe9.md"], BRIEF);
}

/// Beta stamps, `fake` decomposes: the stamp runner's.
const BETA_BRIEF: &str = "## Project\ndemo\n## Runner\nBeta\n## Tasks\nWrite a report.\n";

/// The cooldown touched or cleared is the decomposing runner's, never the
/// stamp runner's; the model chain's `default_model` link; a working
/// directory at the call site.
#[test]
fn run_runner_and_call_match_bash() {
    bashref_test!();

    // Auth on the first call: `fake`'s marker, not `beta`'s.
    let c = Case {
        brief: BETA_BRIEF,
        providers: &["beta"],
        ..case(vec![(0, Some("STUB-AUTH-FAIL"), String::new())])
    };
    let (s, o) = compare("auth_first_call_beta_stamp", &c);
    assert_eq!(o, DecomposeOutcome::AuthDeferred);
    assert!(s.tree.contains_key(".auth-cooldown-fake"));
    assert!(!s.tree.contains_key(".auth-cooldown-beta"));

    // Auth on the repair call: the same.
    let c = Case {
        brief: BETA_BRIEF,
        providers: &["beta"],
        ..case(vec![
            ok(draft(BAD)),
            (0, Some("STUB-AUTH-FAIL"), draft("- Report exists")),
        ])
    };
    let (s, o) = compare("repair_auth_beta_stamp", &c);
    assert_eq!(o, failed(BriefFailure::CriteriaRejected));
    assert!(s.tree.contains_key(".auth-cooldown-fake"));
    assert!(!s.tree.contains_key(".auth-cooldown-beta"));

    // A call that is not an auth failure clears `fake`'s marker only.
    let c = Case {
        brief: BETA_BRIEF,
        providers: &["beta"],
        prepare: |fx| {
            std::fs::write(fx.tasks().join(".auth-cooldown-fake"), "").unwrap();
            std::fs::write(fx.tasks().join(".auth-cooldown-beta"), "").unwrap();
        },
        ..case(vec![ok(draft("- `test -f report.md` succeeds"))])
    };
    let (s, o) = compare("clear_keeps_stamp_cooldown", &c);
    assert_eq!(o, published(1, 0, false));
    assert!(!s.tree.contains_key(".auth-cooldown-fake"));
    assert!(s.tree.contains_key(".auth-cooldown-beta"));
    assert!(s.tree[&format!("backlog-for-review/{NAME}")].contains("## Runner\nbeta\n"));

    // `default_model` (no `## Model`) reaches both calls through the alias.
    let c = Case {
        config: "default_runner=fake\nbrief_timeout_min=1\ndefault_model=big\n",
        ..case(vec![ok(draft(BAD)), ok(draft(BAD))])
    };
    let (s, _) = compare("default_model_alias", &c);
    assert_eq!(s.calls.len(), 2);
    assert_eq!(s.calls[0].args[0], "stub-large");
    assert_eq!(s.calls[1].args[0], "stub-large");

    // A project with an existing working directory: both calls run there.
    let c = Case {
        prepare: |fx| {
            let projects = fx.tasks().join("projects");
            std::fs::create_dir_all(&projects).unwrap();
            std::fs::create_dir_all(fx.root().join("wd")).unwrap();
            let body = format!(
                "# demo\n\n## Working Directory\n{}/wd\n",
                fx.root().display()
            );
            std::fs::write(projects.join("demo.md"), body).unwrap();
        },
        ..case(vec![ok(draft(BAD)), ok(draft(BAD))])
    };
    let (s, _) = compare("project_workdir", &c);
    assert_eq!(s.calls.len(), 2);
    assert_eq!(s.calls[0].args[1], "<TREE>/wd");
    assert_eq!(s.calls[1].args[1], "<TREE>/wd");
    assert!(s.calls[1].prompt.contains("PROJECT CONTEXT"));
}

#[test]
fn crlf_draft_matches_bash() {
    bashref_test!();
    let text = draft("- `test -f report.md` succeeds").replace('\n', "\r\n");
    let (_, o) = compare("crlf_valid", &case(vec![ok(text)]));
    assert_eq!(o, published(1, 0, false));
    // CRLF in a draft the validator rejects: the repair prompt's draft and
    // the `.raw` file.
    let text = draft(BAD).replace('\n', "\r\n");
    compare("crlf_rejected", &case(vec![ok(text.clone()), ok(text)]));
}

#[test]
fn rollback_deletes_overwritten_file() {
    bashref_test!();
    let text = format!(
        "{}{}",
        task("2026-12-06_a.md", "b"),
        task("2026-12-06_b.md", "a")
    );
    let c = Case {
        prepare: |fx| {
            let dir = fx.tasks().join("backlog-for-review");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("2026-12-06_a.md"), "human's file\n").unwrap();
            std::fs::write(dir.join("kept.md"), "untouched\n").unwrap();
        },
        ..case(vec![ok(text)])
    };
    let (s, o) = compare("rollback", &c);
    assert_eq!(o, failed(BriefFailure::InvalidGraph));
    assert!(!s.tree.contains_key("backlog-for-review/2026-12-06_a.md"));
    assert_eq!(s.tree["backlog-for-review/kept.md"], "untouched\n");
}

#[test]
fn run_paths_match_bash() {
    bashref_test!();
    let good = || draft("- `test -f report.md` succeeds");

    // A direct `--run` on a brief still in `briefs/`: restoring is a no-op.
    let c = Case {
        brief_at: "briefs/example.md",
        ..case(vec![ok(String::new())])
    };
    let (s, o) = compare("direct_run_in_briefs_failed", &c);
    assert_eq!(o, failed(BriefFailure::Empty));
    assert_eq!(s.tree["briefs/example.md"], BRIEF);
    let c = Case {
        brief_at: "briefs/example.md",
        ..case(vec![ok(good())])
    };
    let (s, _) = compare("direct_run_in_briefs_published", &c);
    assert!(!s.tree.contains_key("briefs/example.md"));

    // An existing archive is overwritten; a stale `.raw` at the run's own
    // name and the cooldown marker are removed.
    let c = Case {
        prepare: |fx| {
            let done = fx.tasks().join("briefs/done");
            std::fs::create_dir_all(&done).unwrap();
            std::fs::write(done.join("example.md"), "older brief\n").unwrap();
            std::fs::write(
                fx.tasks().join("run/2026-12-06_09-41_example.raw"),
                "stale\n",
            )
            .unwrap();
            std::fs::write(fx.tasks().join(".auth-cooldown-fake"), "").unwrap();
        },
        ..case(vec![ok(good())])
    };
    let (s, _) = compare("archive_overwritten", &c);
    assert_eq!(s.tree["briefs/done/example.md"], BRIEF);
    assert!(!s.tree.keys().any(|k| k.ends_with(".raw")));
    assert!(!s.tree.contains_key(".auth-cooldown-fake"));

    // A stamp runner from the brief, other than the decomposing one.
    let c = Case {
        brief: "## Project\ndemo\n## Runner\nBeta\n## Tasks\nWrite.\n",
        providers: &["beta"],
        ..case(vec![ok(good())])
    };
    let (s, _) = compare("stamp_runner_from_brief", &c);
    assert!(s.tree[&format!("backlog-for-review/{NAME}")].contains("## Runner\nbeta\n"));
}

/// Both sides stop where bash's `set -e` stops, with status `status`:
/// everything is equal but stderr, which is each side's own diagnostic
/// (bash's names its line); both name `needle`. No notification, no
/// closing line. `guard` runs on each fixture after setup and is dropped
/// after both sides ran.
fn compare_abort_with<G>(
    name: &str,
    c: &Case,
    needle: &str,
    status: u8,
    guard: &dyn Fn(&support::launcher::Fixture) -> G,
) -> (Side, DecomposeOutcome) {
    let (bx, _, bpath) = setup(c);
    let (rx, cfg, rpath) = setup(c);
    let _g = (guard(&bx), guard(&rx));
    let mut bash = bash_side(&bx, &bpath, c.runner_flag);
    let (mut rust, outcome) = rust_side(&rx, &cfg, &rpath, c.runner_flag);
    assert!(
        bash.stderr.contains(needle),
        "{name}: bash: {}",
        bash.stderr
    );
    assert!(
        rust.stderr.contains(needle),
        "{name}: rust: {}",
        rust.stderr
    );
    assert!(
        rust.stderr.starts_with("ai-brief: "),
        "{name}: {}",
        rust.stderr
    );
    bash.stderr.clear();
    rust.stderr.clear();
    assert_eq!(rust, bash, "{name}");
    assert_inbox_absent(&rust);
    assert_eq!(rust.status, i32::from(status), "{name}");
    assert!(
        matches!(&outcome, DecomposeOutcome::Aborted { status: s, .. } if *s == status),
        "{name}: {outcome:?}"
    );
    assert!(rust.notifications.is_empty(), "{name}");
    assert!(!rust.stdout.contains("REVIEW GATE"), "{name}");
    (rust, outcome)
}

fn compare_abort(name: &str, c: &Case, needle: &str, status: u8) -> Side {
    compare_abort_with(name, c, needle, status, &|_| ()).0
}

/// The `set -e` stops reachable without dropping privileges: a wrong-type
/// entry in the tree.
#[test]
fn run_aborts_match_bash() {
    bashref_test!();
    let good = || draft("- `test -f report.md` succeeds");

    // `mkdir -p`: a file at `briefs/done`. The other directories are still
    // created; no call.
    let c = Case {
        prepare: |fx| {
            std::fs::create_dir_all(fx.tasks().join("briefs")).unwrap();
            std::fs::write(fx.tasks().join("briefs/done"), "").unwrap();
        },
        ..case(vec![ok(good())])
    };
    let s = compare_abort("mkdir", &c, "File exists", 1);
    assert!(s.calls.is_empty());
    assert!(
        s.dirs.iter().any(|d| d == "backlog-for-review"),
        "{:?}",
        s.dirs
    );

    // The `.raw` redirect: a directory at the run's `.raw` path, on an
    // empty answer. The brief is not restored.
    let c = Case {
        prepare: |fx| {
            std::fs::create_dir_all(fx.tasks().join("run/2026-12-06_09-41_example.raw")).unwrap();
        },
        ..case(vec![ok(String::new())])
    };
    let s = compare_abort("raw_redirect", &c, "Is a directory", 1);
    assert!(s.tree.contains_key("run/example.md"));

    // `rm -f` of the cooldown marker: a directory there.
    let c = Case {
        prepare: |fx| std::fs::create_dir_all(fx.tasks().join(".auth-cooldown-fake")).unwrap(),
        ..case(vec![ok(good())])
    };
    let s = compare_abort("cooldown_rm", &c, "Is a directory", 1);
    assert!(!s.stdout.contains("Runner finished"));

    // The extraction write: a directory at the task's name (gawk's fatal
    // redirect, status 2).
    let c = Case {
        prepare: |fx| {
            std::fs::create_dir_all(fx.tasks().join("backlog-for-review").join(NAME)).unwrap();
        },
        ..case(vec![ok(good())])
    };
    let s = compare_abort("extraction_write", &c, "Is a directory", 2);
    assert!(s.tree.contains_key("run/example.md"));

    // The archive `mv` onto itself: a direct `--run` on
    // `briefs/done/example.md`. The tasks stay published.
    let c = Case {
        brief_at: "briefs/done/example.md",
        ..case(vec![ok(good())])
    };
    let s = compare_abort("archive_same_file", &c, "are the same file", 1);
    assert!(s.tree.contains_key("briefs/done/example.md"));
    assert!(s.tree.contains_key(&format!("backlog-for-review/{NAME}")));

    // The final `rm -f` of the `.raw`: a directory there. The brief is
    // already archived.
    let c = Case {
        prepare: |fx| {
            std::fs::create_dir_all(fx.tasks().join("run/2026-12-06_09-41_example.raw")).unwrap();
        },
        ..case(vec![ok(good())])
    };
    let s = compare_abort("final_raw_rm", &c, "Is a directory", 1);
    assert!(s.tree.contains_key("briefs/done/example.md"));
}

/// An emitted name with an empty slug (`2026-12-06_.md`):
/// `repair_brief_task_graph`'s `emitted[""]=1` is a "bad array subscript".
/// That expansion error does not exit `ai-brief`: bash abandons the whole
/// top-level `if [ "$MODE" = run ]` block and falls through into launcher
/// mode. In production the child runs inside its own tmux session, so the
/// launcher finds `=ai-brief-<runner>-<brief>` alive, prints one line and
/// exits 1; `ACTIVE_SESSION` reproduces that here. Rust stops with
/// `Aborted{1}` at the check: the same tree (stamped file kept, brief in
/// `run/`, no `.raw`), no notification, the same status; bash's extra
/// launcher line is the only difference besides each side's diagnostic.
#[test]
fn graph_fatal_matches_bash_state() {
    bashref_test!();
    let text = draft_named("- `test -f out.txt` succeeds", "2026-12-06_.md");
    let c = case(vec![ok(text)]);
    let (bx, _, bpath) = setup(&c);
    let mut bash = bash_side_env(
        &bx,
        &bpath,
        None,
        &[("ACTIVE_SESSION", "=ai-brief-fake-example")],
    );
    let (rx, cfg, rpath) = setup(&c);
    let (mut rust, outcome) = rust_side(&rx, &cfg, &rpath, None);
    assert!(
        bash.stderr.contains("bad array subscript"),
        "{}",
        bash.stderr
    );
    assert!(
        rust.stderr.contains("bad array subscript"),
        "{}",
        rust.stderr
    );
    bash.stderr.clear();
    rust.stderr.clear();
    let tail = "Session 'ai-brief-fake-example' already running. Attach: tmux attach -t ai-brief-fake-example\n";
    assert!(bash.stdout.ends_with(tail), "{}", bash.stdout);
    bash.stdout.truncate(bash.stdout.len() - tail.len());
    assert_eq!(rust, bash);
    assert!(
        matches!(outcome, DecomposeOutcome::Aborted { status: 1, .. }),
        "{outcome:?}"
    );
    assert!(rust.tree["backlog-for-review/2026-12-06_.md"].contains("## Runner\nfake"));
    assert!(rust.tree.contains_key("run/example.md"));
    assert!(!rust.tree.keys().any(|k| k.ends_with(".raw")));
    assert!(rust.notifications.is_empty());
}

/// Gives `paths` back mode 0755 when dropped, so the fixture can be read
/// and removed after a mode test.
struct Restore(Vec<std::path::PathBuf>);

impl Drop for Restore {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for p in &self.0 {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
        }
    }
}

fn chmod(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// `restore_brief`'s `mv` refused: `briefs/` not writable on a failing run
/// (empty answer). The `.raw` is written, the brief stays in `run/`, no
/// notification. Non-root only; `scripts/test-linux` runs it as nobody.
#[test]
fn restore_not_writable_aborts() {
    bashref_test!();
    if is_root() {
        eprintln!("skipped: running as root, the directory is writable");
        return;
    }
    let c = Case {
        prepare: |fx| {
            let briefs = fx.tasks().join("briefs");
            std::fs::create_dir_all(briefs.join("done")).unwrap();
            chmod(&briefs, 0o555);
        },
        ..case(vec![ok(String::new())])
    };
    let restore = |fx: &support::launcher::Fixture| Restore(vec![fx.tasks().join("briefs")]);
    let (rust, _) =
        compare_abort_with("restore_not_writable", &c, "Permission denied", 1, &restore);
    assert!(rust.tree.contains_key("run/example.md"));
    assert!(rust.tree.keys().any(|k| k.ends_with(".raw")));
    assert!(!rust.stdout.contains("Brief restored"));
}

/// An unreadable brief: `[ -f ]` passes, the stamp runner falls back to the
/// default, then `PROJECT=$(project_from_task …)` fails (awk, status 2)
/// after the `mkdir -p`. No call. Non-root only; `scripts/test-linux` runs
/// it as nobody.
#[test]
fn unreadable_brief_aborts() {
    bashref_test!();
    if is_root() {
        eprintln!("skipped: running as root, the file is readable");
        return;
    }
    let c = Case {
        prepare: |fx| chmod(&fx.tasks().join("run/example.md"), 0o000),
        ..case(vec![ok(draft("- `test -f report.md` succeeds"))])
    };
    let restore =
        |fx: &support::launcher::Fixture| Restore(vec![fx.tasks().join("run/example.md")]);
    let (rust, _) = compare_abort_with("unreadable_brief", &c, "Permission denied", 2, &restore);
    assert!(rust.calls.is_empty());
    assert_eq!(rust.tree["run/example.md"], "<unreadable>");
    assert!(rust.dirs.iter().any(|d| d == "backlog-for-review"));
}

fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

/// `briefs/done/` not writable when archiving: bash's `set -e` stops at the
/// `mv`. The tasks stay published, the brief stays in `run/`, no `.raw`, no
/// notification, none of the closing lines. Non-root only (root ignores the
/// mode); `scripts/test-linux` runs it again as nobody.
#[test]
fn archive_not_writable_aborts() {
    bashref_test!();
    if is_root() {
        eprintln!("skipped: running as root, the directory is writable");
        return;
    }
    let c = Case {
        prepare: |fx| {
            use std::os::unix::fs::PermissionsExt;
            let done = fx.tasks().join("briefs/done");
            std::fs::create_dir_all(&done).unwrap();
            std::fs::set_permissions(&done, std::fs::Permissions::from_mode(0o555)).unwrap();
        },
        ..case(vec![ok(draft("- `test -f report.md` succeeds"))])
    };
    let restore = |fx: &support::launcher::Fixture| Restore(vec![fx.tasks().join("briefs/done")]);
    let (rust, _) =
        compare_abort_with("archive_not_writable", &c, "Permission denied", 1, &restore);
    assert!(rust.tree.contains_key("run/example.md"));
    assert!(
        rust.tree
            .contains_key(&format!("backlog-for-review/{NAME}"))
    );
    assert!(rust.notifications.is_empty());
    assert!(!rust.stdout.contains("Brief archived"));
}
