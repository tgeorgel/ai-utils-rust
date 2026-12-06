//! The follow-up suggester (`generate_suggestions`, `ai-task` l.274–409)
//! and `write_stub` / `slug_exists` (lib.sh l.1599–1666) == bash.
//!
//! Run cases build twin fixtures as `run_outcome_diff` does and compare
//! stdout, stderr, the whole tree (`suggestions/` included), the stub's
//! recorded calls (the suggester prompt is the last one: its golden) and the
//! notifications (the "Task Done" count). The white-box cases source `lib.sh`
//! alone, where `STUB_LOG_PREFIX` is empty.
#[macro_use]
mod support;

use ai_core::run::RunOutcome;
use ai_core::suggest::{slug_exists, write_stub};
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::path::Path;
use support::bashref::call;
use support::run::{Case, Side, bash_side, case, rust_side, setup};

type Response = (i32, Option<&'static str>, &'static str);

const WORK: Response = (0, None, "## Summary\ndone\n");
const PASS: Response = (0, None, "- [PASS] it works: yes\n\nVERDICT: PASS\n");

/// Ends in three newlines: `$(cat "$TASK_FILE")` strips them in the prompt.
const TASK: &str = "# t\n\n## Project\np\n\nDo it.\n\n## Acceptance Criteria\n- it works\n\n\n";
const NO_PROJECT: &str = "# t\n\nDo it.\n\n## Acceptance Criteria\n- it works\n";

const ON: &str = "default_runner=alpha\nsuggest_enabled=1\n";
const OFF: &str = "default_runner=alpha\nsuggest_enabled=0\n";

/// `p` relates to `q` (both arrow spellings below use other files).
const P_REL: &str = "# p\n\n## Relationships\n- mirror → q: same change there\n\n## Notes\nx\n";
const P_PLAIN: &str = "# p\n\n## Notes\nx\n";
const Q: &str = "# q\n";
const R: &str = "# r\n";

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// One fenced stub.
fn stub(slug: &str, project: &str, body: &str) -> String {
    format!(
        "===SUGGESTION===\nslug: {slug}\nproject: {project}\nkind: same-project\n---\n# Do {slug}\n\n## Project\n{project}\n\n{body}\n===END===\n"
    )
}

/// A passing run on `task` whose third call (the suggester) answers `text`
/// with exit status `rc`.
fn sug(
    config: &'static str,
    task: &'static str,
    projects: &'static [(&'static str, &'static str)],
    rc: i32,
    text: &'static str,
) -> Case {
    Case {
        config,
        projects,
        ..case(task, vec![WORK, PASS, (rc, None, text)])
    }
}

struct Both {
    rust: Side,
    outcome: RunOutcome,
}

fn compare(name: &str, c: &Case) -> Both {
    let (bx, _, btask) = setup(c);
    let bash = bash_side(&bx, &btask, None);
    let (rx, cfg, rtask) = setup(c);
    let (rust, outcome, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert_eq!(rust, bash, "{name}");
    Both { rust, outcome }
}

/// Files under `suggestions/`, name to content.
fn suggestions(side: &Side) -> Vec<(&str, &str)> {
    side.tree
        .iter()
        .filter_map(|(k, v)| Some((k.strip_prefix("suggestions/")?, v.as_str())))
        .collect()
}

/// The suggester's stdout lines (everything after the run's own).
fn lines(side: &Side) -> Vec<&str> {
    side.stdout.lines().collect()
}

fn done_note(side: &Side) -> &str {
    side.notifications.last().expect("a notification")
}

#[test]
fn disabled_or_no_project_writes_nothing() {
    bashref_test!();
    let all = stub("a", "p", "body");
    let all = leak(all);
    for (name, c) in [
        ("disabled", sug(OFF, TASK, &[("p", P_PLAIN)], 0, all)),
        ("no_project", sug(ON, NO_PROJECT, &[("p", P_PLAIN)], 0, all)),
    ] {
        let b = compare(name, &c);
        assert!(matches!(b.outcome, RunOutcome::Completed { .. }), "{name}");
        assert_eq!(b.rust.calls.len(), 2, "{name}: no suggester call");
        assert!(suggestions(&b.rust).is_empty(), "{name}");
        assert_eq!(b.rust.stdout, "", "{name}");
        assert_eq!(
            done_note(&b.rust),
            "ai-task [alpha]: Task Done t completed successfully.",
            "{name}"
        );
    }
}

#[test]
fn none_and_empty_responses() {
    bashref_test!();
    let in_stub = leak(stub("a", "p", "NONE\nrest"));
    let cases: [(&str, i32, &'static str, &str); 7] = [
        (
            "none",
            0,
            "NONE\n",
            "ai-task: suggester proposed no follow-ups for 't'",
        ),
        (
            "none_among_text",
            0,
            "Nothing worth it.\nNONE\n",
            "ai-task: suggester proposed no follow-ups for 't'",
        ),
        // A NONE line anywhere wins, even inside a block.
        (
            "none_inside_a_stub",
            0,
            in_stub,
            "ai-task: suggester proposed no follow-ups for 't'",
        ),
        (
            "empty",
            0,
            "",
            "ai-task: suggester returned nothing for 't' — no follow-ups proposed",
        ),
        (
            "blank_lines_only",
            0,
            "\n\n",
            "ai-task: suggester returned nothing for 't' — no follow-ups proposed",
        ),
        (
            "failed_call",
            1,
            "",
            "ai-task: suggester returned nothing for 't' — no follow-ups proposed",
        ),
        // Not a whole line: parsed, no block, zero stubs.
        (
            "none_not_whole_line",
            0,
            "NONE.\nNONE\r\n",
            "ai-task: suggester wrote 0 follow-up(s) for 't', 0 skipped (cap 3)",
        ),
    ];
    for (name, rc, text, line) in cases {
        let b = compare(name, &sug(ON, TASK, &[("p", P_PLAIN)], rc, text));
        assert!(matches!(b.outcome, RunOutcome::Completed { .. }), "{name}");
        assert_eq!(b.rust.calls.len(), 3, "{name}");
        assert_eq!(lines(&b.rust), [line], "{name}");
        assert!(suggestions(&b.rust).is_empty(), "{name}");
        assert_eq!(
            done_note(&b.rust),
            "ai-task [alpha]: Task Done t completed successfully.",
            "{name}"
        );
    }
}

#[test]
fn two_stubs_written_cap_respected() {
    bashref_test!();
    let two = leak(format!(
        "{}{}",
        stub(
            "first-one",
            "p",
            "Do the first.\n\n## Acceptance Criteria\n- one"
        ),
        stub("second-one", "p", "Do the second.")
    ));
    // Default cap: both written; the suggester call is the executor's.
    let b = compare("two", &sug(ON, TASK, &[("p", P_PLAIN)], 0, two));
    assert_eq!(
        lines(&b.rust),
        [
            "ai-task: job 't': wrote suggestion → first-one",
            "ai-task: job 't': wrote suggestion → second-one",
            "ai-task: suggester wrote 2 follow-up(s) for 't', 0 skipped (cap 3)",
        ]
    );
    assert_eq!(
        suggestions(&b.rust),
        [
            (
                "first-one.md",
                "# Do first-one\n\n## Project\np\n\nDo the first.\n\n## Acceptance Criteria\n- one\n"
            ),
            (
                "second-one.md",
                "# Do second-one\n\n## Project\np\n\nDo the second.\n"
            ),
        ]
    );
    assert_eq!(
        done_note(&b.rust),
        "ai-task [alpha]: Task Done t completed successfully. 2 follow-up suggestion(s) in suggestions/."
    );
    assert_eq!(b.rust.calls[2].args, ["", "", "2700"]);
    // The task file ending in "\n\n\n" reaches the prompt stripped.
    let prompt = &b.rust.calls[2].prompt;
    assert!(prompt.starts_with("SUGGESTER MODE: "), "{prompt}");
    assert!(
        prompt.contains("- it works\n\n--- RESULT REPORT"),
        "{prompt}"
    );
    assert!(prompt.contains("- p (kind: same-project)\n(The origin project declares no ## Relationships, so it is the ONLY permitted target.)\n"));
    assert!(prompt.ends_with("**Finished:** <TS>"), "{prompt}");
    // The archive still happens after the suggester.
    assert!(b.rust.tree.contains_key("done/<TS>_t.task.md"));

    // Cap 1: the second is skipped without a write_stub line.
    let b = compare(
        "cap_one",
        &sug(
            "default_runner=alpha\nsuggest_enabled=1\nsuggest_max=1\n",
            TASK,
            &[("p", P_PLAIN)],
            0,
            two,
        ),
    );
    assert_eq!(
        lines(&b.rust),
        [
            "ai-task: job 't': wrote suggestion → first-one",
            "ai-task: suggester wrote 1 follow-up(s) for 't', 1 skipped (cap 1)",
        ]
    );
    assert_eq!(suggestions(&b.rust).len(), 1);
    assert!(
        b.rust.calls[2]
            .prompt
            .contains("- Propose AT MOST 1 stubs.\n")
    );
    assert!(done_note(&b.rust).ends_with(" 1 follow-up suggestion(s) in suggestions/."));

    // The raw config text is what the prompt and the last line show.
    let b = compare(
        "cap_raw_text",
        &sug(
            "default_runner=alpha\nsuggest_enabled=1\nsuggest_max=01\n",
            TASK,
            &[("p", P_PLAIN)],
            0,
            two,
        ),
    );
    assert!(b.rust.stdout.ends_with("1 skipped (cap 01)\n"));

    // A refused stub does not use the cap; a failed call with stubs in its
    // text still writes them.
    let refused_first = leak(format!(
        "{}{}",
        stub("elsewhere", "zz", "x"),
        stub("kept", "p", "y")
    ));
    let b = compare(
        "refused_then_kept",
        &sug(
            "default_runner=alpha\nsuggest_enabled=1\nsuggest_max=1\n",
            TASK,
            &[("p", P_PLAIN)],
            3,
            refused_first,
        ),
    );
    assert_eq!(
        lines(&b.rust),
        [
            "ai-task: job 't': refuse stub 'elsewhere' — target project 'zz' is not a permitted target",
            "ai-task: job 't': wrote suggestion → kept",
            "ai-task: suggester wrote 1 follow-up(s) for 't', 1 skipped (cap 1)",
        ]
    );
}

#[test]
fn stub_outside_relationships_refused() {
    bashref_test!();
    let text = leak(format!(
        "{}{}{}{}",
        stub("to-q", "q", "mirror it"),
        stub("to-r", "r", "unrelated"),
        stub("to-none", "", "no project"),
        stub("to-path", "../q", "path stripped to q"),
    ));
    let projects: &'static [(&str, &str)] = &[("p", P_REL), ("q", Q), ("r", R)];
    let b = compare("outside", &sug(ON, TASK, projects, 0, text));
    assert_eq!(
        lines(&b.rust),
        [
            "ai-task: job 't': wrote suggestion → to-q",
            "ai-task: job 't': refuse stub 'to-r' — target project 'r' is not a permitted target",
            "ai-task: job 't': refuse stub 'to-none' — target project 'none' is not a permitted target",
            "ai-task: job 't': wrote suggestion → to-path",
            "ai-task: suggester wrote 2 follow-up(s) for 't', 2 skipped (cap 3)",
        ]
    );
    assert!(
        b.rust.calls[2]
            .prompt
            .contains("exactly:\n- p (kind: same-project)\n- q (kind: mirror)\n- A 'mirror'")
    );

    // The origin's own project file missing: every stub is refused.
    let b = compare(
        "origin_file_missing",
        &sug(ON, TASK, &[], 0, leak(stub("same", "p", "x"))),
    );
    assert_eq!(
        lines(&b.rust)[0],
        "ai-task: job 't': refuse stub 'same' — target project 'p' is not a permitted target"
    );
}

#[test]
fn alias_without_project_file_not_a_target() {
    bashref_test!();
    let p = "# p\n\n## Relationships\n- mirror → ghost: no file\n- content -> q: a page\n- host → ghost: twice\n";
    let text = leak(format!(
        "{}{}",
        stub("to-ghost", "ghost", "x"),
        stub("to-q", "q", "y")
    ));
    let b = compare("ghost", &sug(ON, TASK, leak_projects(p), 0, text));
    assert!(
        b.rust.calls[2]
            .prompt
            .contains("exactly:\n- p (kind: same-project)\n- q (kind: content)\n- A 'mirror'"),
        "{}",
        b.rust.calls[2].prompt
    );
    assert_eq!(
        lines(&b.rust)[0],
        "ai-task: job 't': refuse stub 'to-ghost' — target project 'ghost' is not a permitted target"
    );

    // Only ghost declared: the "no ## Relationships" line appears.
    let only_ghost = "# p\n\n## Relationships\n- mirror → ghost: no file\n";
    let b = compare(
        "only_ghost",
        &sug(ON, TASK, leak_projects(only_ghost), 0, "NONE\n"),
    );
    assert!(b.rust.calls[2].prompt.contains(
        "exactly:\n- p (kind: same-project)\n(The origin project declares no ## Relationships, so it is the ONLY permitted target.)\n- A 'mirror'"
    ));
}

fn leak_projects(p: &'static str) -> &'static [(&'static str, &'static str)] {
    Box::leak(vec![("p", p), ("q", Q)].into_boxed_slice())
}

#[test]
fn slug_path_components_stripped() {
    bashref_test!();
    let text = leak(format!(
        "{}{}{}{}{}",
        "===SUGGESTION===\nproject: p\n---\nno slug line\n===END===\n",
        stub("../../etc/evil", "p", "a"),
        stub("a/b c!d_e.f", "p", "b"),
        stub("///", "p", "c"),
        stub("fix:thing", "p", "d"),
    ));
    let b = compare("paths", &sug(ON, TASK, &[("p", P_PLAIN)], 0, text));
    assert_eq!(
        lines(&b.rust),
        [
            "ai-task: job 't': suggestion had no usable slug — not written",
            "ai-task: job 't': wrote suggestion → evil",
            "ai-task: job 't': wrote suggestion → bcdef",
            "ai-task: job 't': suggestion had no usable slug — not written",
            "ai-task: job 't': wrote suggestion → fix",
            "ai-task: suggester wrote 3 follow-up(s) for 't', 2 skipped (cap 3)",
        ]
    );
    let names: Vec<_> = suggestions(&b.rust).iter().map(|(n, _)| *n).collect();
    assert_eq!(names, ["bcdef.md", "evil.md", "fix.md"]);
}

#[test]
fn existing_slug_skipped() {
    bashref_test!();
    let text = leak(format!(
        "{}{}{}{}{}{}",
        stub("old", "p", "in done as .task.md"),
        stub("reported", "p", "only its report in done"),
        stub("t", "p", "the running task"),
        stub("waiting", "p", "in backlog"),
        stub("fresh", "p", "new"),
        stub("fresh", "p", "duplicate in the same response"),
    ));
    let c = Case {
        prepare: |fx| {
            let t = fx.tasks();
            for d in ["done", "backlog", "review"] {
                std::fs::create_dir_all(t.join(d)).unwrap();
            }
            std::fs::write(t.join("done/2026-01-01_10-00_old.task.md"), "x").unwrap();
            std::fs::write(t.join("done/2026-01-01_10-00_reported.md"), "x").unwrap();
            std::fs::write(t.join("backlog/2026-02-02_waiting.md"), "x").unwrap();
        },
        ..sug(ON, TASK, &[("p", P_PLAIN)], 0, text)
    };
    let b = compare("existing", &c);
    assert_eq!(
        lines(&b.rust),
        [
            "ai-task: job 't': skip stub 'old' (already in the pipeline)",
            "ai-task: job 't': wrote suggestion → reported",
            "ai-task: job 't': skip stub 't' (already in the pipeline)",
            "ai-task: job 't': skip stub 'waiting' (already in the pipeline)",
            "ai-task: job 't': wrote suggestion → fresh",
            "ai-task: job 't': skip stub 'fresh' (already in the pipeline)",
            "ai-task: suggester wrote 2 follow-up(s) for 't', 4 skipped (cap 3)",
        ]
    );
}

#[test]
fn empty_body_refused() {
    bashref_test!();
    let text = leak(
        [
            "===SUGGESTION===\nslug: no-sep\nproject: p\nbody without separator\n===END===\n",
            "===SUGGESTION===\nslug: blank\nproject: p\n---\n  \n\t\n===END===\n",
            "===SUGGESTION===\nslug: cr-sep\nproject: p\n---\r\nbody\n===END===\n",
            "===SUGGESTION===\nslug: two-seps\nproject: p\n---\nfirst\n---\nsecond\r\n\n===END===\n",
        ]
        .concat(),
    );
    let b = compare("empty_body", &sug(ON, TASK, &[("p", P_PLAIN)], 0, text));
    assert_eq!(
        lines(&b.rust),
        [
            "ai-task: job 't': suggestion 'no-sep' had an empty body — not written",
            "ai-task: job 't': suggestion 'blank' had an empty body — not written",
            "ai-task: job 't': suggestion 'cr-sep' had an empty body — not written",
            "ai-task: job 't': wrote suggestion → two-seps",
            "ai-task: suggester wrote 1 follow-up(s) for 't', 3 skipped (cap 3)",
        ]
    );
    assert_eq!(
        suggestions(&b.rust),
        [("two-seps.md", "first\n---\nsecond\r\n")]
    );
}

#[test]
fn both_arrow_spellings() {
    bashref_test!();
    let p = "# p\n\n## Relationships\n- mirror → q: unicode arrow\n- content -> r: ascii arrow\n";
    let text = leak(format!(
        "{}{}",
        stub("to-q", "q", "x"),
        stub("to-r", "r", "y")
    ));
    let projects: &'static [(&str, &str)] =
        Box::leak(vec![("p", p), ("q", Q), ("r", R)].into_boxed_slice());
    let b = compare("arrows", &sug(ON, TASK, projects, 0, text));
    assert!(b.rust.calls[2].prompt.contains(
        "exactly:\n- p (kind: same-project)\n- q (kind: mirror)\n- r (kind: content)\n- A 'mirror'"
    ));
    assert_eq!(suggestions(&b.rust).len(), 2);
}

/// What the awk splitter keeps: prefix markers, text outside blocks
/// ignored, an empty block making no file, a blank-only block counted, an
/// unterminated last block kept.
#[test]
fn splitter_quirks() {
    bashref_test!();
    let text = leak(
        [
            "Preamble the model was told not to write.\n",
            "===SUGGESTION===\n===END===\n",
            "===SUGGESTION===\n\n\n===END===\n",
            "between blocks\n",
            "===SUGGESTION=== trailing\nslug: one\nproject: p\n---\nbody one\n===END=== trailing\n",
            "===SUGGESTION===\nslug: two\nproject: p\n---\nbody two\n",
            "===SUGGESTION===\nslug: three\nproject: p\n---\nbody three",
        ]
        .concat(),
    );
    let b = compare("splitter", &sug(ON, TASK, &[("p", P_PLAIN)], 0, text));
    assert_eq!(
        lines(&b.rust),
        [
            "ai-task: job 't': suggestion had no usable slug — not written",
            "ai-task: job 't': wrote suggestion → one",
            "ai-task: job 't': wrote suggestion → two",
            "ai-task: job 't': wrote suggestion → three",
            "ai-task: suggester wrote 3 follow-up(s) for 't', 1 skipped (cap 3)",
        ]
    );
}

/// A grade-only resume passes through the suggester too: grader, then
/// suggester.
#[test]
fn grade_only_resume_runs_the_suggester() {
    bashref_test!();
    let task = "# t\n\n## Project\np\n\nDo it.\n\n## Acceptance Criteria\n- it works\n\n## Awaiting-Eval\n2026-12-01_08-00_t.md\n";
    let c = Case {
        config: ON,
        projects: &[("p", P_PLAIN)],
        prepare: |fx| {
            let done = fx.tasks().join("done");
            std::fs::create_dir_all(&done).unwrap();
            std::fs::write(
                done.join("2026-12-01_08-00_t.md"),
                "# t\n\n## Summary\nold\n",
            )
            .unwrap();
        },
        ..case(task, vec![PASS, (0, None, leak(stub("next", "p", "z")))])
    };
    let b = compare("grade_only", &c);
    assert_eq!(
        b.outcome,
        RunOutcome::Completed {
            grade_only: true,
            agent_status: 0
        }
    );
    assert_eq!(b.rust.calls.len(), 2);
    assert!(b.rust.calls[1].prompt.starts_with("SUGGESTER MODE: "));
    assert!(b.rust.tree.contains_key("suggestions/next.md"));
    assert!(b.rust.tree.contains_key("done/<TS>_t.task.md"));
}

/// Under split grading the suggester still runs on the executor: work and
/// suggester calls are `alpha`'s, the grading call `beta`'s.
#[test]
fn suggester_runs_on_the_executor_under_split_grading() {
    bashref_test!();
    let c = Case {
        config: "default_runner=alpha\nsuggest_enabled=1\neval_runner=beta\n",
        projects: &[("p", P_PLAIN)],
        prepare: |fx| fx.script_provider("beta"),
        ..case(
            TASK,
            vec![WORK, PASS, (0, None, leak(stub("next", "p", "z")))],
        )
    };
    let b = compare("split_suggester", &c);
    assert!(matches!(b.outcome, RunOutcome::Completed { .. }));
    assert!(b.rust.calls[2].prompt.starts_with("SUGGESTER MODE: "));
    let runners: Vec<&str> = b.rust.calls.iter().map(|c| c.runner.as_str()).collect();
    assert_eq!(runners, ["alpha", "beta", "alpha"]);
    assert!(b.rust.tree.contains_key("suggestions/next.md"));
}

/// A tree with `projects/p.md` and `projects/q.md`, and the slug files
/// `slug_exists` looks for.
fn white_box_tree(root: &Path) {
    for d in [
        "projects",
        "inbox",
        "run",
        "done",
        "review",
        "backlog",
        "backlog-for-review",
        "suggestions",
    ] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    for (f, c) in [
        ("projects/p.md", "# p\n"),
        ("projects/q.md", "# q\n"),
        ("inbox/in-inbox.md", "x"),
        ("inbox/2026-01-01_dated.md", "x"),
        ("inbox/queued.task.md", "x"),
        ("run/running.md", "x"),
        ("done/2026-01-01_10-00_finished.task.md", "x"),
        ("done/2026-01-01_10-00_reported.md", "x"),
        ("review/in-review.md", "x"),
        ("backlog/later.md", "x"),
        ("backlog-for-review/maybe.md", "x"),
        ("suggestions/proposed.md", "x"),
    ] {
        std::fs::write(root.join(f), c).unwrap();
    }
}

const STUBS: [&str; 12] = [
    "slug: fresh\nproject: p\n---\nbody\n",
    "slug: fresh2\nproject: elsewhere\n---\nbody\n\n\n",
    "slug: no-project\n---\nbody\n",
    "slug: in-inbox\n---\nx\n",
    "slug: proposed\n---\nx\n",
    "slug: in-review\n---\nx\n",
    "slug: ../../x/../escape\n---\nx\n",
    "slug:\n---\nx\n",
    "slug: empty-body\n---\n \n",
    "slug: no-sep\nbody\n",
    "kind: x\n---\nslug: in-body\nproject: q\n",
    "slug: crlf\r\nproject: q\r\n---\r\nbody\r\n",
];

/// `write_stub "$stub" origin ""` and `write_stub "$stub" origin "p\nq"`
/// == Rust with `allowed` `None` and `Some`.
#[test]
fn write_stub_matches_bash_with_empty_allowed() {
    bashref_test!();
    let allowed_sets: [(&str, Option<Vec<String>>); 2] =
        [("", None), ("p\nq", Some(vec!["p".into(), "q".into()]))];
    for (bash_allowed, rust_allowed) in &allowed_sets {
        for stub in STUBS {
            let bx = tempfile::tempdir().unwrap();
            let rx = tempfile::tempdir().unwrap();
            white_box_tree(bx.path());
            white_box_tree(rx.path());
            let tasks = bx.path().to_string_lossy().into_owned();
            let b = call(
                "write_stub",
                &[stub, "origin", *bash_allowed],
                &[("TASKS_DIR", tasks.as_str())],
            );
            let mut out = Vec::new();
            let ok = write_stub(
                &Tree::new(rx.path()),
                stub,
                "origin",
                rust_allowed.as_deref(),
                "",
                &mut out,
            );
            let name = format!("{stub:?} allowed={bash_allowed:?}");
            assert_eq!(String::from_utf8(out).unwrap(), b.stdout, "{name}");
            assert_eq!(b.stderr, "", "{name}");
            assert_eq!(ok, b.status == 0, "{name}");
            assert_eq!(listing(rx.path()), listing(bx.path()), "{name}");
        }
    }
}

#[test]
fn slug_exists_matches_bash() {
    bashref_test!();
    let dir = tempfile::tempdir().unwrap();
    white_box_tree(dir.path());
    let tasks = dir.path().to_string_lossy().into_owned();
    let tree = Tree::new(dir.path());
    for slug in [
        "in-inbox",
        "in-inbox.md",
        "dated",
        "queued",
        "running",
        "finished",
        "reported",
        "in-review",
        "later",
        "maybe",
        "proposed",
        "nowhere",
        "",
        "inbox",
    ] {
        let b = call("slug_exists", &[slug], &[("TASKS_DIR", tasks.as_str())]);
        assert_eq!(slug_exists(&tree, slug), b.status == 0, "{slug:?}");
    }
}

/// `suggestions/` as name → content.
fn listing(root: &Path) -> Vec<(String, String)> {
    let mut v: Vec<_> = std::fs::read_dir(root.join("suggestions"))
        .unwrap()
        .flatten()
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read_to_string(e.path()).unwrap(),
            )
        })
        .collect();
    v.sort();
    v
}

/// Two quirks whose only bash trace beyond stdout and files is on stderr:
/// a value starting with `-` is an option to `basename` (empty result), and
/// a `suggest_max` that `[ -ge ]` cannot read caps nothing.
#[test]
fn dash_values_and_unreadable_cap() {
    bashref_test!();
    let text = leak(format!(
        "{}{}{}{}{}{}",
        stub("-x", "p", "dash slug"),
        stub("dash-target", "-x", "dash project"),
        stub("s1", "p", "a"),
        stub("s2", "p", "b"),
        stub("s3", "p", "c"),
        stub("s4", "p", "d"),
    ));
    let c = sug(
        "default_runner=alpha\nsuggest_enabled=1\nsuggest_max=abc\n",
        TASK,
        &[("p", P_PLAIN)],
        0,
        text,
    );
    let (bx, _, btask) = setup(&c);
    let mut bash = bash_side(&bx, &btask, None);
    let (rx, cfg, rtask) = setup(&c);
    let (mut rust, _, _) = rust_side(&rx, &cfg, &rtask, None, None);
    assert!(bash.stderr.contains("basename:"), "{}", bash.stderr);
    assert!(
        bash.stderr.contains("integer expression expected"),
        "{}",
        bash.stderr
    );
    bash.stderr.clear();
    rust.stderr.clear();
    assert_eq!(rust, bash);
    assert_eq!(
        lines(&rust),
        [
            "ai-task: job 't': suggestion had no usable slug — not written",
            "ai-task: job 't': refuse stub 'dash-target' — target project 'none' is not a permitted target",
            "ai-task: job 't': wrote suggestion → s1",
            "ai-task: job 't': wrote suggestion → s2",
            "ai-task: job 't': wrote suggestion → s3",
            "ai-task: job 't': wrote suggestion → s4",
            "ai-task: suggester wrote 4 follow-up(s) for 't', 2 skipped (cap abc)",
        ]
    );
    assert!(
        rust.calls[2]
            .prompt
            .contains("- Propose AT MOST abc stubs.\n")
    );
}
