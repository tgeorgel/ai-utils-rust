//! `scheduled::jobs_run` == bash `ai-scheduled` for the planner kind.
//!
//! Each case builds twin fixtures from one setup (`support::sched`). Bash
//! runs its invocations in order on one, `jobs_run` on the other at the
//! instant of the bash `date` shim; stdout, stderr, the exit status, the
//! notifications, the provider calls, the mails, every file and directory
//! under `tasks/` and the journal must be equal. Bash runs from an empty
//! working directory (see `bash_side`).
#[macro_use]
mod support;

use pretty_assertions::assert_eq;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, SystemTime};
use support::launcher::Fixture;
use support::sched::{
    Inv, Side, bash_side, compare, fixed_now, fresh, job, one, one_stderr_differs, put, rust_side,
    serial, set_mtime, twins,
};

const MAIL: &str = "agent_mail_to=op@example.test\n";

fn planner(extra: &str, body: &str) -> String {
    format!("## Kind: planner\n## Schedule: daily\n{extra}\n{body}")
}

fn stub(slug: &str) -> String {
    format!(
        "===SUGGESTION===\nslug: {slug}\nproject: demo\nkind: same-project\n---\n# Title {slug}\n\n## Project\ndemo\n\nDo it.\n===END===\n"
    )
}

/// A fixed instant, a day before the shim's: every done file's mtime is
/// set from it, alike on both twins.
fn base() -> SystemTime {
    SystemTime::from(fixed_now()) - Duration::from_secs(86_400)
}

/// The populated tree of the prompt matrix: 20 done files with mixed
/// Summary sections, most at one instant; two project files; every queue
/// with a task, a non-`.md` file and a `.md` directory; `review/`.
fn populate(fx: &Fixture) {
    let summaries = [
        "# T\n\n## Summary\nDid the thing.\n\n## Details\nmore\n",
        "# T\nno summary here\n",
        "## Summary of results\nprefix match\n## Summary again\nkept\n## End\nx\n",
        "## Summary\ntrailing blanks\n\n\n\n",
        "## Summary\n",
        "##Summary\nnot a heading\n",
        "  ## Summary\nindented\n",
        "## Summary\r\ncrlf\r\n## Next\r\n",
    ];
    for i in 0..20 {
        let name = if i % 7 == 3 {
            format!("2026-12-0{}_task-{i:02}.task.md", i % 9 + 1)
        } else {
            format!("2026-12-0{}_task-{i:02}.md", i % 9 + 1)
        };
        let rel = format!("done/{name}");
        put(fx, &rel, summaries[i % summaries.len()]);
        // 14 share one instant (ties), the others are spread out.
        let t = if i < 14 {
            base()
        } else {
            base() + Duration::from_secs(10 * (i as u64 - 13))
        };
        set_mtime(&fx.tasks().join(rel), t);
    }
    put(fx, "done/.hidden.md", "## Summary\nhidden\n");
    put(fx, "done/notes.txt", "x\n");
    put(
        fx,
        "projects/demo.md",
        "# demo\n\n## Relationships\n- mirror → other\n\n",
    );
    put(fx, "projects/other.md", "# other $HOME `x`\n");
    put(fx, "projects/README.txt", "not a project\n");
    for q in [
        "inbox",
        "backlog",
        "backlog-for-review",
        "suggestions",
        "run",
    ] {
        put(fx, &format!("{q}/b-{q}.md"), "x\n");
        put(fx, &format!("{q}/a-{q}.md"), "x\n");
        put(fx, &format!("{q}/skip.txt"), "x\n");
        std::fs::create_dir_all(fx.tasks().join(format!("{q}/dir.md"))).unwrap();
    }
    put(fx, "review/failed-one.md", "x\n");
    put(fx, "review/failed-one.proposal", "x\n");
}

/// The jobs of the prompt matrix: plain and agent (propose, act), with no
/// project, a project with a file, a project with none (all files), with
/// and without memory.
fn matrix_jobs(fx: &Fixture) {
    for (proj, p) in [
        ("", "n"),
        ("## Project: demo extra\n", "p"),
        ("## Project: ghost\n", "g"),
    ] {
        job(
            fx,
            &format!("plain-{p}.md"),
            &planner(proj, "Plan $HOME.\n\n"),
        );
        for perm in ["propose", "act"] {
            for mem in [false, true] {
                let slug = format!("a-{perm}-{p}-{}", u8::from(mem));
                let head = format!("{proj}## Agent: ops\n## Permission: {perm}\n");
                job(fx, &format!("{slug}.md"), &planner(&head, "Plan.\n"));
                if mem {
                    put(
                        fx,
                        &format!("scheduled/.state/{slug}.memory.md"),
                        "2026-12-01 10:00 | perm=propose | signal=yes | stubs=x\n",
                    );
                }
            }
        }
    }
}

/// `compare` without the inbox assertion: the populated tree has an
/// `inbox/` of its own (listed, never written).
fn compare_with_inbox(
    name: &str,
    extra: &str,
    prepare: &dyn Fn(&Fixture),
    invs: &[Inv],
) -> Vec<Side> {
    let (bx, rx, cfg) = twins(extra, prepare);
    invs.iter()
        .enumerate()
        .map(|(i, inv)| {
            let bash = bash_side(&bx, inv);
            let (rust, _) = rust_side(&rx, &cfg, inv);
            assert_eq!(rust, bash, "{name} #{i} {inv:?}");
            assert!(rust.calls.is_empty());
            rust
        })
        .collect()
}

#[test]
fn planner_prompt_matches_bash() {
    bashref_test!();
    let _s = serial();
    let show = Inv {
        force: true,
        ..Inv::show_prompt()
    };
    let dry = Inv {
        force: true,
        ..Inv::dry_run()
    };
    // An empty tree: every context reads its placeholder.
    let v = compare("empty tree", MAIL, &matrix_jobs, &[show, dry]);
    assert!(v[0].stdout.contains(
        "--- RECENT COMPLETED WORK (last ~15 by mtime, filename + ## Summary) ---\n(none)\n"
    ));
    assert!(v[0].stdout.contains("(no project files)"));
    assert!(v[0].stdout.contains("(queues empty)"));
    assert!(v[0].stdout.contains("(no failed tasks)"));

    // The populated tree, plain and agent, with the cap printed raw.
    for extra in [
        MAIL.to_owned(),
        format!("{MAIL}plan_ahead_max=07\n"),
        format!("{MAIL}plan_ahead_max=abc\n"),
    ] {
        let v = compare_with_inbox(
            "populated",
            &extra,
            &|fx| {
                populate(fx);
                matrix_jobs(fx);
            },
            &[show, dry],
        );
        // The contexts are really filled: 15 done entries per prompt (the
        // ties among them in name order), the summaries, the queues.
        let first = &v[0].stdout[..v[0].stdout.find("----- END PROMPT").unwrap()];
        assert_eq!(first.matches("\n### 2026-12-0").count(), 15, "{first}");
        assert!(first.contains("## Summary of results\nprefix match\n## Summary again\nkept\n\n"));
        assert!(first.contains("- a-inbox.md\n- b-inbox.md\n- a-backlog.md\n"));
        assert!(first.contains("--- FAILED TASKS awaiting a rethink ---\n- failed-one.md\n"));
    }

    // A dangling link in done/ takes a slot of the 15 and is then skipped.
    compare(
        "dangling done link",
        MAIL,
        &|fx| {
            for i in 0..16 {
                let rel = format!("done/t{i:02}.md");
                put(fx, &rel, "## Summary\ns\n");
                set_mtime(&fx.tasks().join(rel), base());
            }
            std::os::unix::fs::symlink(
                fx.tasks().join("done/gone"),
                fx.tasks().join("done/a-link.md"),
            )
            .unwrap();
            job(fx, "p.md", &planner("", "P\n"));
        },
        &[show],
    );
}

/// Measures two `ls -t` readings the matrix cannot see.
///
/// - nullglob (l.933) on and no `done/*.md` entry: bash runs a bare
///   `ls -t`, so it summarises the working directory's files.
/// - A `.md` directory in `done/`: `ls` prints its entries as bare names
///   (no cwd listing), and bash's `[ -f ]` and awk read each against the
///   cwd, so only a cwd file sharing a name with one of them (`inner.md`
///   here) is summarised.
///
/// Rust never reads the cwd (a recorded departure): the sides are equal
/// once bash's cwd entries are taken out.
/// - A live symlink in `done/` is sorted by its own mtime, not its
///   target's (`ls -t` reads the link).
#[test]
fn planner_done_listing_matches_bash() {
    bashref_test!();
    let _s = serial();
    let show = Inv {
        force: true,
        ..Inv::show_prompt()
    };
    let from_cwd = |fx: &Fixture, name: &str| {
        let cwd = fx.root().join("cwd");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(cwd.join(name), "## Summary\nfrom cwd\n").unwrap();
    };
    for (name, prepare, cwd_block, rust_block) in [
        (
            "empty done/",
            &(|fx: &Fixture| {
                from_cwd(fx, "stray.md");
                put(fx, "done/notes.txt", "x\n");
            }) as &dyn Fn(&Fixture),
            "### stray.md\n## Summary\nfrom cwd\n\n",
            "(none)",
        ),
        (
            "md directory in done/: an entry name read against the cwd",
            &|fx: &Fixture| {
                from_cwd(fx, "inner.md");
                put(fx, "done/x.md", "## Summary\nreal\n");
                put(fx, "done/dir.md/inner.md", "## Summary\nnested\n");
            },
            "### inner.md\n## Summary\nfrom cwd\n\n",
            "",
        ),
    ] {
        let (bx, rx, cfg) = twins(MAIL, &|fx| {
            prepare(fx);
            job(fx, "p.md", &planner("", "P\n"));
        });
        let mut bash = bash_side(&bx, &show);
        let (rust, _) = rust_side(&rx, &cfg, &show);
        assert!(bash.stdout.contains(cwd_block), "{name}: {}", bash.stdout);
        let marker = "--- PROJECT FILES";
        let at = bash.stdout.find(marker).unwrap();
        let head = bash.stdout[..at].replacen(cwd_block, rust_block, 1);
        bash.stdout = format!("{head}{}", &bash.stdout[at..]);
        assert_eq!(rust, bash, "{name}");
    }

    // A live link: 16 files at base(), a link made now to a target older
    // than all of them.
    let v = compare(
        "live done link",
        MAIL,
        &|fx| {
            for i in 0..16 {
                let rel = format!("done/t{i:02}.md");
                put(fx, &rel, "## Summary\ns\n");
                set_mtime(&fx.tasks().join(rel), base());
            }
            let target = fx.root().join("old-target.md");
            std::fs::write(&target, "## Summary\nlinked\n").unwrap();
            set_mtime(&target, base() - Duration::from_secs(3600));
            std::os::unix::fs::symlink(&target, fx.tasks().join("done/a-link.md")).unwrap();
            job(fx, "p.md", &planner("", "P\n"));
        },
        &[show],
    );
    assert!(
        v[0].stdout
            .contains("---\n### a-link.md\n## Summary\nlinked\n\n### t00.md"),
        "{}",
        v[0].stdout
    );
}

#[test]
fn planner_matches_bash() {
    bashref_test!();
    let _s = serial();
    let plain = |fx: &Fixture| {
        put(fx, "projects/demo.md", "# demo\n");
        job(
            fx,
            "p.md",
            &planner("## Project: demo\n## Model: big\n", "Plan.\n"),
        );
    };
    let agent = |fx: &Fixture| {
        put(fx, "projects/demo.md", "# demo\n");
        job(
            fx,
            "p.md",
            &planner(
                "## Project: demo\n## Agent: ops\n## Permission: propose\n",
                "Plan.\n",
            ),
        );
    };
    let three = format!("Ranked:\n{}{}{}", stub("one"), stub("two"), stub("three"));
    let refused = format!("{}{}{}", stub("one"), stub("taken"), stub("three"));
    let odd = format!(
        "{}{}===SUGGESTION===\n===END===\n===SUGGESTION=== trailing\nslug: prefixed\n---\nbody\n===END===\n===SUGGESTION===\nslug: no-body\n---\n \n===END===\n===SUGGESTION===\nproject: demo\n---\nno slug\n===END===\n===SUGGESTION===\nslug: open-ended\n---\nto the end\n",
        stub("../x"),
        stub("a/b")
    );
    for (name, extra, text) in [
        ("NONE", MAIL.to_owned(), "NONE\n".to_owned()),
        (
            "NONE among prose",
            MAIL.to_owned(),
            "I looked.\nNONE\n".to_owned(),
        ),
        ("NONE trailing space", MAIL.to_owned(), "NONE \n".to_owned()),
        ("three stubs", MAIL.to_owned(), three.clone()),
        (
            "over the cap",
            format!("{MAIL}plan_ahead_max=2\n"),
            format!("{three}{}", stub("four")),
        ),
        (
            "cap zero",
            format!("{MAIL}plan_ahead_max=0\n"),
            three.clone(),
        ),
        (
            "refused stub",
            format!("{MAIL}plan_ahead_max=2\n"),
            format!("{refused}{}", stub("four")),
        ),
        (
            "odd stubs",
            format!("{MAIL}plan_ahead_max=20\n"),
            odd.clone(),
        ),
        (
            "prose only",
            MAIL.to_owned(),
            "Just prose, no blocks.\n".to_owned(),
        ),
    ] {
        for (who, prep) in [("plain", &plain as &dyn Fn(&Fixture)), ("agent", &agent)] {
            let s = one(&format!("{name} {who}"), &extra, &|fx| {
                prep(fx);
                put(fx, "backlog/taken.md", "x\n");
                fx.respond(1, 0, None, &text);
            });
            assert!(
                s.tree.contains_key("scheduled/.state/p.run"),
                "{name} {who}"
            );
        }
    }

    // auth, 124, empty: nothing stamped.
    for (name, rc, err, text) in [
        ("auth", 1, Some("STUB-AUTH-FAIL"), ""),
        ("auth in stdout", 0, None, "STUB-AUTH-FAIL\n"),
        ("124", 124, None, ""),
        ("124 with text", 124, None, "NONE\n"),
        ("empty", 0, None, "\n\n"),
        ("rc 3 empty", 3, None, ""),
    ] {
        for (who, prep) in [("plain", &plain as &dyn Fn(&Fixture)), ("agent", &agent)] {
            let s = one(&format!("{name} {who}"), MAIL, &|fx| {
                prep(fx);
                fx.respond(1, rc, err, text);
            });
            assert!(
                !s.tree.contains_key("scheduled/.state/p.run"),
                "{name} {who}"
            );
        }
    }

    // A read agent is skipped before the cooldown, and on a dry run.
    let s = compare(
        "read agent",
        MAIL,
        &|fx| {
            job(
                fx,
                "p.md",
                &planner("## Agent: ops\n## Permission: read\n", "P\n"),
            );
            fresh(fx, ".auth-cooldown-fake");
        },
        &[Inv::force(), Inv::show_prompt()],
    );
    assert!(s.iter().all(|s| s.calls.is_empty()));
    // Cooldown: skipped, nothing stamped.
    one("cooldown", MAIL, &|fx| {
        plain(fx);
        fresh(fx, ".auth-cooldown-fake");
    });
    // A provider that cannot be loaded at call time is caught by the loop
    // first; a dry run calls nothing.
    compare("dry run", MAIL, &|fx| plain(fx), &[Inv::dry_run()]);

    // A non-numeric cap never caps: bash's `[` prints one stderr line per
    // stub (masked: a recorded departure), Rust none.
    let (bx, rx, cfg) = twins(&format!("{MAIL}plan_ahead_max=abc\n"), &|fx| {
        agent(fx);
        fx.respond(1, 0, None, &three);
    });
    let mut bash = bash_side(&bx, &Inv::force());
    let (rust, _) = rust_side(&rx, &cfg, &Inv::force());
    let (masked, kept): (Vec<&str>, Vec<&str>) = bash
        .stderr
        .lines()
        .partition(|l| l.ends_with("[: abc: integer expression expected"));
    assert_eq!(masked.len(), 3, "{}", bash.stderr);
    bash.stderr = kept.iter().map(|l| format!("{l}\n")).collect();
    assert_eq!(rust, bash, "plan_ahead_max=abc");
    assert!(
        rust.stdout
            .contains("planner wrote 3 suggestion(s), 0 skipped (cap abc)")
    );
    assert_side_written(&rust, &["one", "two", "three"]);
}

fn assert_side_written(s: &Side, slugs: &[&str]) {
    for slug in slugs {
        assert!(
            s.tree.contains_key(&format!("suggestions/{slug}.md")),
            "{slug}"
        );
    }
}

/// Write failures inside the planner, where bash's errexit is off: an
/// unwritable `.state/` fails the memory append and the stamp. On the
/// `NONE` path the stamp is followed by `return 0`, so no dispatch-failed
/// line; on the stub path the stamp is the subshell's last command. Only
/// an ordinary user can hit them, so `scripts/test-linux` runs this again
/// as nobody.
#[test]
fn planner_nonroot_matches_bash() {
    bashref_test!();
    if support::sched::is_root() {
        eprintln!("skipped: running as root, modes are ignored");
        return;
    }
    let _s = serial();
    let agent = |text: &'static str| {
        move |fx: &Fixture| {
            job(
                fx,
                "p.md",
                &planner("## Agent: ops\n## Permission: propose\n", "P\n"),
            );
            let state = fx.tasks().join("scheduled/.state");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o555)).unwrap();
            fx.respond(1, 0, None, text);
        }
    };
    let s = one_stderr_differs("none, state not writable", MAIL, &agent("NONE\n"));
    assert_eq!(
        s.stdout,
        "ai-scheduled: job 'p': planner proposed nothing worth queueing\n"
    );
    let stubs = "===SUGGESTION===\nslug: one\n---\nbody\n===END===\n";
    let s = one_stderr_differs("stub, state not writable", MAIL, &agent(stubs));
    assert!(
        s.stdout.ends_with(
            "ai-scheduled: job 'p': planner dispatch failed (exit 1) — no state write\n"
        ),
        "{}",
        s.stdout
    );
    assert!(s.tree.contains_key("suggestions/one.md"));
}
