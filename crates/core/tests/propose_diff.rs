//! Differential: bash `ai-propose` against `propose::run` on twin trees,
//! with the scriptable `stub` provider on both sides. Compared as bytes:
//! stdout, stderr, the status, the notifications, every call (prompt,
//! model, `<WORKDIR>`, timeout, and the working directory's listing at call
//! time), and every file under `tasks/` with its mode.
//!
//! Masks: `<TREE>` (the fixture root) and `<WORKDIR>` (the call's temp
//! directory). Where Python raises (a non-UTF-8 answer), its traceback and
//! Rust's one `ai-propose: …` engine line both become `<TRACEBACK>`
//! (Ruling 1).

#[macro_use]
mod support;

use ai_core::propose::Mode;
use std::fs;
use support::propose::{ANSWER, Bytes, Px, Side, bash_side, rust_side, shell_tree};

type Prepare<'a> = &'a dyn Fn(&Px);

/// Twin fixtures, `prepare`d alike.
fn twins(extra: &str, prepare: Prepare) -> (Px, Px) {
    let (b, r) = (Px::new(extra), Px::new(extra));
    prepare(&b);
    prepare(&r);
    (b, r)
}

/// From a `Traceback` line (Python) or an engine `ai-propose: cannot …`
/// line (Rust) to the next `ai-propose: ` log line: `<TRACEBACK>`.
fn mask_traceback(s: &mut Side) {
    let text = String::from_utf8_lossy(&s.stderr.0).into_owned();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let start = lines.iter().position(|l| {
        l.starts_with("Traceback (most recent call last):") || l.starts_with("ai-propose: cannot ")
    });
    let Some(start) = start else { return };
    let end = (start + 1..lines.len())
        .find(|&i| lines[i].starts_with("ai-propose: "))
        .unwrap_or(lines.len());
    eprintln!("  masked: {}", lines[start..end].concat().trim_end());
    let mut out = lines[..start].concat();
    out.push_str("<TRACEBACK>\n");
    out.push_str(&lines[end..].concat());
    s.stderr = Bytes(out.into_bytes());
}

/// `assert_eq!`, but a large mismatch is written to two files instead of
/// diffed in memory (a character diff of 60 KB prompts exhausts memory).
fn same(rust: &Side, bash: &Side, what: &str) {
    if rust == bash {
        return;
    }
    let (r, b) = (format!("{rust:#?}"), format!("{bash:#?}"));
    if r.len() + b.len() < 40_000 {
        pretty_assertions::assert_eq!(rust, bash, "{what}");
    }
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/propose-diff-mismatch");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("rust.txt"), &r).unwrap();
    fs::write(dir.join("bash.txt"), &b).unwrap();
    panic!("{what}: sides differ, see {}", dir.display());
}

/// Runs `invs` in order on both twins; every pair must be equal. Returns
/// the Rust sides.
/// Bash's own diagnostics name the script and line
/// (`<TREE>/app/ai-propose: line 310: …`); Rust prints `ai-propose: …`.
/// The departure is in that prefix only.
fn bash_prefix(s: &mut Side) {
    let text = String::from_utf8_lossy(&s.stderr.0).into_owned();
    let re = regex::Regex::new(r"(?m)^<TREE>/app/ai-propose: line [0-9]+: ").unwrap();
    s.stderr = Bytes(
        re.replace_all(&text, "ai-propose: ")
            .into_owned()
            .into_bytes(),
    );
}

/// The prompt reaches the provider as a `String`: a byte cut through a
/// character is U+FFFD there (the lossy-prompt family, recorded). Bash's
/// prompt must really be cut (not UTF-8) for the case to mean something.
fn lossy_prompts(bash: &mut Side, rust: &mut Side) {
    for c in &bash.calls {
        assert!(std::str::from_utf8(&c.prompt.0).is_err(), "no cut prompt");
    }
    for c in bash.calls.iter_mut().chain(rust.calls.iter_mut()) {
        c.prompt = Bytes(
            String::from_utf8_lossy(&c.prompt.0)
                .into_owned()
                .into_bytes(),
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Masks {
    None,
    Traceback,
    LossyPrompt,
}

fn compare_with(
    name: &str,
    extra: &str,
    prepare: Prepare,
    invs: &[(Mode, &str)],
    masks: Masks,
) -> Vec<Side> {
    eprintln!("case {name}");
    let (bx, rx) = twins(extra, prepare);
    invs.iter()
        .enumerate()
        .map(|(i, (mode, slug))| {
            let mut bash = bash_side(&bx, *mode, slug);
            bash_prefix(&mut bash);
            let mut rust = rust_side(&rx, *mode, slug);
            match masks {
                Masks::None => {}
                Masks::Traceback => {
                    mask_traceback(&mut bash);
                    mask_traceback(&mut rust);
                }
                Masks::LossyPrompt => lossy_prompts(&mut bash, &mut rust),
            }
            same(&rust, &bash, &format!("{name} #{i} {mode:?} {slug}"));
            rust
        })
        .collect()
}

fn compare(name: &str, extra: &str, prepare: Prepare, invs: &[(Mode, &str)]) -> Vec<Side> {
    compare_with(name, extra, prepare, invs, Masks::None)
}

fn draft(slug: &str) -> (Mode, &str) {
    (Mode::Draft, slug)
}

/// The shell tree with `answers` scripted as calls 1, 2, ….
fn shell_with(answers: &'static [(i32, &'static str)]) -> impl Fn(&Px) {
    move |px: &Px| {
        shell_tree(px);
        for (i, (rc, a)) in answers.iter().enumerate() {
            px.respond(i + 1, *rc, None, a);
        }
    }
}

#[test]
fn propose_matches_bash() {
    bashref_test!();
    let sides = compare(
        "draft, apply, redraft, context",
        "",
        &shell_with(&[(0, ANSWER), (0, ANSWER)]),
        &[
            (Mode::Context, "first"),
            draft("first"),
            (Mode::Apply, "first"),
            draft("first"),
            (Mode::Apply, "first"),
            (Mode::Context, "2026-11-06_first.md"),
        ],
    );
    assert_eq!(sides[1].status, 0);
    assert_eq!(sides[2].status, 0);
    assert_eq!(sides[4].status, 1, "no JSON left: {:?}", sides[4]);
}

#[test]
fn failures_match_bash() {
    bashref_test!();
    let shell = |px: &Px| shell_tree(px);
    compare(
        "no task",
        "",
        &shell,
        &[draft("nope"), (Mode::Apply, "nope")],
    );
    compare(
        "ambiguous",
        "",
        &|px: &Px| {
            shell_tree(px);
            px.put("review/2026-11-07_first.md", "x\n");
        },
        &[draft("first"), (Mode::Context, "first")],
    );
    compare(
        "no runner (orphans still cleared)",
        "default_runner=\n",
        &|px: &Px| {
            shell_tree(px);
            px.put("review/gone.proposal", "x\n");
            px.put("review/gone.proposal.json", "{}\n");
            px.put("review/2026-11-06_first.proposal", "kept\n");
        },
        &[draft("first")],
    );
    compare(
        "cooldown",
        "",
        &|px: &Px| {
            shell_tree(px);
            px.put(".auth-cooldown-stub", "");
            support::sched::set_mtime(
                &px.path(".auth-cooldown-stub"),
                support::sched::fresh_mtime(),
            );
        },
        &[draft("first")],
    );
    compare(
        "cooldown lapsed",
        "auth_cooldown_min=5\n",
        &|px: &Px| {
            shell_tree(px);
            px.respond(1, 0, None, ANSWER);
            px.put(".auth-cooldown-stub", "");
            support::sched::set_mtime(
                &px.path(".auth-cooldown-stub"),
                support::sched::lapsed_mtime(3600),
            );
        },
        &[draft("first")],
    );
    compare(
        "unusable provider",
        "",
        &|px: &Px| {
            shell_tree(px);
            let t = String::from_utf8(px.read("review/2026-11-06_first.md")).unwrap();
            px.put(
                "review/2026-11-06_first.md",
                format!("## Runner\nGhost\n\n{t}"),
            );
        },
        &[draft("first")],
    );
    let sides = compare(
        "auth on stdout, auth on stderr, 124, empty, blank, no cause",
        "",
        &|px: &Px| {
            shell_tree(px);
            px.respond(1, 0, None, "STUB-AUTH-FAIL\n");
            px.respond(2, 1, Some("STUB-AUTH-FAIL"), ANSWER);
            px.respond(3, 124, None, ANSWER);
            px.respond(4, 3, None, "");
            px.respond(5, 0, None, " \t\n\x0b\x0c\r\n");
            px.respond(6, 0, None, "no blocks here\n");
        },
        &[
            draft("first"),
            draft("first"),
            draft("first"),
            draft("first"),
            draft("first"),
            draft("first"),
        ],
    );
    let lines: Vec<String> = sides.iter().map(Side::err).collect();
    assert!(lines[0].contains("auth failure on runner 'stub'"));
    assert!(lines[1].contains("auth failure on runner 'stub'"));
    assert!(lines[2].contains("no answer within 10m"));
    assert!(lines[3].contains("empty answer (exit 3)"));
    assert!(lines[4].contains("empty answer (exit 0)"));
    assert!(lines[5].ends_with("ai-propose: unusable answer, no proposal for 2026-11-06_first\n"));
    assert!(sides.iter().all(|s| s.status == 1));
    compare_with(
        "non-UTF-8 answer",
        "",
        &|px: &Px| {
            shell_tree(px);
            let mut a = ANSWER.as_bytes().to_vec();
            a.extend_from_slice(b"\xff\xfe\n");
            px.respond(1, 0, None, a);
        },
        &[draft("first")],
        Masks::Traceback,
    );
    compare(
        "apply with no JSON, apply of a missing proposal's JSON",
        "",
        &shell,
        &[(Mode::Apply, "first")],
    );
}

#[test]
fn timeout_and_model_match_bash() {
    bashref_test!();
    for (raw, secs) in [
        ("", "600"),
        ("0", "600"),
        ("00", "0"),
        ("007", "420"),
        ("3", "180"),
        ("010", "480"),
        ("abc", "600"),
        ("1x", "600"),
    ] {
        let sides = compare(
            &format!("propose_timeout_min={raw:?}"),
            &format!("propose_timeout_min={raw}\n"),
            &shell_with(&[(124, ""), (0, ANSWER)]),
            &[draft("first"), draft("first")],
        );
        assert_eq!(sides[1].calls[0].args[2], secs, "{raw}");
        assert_eq!(sides[1].status, 0);
    }
    let sides = compare(
        "task model, default model",
        "default_model=dflt\n",
        &|px: &Px| {
            shell_tree(px);
            px.respond(1, 0, None, ANSWER);
            px.respond(2, 0, None, ANSWER);
            px.put(
                "review/2026-11-06_big.md",
                "## Model\n big \n\n## Brief\nnone\n",
            );
        },
        &[draft("big"), draft("first")],
    );
    assert_eq!(sides[1].calls[0].args[0], "stub-large");
    assert_eq!(sides[1].calls[1].args[0], "dflt");
}

/// `08` is not octal: bash's arithmetic fails, `ai_run` never runs, and
/// the empty captures read as an empty answer (exit 1).
#[test]
fn invalid_octal_timeout_matches_bash() {
    bashref_test!();
    let sides = compare(
        "propose_timeout_min=08",
        "propose_timeout_min=08\n",
        &shell_with(&[(0, ANSWER)]),
        &[draft("first")],
    );
    assert_eq!(sides[0].status, 1);
    assert!(sides[0].calls.is_empty());
    assert!(sides[0].err().contains("08: value too great for base"));
    assert!(
        sides[0]
            .err()
            .ends_with("empty answer (exit 1), no proposal for 2026-11-06_first\n")
    );
}

/// A NUL in the task is dropped by `$(context)` with bash's warning; a
/// `## Brief` line that is not UTF-8 is compared as bytes.
#[test]
fn nul_and_byte_briefs_match_bash() {
    bashref_test!();
    let sides = compare(
        "NUL in the task",
        "",
        &|px: &Px| {
            shell_tree(px);
            px.respond(1, 0, None, ANSWER);
            let mut t = px.read("review/2026-11-06_first.md");
            t.extend_from_slice(b"\nnul\x00here\n");
            px.put("review/2026-11-06_first.md", &t);
        },
        &[(Mode::Context, "first"), draft("first")],
    );
    assert!(sides[0].err().contains("ignored null byte"));
    let sides = compare(
        "byte briefs",
        "",
        &|px: &Px| {
            shell_tree(px);
            px.put("review/2026-11-06_first.md", b"## Brief\n\xff\n");
            px.put("inbox/2026-11-06_a.md", b"## Brief\n \xff\t\n");
            px.put("inbox/2026-11-06_b.md", b"## Brief\n\xfe\n");
            px.put("inbox/2026-11-06_c.md", "## Brief\n\u{fffd}\n");
        },
        &[(Mode::Context, "first")],
    );
    let heads: Vec<String> = sides[0]
        .out()
        .lines()
        .filter(|l| l.starts_with("=== PENDING"))
        .map(str::to_owned)
        .collect();
    assert_eq!(heads.len(), 1, "{heads:?}");
    assert!(heads[0].contains("2026-11-06_a.md"));
}

/// Review Focus, hostile targets: two pending tasks with one basename in
/// `backlog-for-review/` and `inbox/`, and a sibling sharing the review
/// task's own basename. The later path in the files list wins.
#[test]
fn duplicate_basenames_match_bash() {
    bashref_test!();
    let sides = compare(
        "duplicate basenames",
        "",
        &|px: &Px| {
            shell_tree(px);
            let b = support::propose::brief(px);
            for rel in [
                "backlog-for-review/2026-11-06_dup.md",
                "inbox/2026-11-06_dup.md",
            ] {
                px.put(rel, format!("## Brief\n{b}\n\n## Tasks\n- dup step\n"));
            }
            px.put(
                "inbox/2026-11-06_first.md",
                format!("## Brief\n{b}\n\n## Tasks\n- twin step\n"),
            );
            px.respond(
                1,
                0,
                None,
                "===CAUSE===\ncategory: bad-criterion\nx\n\
                 ===EDIT 2026-11-06_dup.md===\n---OLD---\n- dup step\n---NEW---\n- fixed step\n===END EDIT===\n\
                 ===EDIT 2026-11-06_first.md===\n---OLD---\n- dup line\n- dup line\n---NEW---\n- one line\n===END EDIT===\n\
                 ===EDIT 2026-11-06_first.md===\n---OLD---\n- twin step\n---NEW---\n- twin fixed\n===END EDIT===\n\
                 ===EDIT  2026-11-06_dup.md  ===\n---OLD---\n- nothing\n---NEW---\n- x\n===END EDIT===\n\
                 ===EDIT ===\n---OLD---\nx\n---NEW---\ny\n===END EDIT===\n===END===\n",
            );
        },
        &[draft("first"), (Mode::Apply, "first")],
    );
    assert_eq!(sides[1].status, 0, "{:?}", sides[1]);
    let tree = &sides[1].tree;
    let has = |k: &str, t: &str| String::from_utf8_lossy(&tree[k].0.0).contains(t);
    assert!(has("inbox/2026-11-06_dup.md", "- fixed step"));
    assert!(has("backlog-for-review/2026-11-06_dup.md", "- dup step"));
    assert!(has("inbox/2026-11-06_first.md", "- twin fixed"));
    assert!(has("review/2026-11-06_first.md", "- dup line\n- dup line"));
}

/// Cases only an ordinary user can hit (root ignores modes): an unreadable
/// report and an unreadable task under `--context`, and an orphan that
/// cannot be removed. stdout, status, calls and the tree are compared;
/// stderr is bash's tool messages against Rust's one line (both non-empty).
#[test]
fn propose_nonroot_matches_bash() {
    bashref_test!();
    if support::sched::is_root() {
        eprintln!("skipped: running as root, modes are ignored");
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let chmod = |px: &Px, rel: &str, m: u32| {
        fs::set_permissions(px.path(rel), fs::Permissions::from_mode(m)).unwrap();
    };
    type Case = (&'static str, &'static str, Mode, u32);
    let cases: [Case; 3] = [
        (
            "unreadable report",
            "done/2026-11-08_2026-11-06_first.md",
            Mode::Context,
            0,
        ),
        (
            "unreadable task",
            "review/2026-11-06_first.md",
            Mode::Context,
            0,
        ),
        ("orphan not removable", "review", Mode::Draft, 0o555),
    ];
    for (name, rel, mode, m) in cases {
        let prepare = |px: &Px| {
            shell_tree(px);
            px.respond(1, 0, None, ANSWER);
            px.put("done/2026-11-08_2026-11-06_first.md", "report\n");
            px.put("review/gone.proposal", "x\n");
            chmod(px, rel, m);
        };
        let (bx, rx) = twins("", &prepare);
        let mut b = bash_side(&bx, mode, "first");
        let mut r = rust_side(&rx, mode, "first");
        for px in [&bx, &rx] {
            chmod(px, rel, 0o644);
            chmod(px, "review", 0o755);
        }
        assert!(!b.stderr.0.is_empty() && !r.stderr.0.is_empty(), "{name}");
        eprintln!("{name}: bash stderr:\n{}rust stderr:\n{}", b.err(), r.err());
        b.stderr = Bytes(Vec::new());
        r.stderr = Bytes(Vec::new());
        // The tree was read with the modes still set; compare as read.
        same(&r, &b, name);
    }
}

#[test]
fn orphans_match_bash() {
    bashref_test!();
    let sides = compare(
        "orphans",
        "",
        &|px: &Px| {
            shell_tree(px);
            px.respond(1, 0, None, ANSWER);
            for n in [
                "review/gone.proposal",
                "review/gone.proposal.json",
                "review/x.json.proposal",
                "review/.hidden.proposal",
                "review/kept.proposal.json",
                "review/kept.md",
                "review/a.proposal.json.proposal",
            ] {
                px.put(n, "x\n");
            }
            fs::create_dir_all(px.path("review/dir.proposal")).unwrap();
        },
        &[
            (Mode::Context, "first"),
            (Mode::Apply, "first"),
            draft("first"),
        ],
    );
    let left: Vec<&String> = sides[2]
        .tree
        .keys()
        .filter(|k| k.starts_with("review/"))
        .collect();
    assert!(
        sides[1].tree.contains_key("review/gone.proposal"),
        "apply clears nothing"
    );
    assert!(
        !left.iter().any(|k| k.starts_with("review/gone")),
        "{left:?}"
    );
    assert!(
        left.iter().any(|k| *k == "review/kept.proposal.json"),
        "{left:?}"
    );
    assert!(
        left.iter().any(|k| *k == "review/.hidden.proposal"),
        "{left:?}"
    );
}

/// Ten siblings over `inbox/` and `backlog-for-review/` (eight are kept,
/// sorted by full path), others of another brief, a dotfile, a symlink,
/// a non-`.md` file, a brief line with spaces around it.
#[test]
fn siblings_and_report_match_bash() {
    bashref_test!();
    let prepare = |px: &Px| {
        shell_tree(px);
        px.respond(1, 0, None, ANSWER);
        let b = support::propose::brief(px);
        for (i, dir) in [
            "inbox",
            "backlog-for-review",
            "inbox",
            "backlog-for-review",
            "inbox",
            "inbox",
            "backlog-for-review",
            "inbox",
            "backlog-for-review",
            "inbox",
        ]
        .iter()
        .enumerate()
        {
            px.put(
                &format!("{dir}/2026-11-0{}_sib{i}.md", i % 3),
                format!("## Project\ndemo\n## Brief\n\n  \t{b} \n\n## Tasks\n- step {i}\n"),
            );
        }
        px.put("inbox/.2026-11-06_dot.md", format!("## Brief\n{b}\n"));
        px.put("inbox/2026-11-06_txt.txt", format!("## Brief\n{b}\n"));
        px.put("backlog-for-review/2026-11-06_else.md", "## Brief\nelse\n");
        std::os::unix::fs::symlink(
            px.path("inbox/2026-11-06_second.md"),
            px.path("inbox/2026-11-06_link.md"),
        )
        .unwrap();
        // Reports: the last by name of `*_<task>.md`, never `.task.md`.
        for (n, body) in [
            ("done/2026-11-06_10-00_2026-11-06_first.md", "old report\n"),
            ("done/2026-11-08_10-00_2026-11-06_first.md", "new report\n"),
            ("done/2026-11-09_10-00_2026-11-06_first.task.md", "task\n"),
            ("done/2026-11-09_2026-11-06_first.md.bak", "bak\n"),
            ("done/2026-11-07_2026-11-06_firstx.md", "x\n"),
            ("done/zz2026-11-06_first.md", "no underscore\n"),
        ] {
            px.put(n, body);
        }
    };
    let sides = compare(
        "siblings and report",
        "",
        &prepare,
        &[(Mode::Context, "first"), draft("first")],
    );
    let ctx = sides[0].out();
    let heads: Vec<&str> = ctx
        .lines()
        .filter(|l| l.starts_with("=== PENDING TASK"))
        .collect();
    assert_eq!(heads.len(), 8, "{heads:?}");
    assert!(heads[0].contains("(in backlog-for-review/)"), "{heads:?}");
    assert!(ctx.contains("new report") && !ctx.contains("old report"));
    assert!(
        sides[1].calls[0]
            .prompt
            .0
            .starts_with(b"FIX PROPOSAL MODE.")
    );
    compare(
        "no brief: no siblings",
        "",
        &|px: &Px| {
            prepare(px);
            px.put(
                "review/2026-11-06_first.md",
                "## Brief\n \n## Project\ndemo\n",
            );
        },
        &[(Mode::Context, "first")],
    );
}

/// Every cap cut inside `é`: the task (`tail -c 40000`), the report
/// (8000) and a sibling (12000). `--context` and the proposal keep bytes;
/// the prompt is lossy on both sides of the call.
#[test]
fn caps_match_bash() {
    bashref_test!();
    let sides = compare_with(
        "caps",
        "",
        &|px: &Px| {
            shell_tree(px);
            px.respond(1, 0, None, ANSWER);
            let b = support::propose::brief(px);
            let first = String::from_utf8(px.read("review/2026-11-06_first.md")).unwrap();
            // 40000 bytes from the end falls on the second byte of an é.
            let pad = "é".repeat(30000);
            let task = format!("{pad}\n{first}");
            let tail_at = task.len() - 40000;
            assert!(!task.is_char_boundary(tail_at), "cut not inside é");
            px.put("review/2026-11-06_first.md", task);
            px.put(
                "done/2026-11-08_2026-11-06_first.md",
                format!("{}x", "é".repeat(5000)),
            );
            px.put(
                "inbox/2026-11-06_big.md",
                format!("## Brief\n{b}\n{}", "é".repeat(7000)),
            );
            // Exactly at each cap: not cut.
            px.put(
                "inbox/2026-11-06_exact.md",
                format!("## Brief\n{b}\n{}", "a".repeat(12000 - b.len() - 10)),
            );
        },
        &[(Mode::Context, "first"), draft("first")],
        Masks::LossyPrompt,
    )
    .remove(0);
    let cuts = String::from_utf8_lossy(&sides.stdout.0)
        .lines()
        .filter(|l| l.starts_with("[... first "))
        .count();
    assert_eq!(cuts, 3);
}

/// Slugs and task names are `find -name` patterns.
#[test]
fn glob_slugs_match_bash() {
    bashref_test!();
    let prepare = |px: &Px| {
        shell_tree(px);
        for i in 1..=4 {
            px.respond(i, 0, None, ANSWER);
        }
        px.put("review/a[1]*.md", "## Brief\nx\n");
        px.put("review/2026-11-06_a1z.md", "## Brief\nx\n");
        px.put("review/2026-11-06_b[x].md", "## Brief\nx\n");
        px.put("done/2026-11-08_2026-11-06_bx.md", "glob report\n");
        px.put("done/2026-11-09_2026-11-06_b[x].md", "literal report\n");
        px.put("review/.md", "## Brief\nx\n");
        px.put("review/nounder.md", "## Brief\nx\n");
    };
    let sides = compare(
        "glob slugs",
        "",
        &prepare,
        &[
            (Mode::Context, "a[1]*"),
            (Mode::Context, "b?x?"),
            draft("b?x?"),
            (Mode::Context, ".md"),
            (Mode::Context, "/"),
            (Mode::Context, "dir/nounder.md"),
            draft("nounder"),
            (Mode::Apply, "nounder"),
            (Mode::Context, "*"),
        ],
    );
    assert!(sides[0].out().contains("=== TASK FILE: 2026-11-06_a1z.md "));
    assert!(
        sides[1]
            .out()
            .contains("=== TASK FILE: 2026-11-06_b[x].md ")
    );
    assert!(sides[1].out().contains("glob report"));
    assert_eq!(sides[2].status, 0);
    assert!(sides[3].out().contains("=== TASK FILE: .md "));
    assert_eq!(sides[4].status, 1);
    assert!(sides[5].out().contains("=== TASK FILE: nounder.md "));
    assert!(sides[7].err().contains("no checked edits for nounder"));
    assert!(sides[8].err().contains("ambiguous"));
}

/// Review Focus: a task file changed between draft and apply.
#[test]
fn apply_refuses_changed_files_like_bash() {
    bashref_test!();
    type Change = fn(&Px);
    let cases: [(&str, Change); 3] = [
        ("sibling claimed into run/", |px| {
            fs::rename(
                px.path("inbox/2026-11-06_second.md"),
                px.path("run/2026-11-06_second.md"),
            )
            .unwrap();
        }),
        ("sibling deleted", |px| {
            fs::remove_file(px.path("inbox/2026-11-06_second.md")).unwrap();
        }),
        ("task edited", |px| {
            let p = "review/2026-11-06_first.md";
            let t = String::from_utf8(px.read(p)).unwrap();
            px.put(p, t.replace("prints 32 names", "prints 33 names"));
        }),
    ];
    for (name, change) in cases {
        // Drafted on each side by its own engine, changed, then applied.
        let (bx, rx) = twins("", &shell_with(&[(0, ANSWER)]));
        let b0 = bash_side(&bx, Mode::Draft, "first");
        let r0 = rust_side(&rx, Mode::Draft, "first");
        assert_eq!(r0, b0, "{name}: draft");
        change(&bx);
        change(&rx);
        let mut b = bash_side(&bx, Mode::Apply, "first");
        let mut r = rust_side(&rx, Mode::Apply, "first");
        // A deleted target is a Python FileNotFoundError (widened Ruling 1).
        mask_traceback(&mut b);
        mask_traceback(&mut r);
        same(&r, &b, &format!("{name}: apply"));
        assert_eq!(r.status, 1, "{name}");
        assert!(rx.path("review/2026-11-06_first.proposal.json").exists());
    }
}

/// Bash drafts, Rust applies; Rust drafts, bash applies.
#[test]
fn proposals_interoperate() {
    bashref_test!();
    let (bx, rx) = twins("", &shell_with(&[(0, ANSWER)]));
    bash_side(&bx, Mode::Draft, "first");
    rust_side(&rx, Mode::Draft, "first");
    let r = rust_side(&bx, Mode::Apply, "first");
    let b = bash_side(&rx, Mode::Apply, "first");
    assert_eq!((r.status, b.status), (0, 0));
    assert_eq!(r.stdout, b.stdout);
    assert_eq!(r.tree, b.tree);
}
