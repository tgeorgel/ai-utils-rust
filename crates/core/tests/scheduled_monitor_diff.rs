//! `scheduled::jobs_run` == bash `ai-scheduled` for the monitor kind.
//!
//! Each case builds twin fixtures from one setup. Bash runs its invocations
//! in order on one, `jobs_run` on the other at the instant of the bash
//! `date` shim. After each invocation stdout, stderr, the exit status, the
//! notifications, the provider calls (prompt, model, workdir, timeout,
//! runner and `PATH`), the mails (bytes), every file and directory under
//! `tasks/` and every file of the journal directory must be equal.
//!
//! The cooldown marker is dated so both clocks agree: bash reads it with
//! `find -mmin` against the wall clock, Rust against the injected instant
//! (`support::sched::{fresh_mtime, lapsed_mtime}`).
#[macro_use]
mod support;

use pretty_assertions::assert_eq;
use std::os::unix::fs::PermissionsExt;
use support::launcher::Fixture;
use support::sched::{
    Inv, MAILER, Side, assert_inbox_absent, bash_side, fixture, fresh_mtime, job, lapsed_mtime,
    rust_side, script_provider, serial, set_mtime,
};

const DAY: &str = "2026-12-06";
const MAIL: &str = "agent_mail_to=op@example.test\nagent_mail_reply_to=op+agent@example.test\n";
const SNAP_NO: &str = "===SNAPSHOT===\nstate\n===END===\n===SIGNAL===\nno\n===END===\n";

/// The fixture config: `default_runner=fake`, `brain_root`, the mailer,
/// then `extra` (the mail lines are not implied).
fn config(fx: &Fixture, extra: &str) -> String {
    fx.config(&format!(
        "default_runner=fake\nbrain_root=$HOME/brain\nagent_mail_cmd=$HOME/fakemail\n{extra}"
    ))
}

/// Twin fixtures, `prepare`d alike; the Rust config text.
fn twins(extra: &str, prepare: &dyn Fn(&Fixture)) -> (Fixture, Fixture, String) {
    let (bx, _) = fixture("");
    let (rx, _) = fixture("");
    config(&bx, extra);
    let cfg = config(&rx, extra);
    prepare(&bx);
    prepare(&rx);
    (bx, rx, cfg)
}

/// Runs `invs` in order on both twins; every pair must be equal. Returns
/// the Rust sides.
fn compare(name: &str, extra: &str, prepare: &dyn Fn(&Fixture), invs: &[Inv]) -> Vec<Side> {
    let (bx, rx, cfg) = twins(extra, prepare);
    invs.iter()
        .enumerate()
        .map(|(i, inv)| {
            let bash = bash_side(&bx, inv);
            let (rust, _) = rust_side(&rx, &cfg, inv);
            assert_eq!(rust, bash, "{name} #{i} {inv:?}");
            assert_inbox_absent(&rust);
            rust
        })
        .collect()
}

fn one(name: &str, extra: &str, prepare: &dyn Fn(&Fixture)) -> Side {
    compare(name, extra, prepare, &[Inv::force()])
        .pop()
        .unwrap()
}

fn monitor(extra: &str, body: &str) -> String {
    format!("## Kind: monitor\n## Schedule: daily\n{extra}\n{body}")
}

fn put(fx: &Fixture, rel: &str, text: &str) {
    let p = fx.tasks().join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn project(fx: &Fixture) {
    put(fx, "projects/demo.md", "# demo\n");
}

fn age(path: &std::path::Path, secs: u64) {
    set_mtime(path, lapsed_mtime(secs));
}

/// A marker active on both sides.
fn fresh(fx: &Fixture, rel: &str) {
    put(fx, rel, "");
    set_mtime(&fx.tasks().join(rel), fresh_mtime());
}

fn failing_mailer(fx: &Fixture, script: &str) {
    let path = fx.root().join("fakemail");
    std::fs::write(
        &path,
        script.replace("$MAIL_LOG", &fx.root().join("mail").to_string_lossy()),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn signal(report: &str, stub: &str) -> String {
    format!("===SNAPSHOT===\nnew state\n===END===\n===SIGNAL===\nyes\n===END===\n{report}{stub}")
}

const REPORT: &str = "===REPORT===\n# Changed\n\nThe thing moved.\n===END===\n";

fn stub(slug: &str) -> String {
    format!(
        "===SUGGESTION===\nslug: {slug}\nproject: demo\nkind: same-project\n---\n# Follow up\n\n## Project\ndemo\n\nDo it.\n===END===\n"
    )
}

/// The job body of the prompt matrix: shell-active characters, a `$prev`
/// that must not be expanded twice, and three trailing blank lines.
const ODD_BODY: &str = "Watch $HOME and `date` and \"quotes\" and $prev.\n\n\n\n";

#[test]
fn monitor_prompt_matches_bash() {
    bashref_test!();
    let _s = serial();
    for mail in [MAIL, ""] {
        let prepare = |fx: &Fixture| {
            project(fx);
            for (proj, p) in [("", "n"), ("## Project: demo extra\n", "p")] {
                // Plain jobs: the byte-identity gate.
                for snap in [false, true] {
                    let slug = format!("plain-{p}-{}", u8::from(snap));
                    job(fx, &format!("{slug}.md"), &monitor(proj, ODD_BODY));
                    if snap {
                        put(
                            fx,
                            &format!("scheduled/.state/{slug}.snapshot.md"),
                            "old $state `x`\n\n",
                        );
                    }
                }
                for perm in ["read", "propose", "act"] {
                    for (routes, r) in [
                        ("", "0"),
                        ("## Routes: message\n", "m"),
                        ("## Routes: Brief\n", "b"),
                        ("## Routes: brief, message\n", "mb"),
                    ] {
                        for mem in [false, true] {
                            let slug = format!("a-{perm}-{r}-{p}-{}", u8::from(mem));
                            let head =
                                format!("{proj}## Agent: ops\n## Permission: {perm}\n{routes}");
                            job(fx, &format!("{slug}.md"), &monitor(&head, ODD_BODY));
                            if mem {
                                put(
                                    fx,
                                    &format!("scheduled/.state/{slug}.memory.md"),
                                    "2026-12-01 10:00 | perm=propose | signal=no | nothing\n",
                                );
                                put(
                                    fx,
                                    &format!("scheduled/.state/{slug}.snapshot.md"),
                                    "prior\n",
                                );
                            }
                        }
                    }
                }
            }
            // An existing but empty snapshot: an empty PREVIOUS SNAPSHOT.
            job(fx, "empty-snap.md", &monitor("", "Body.\n"));
            put(fx, "scheduled/.state/empty-snap.snapshot.md", "");
        };
        let v = compare(
            "prompt matrix",
            mail,
            &prepare,
            &[
                Inv {
                    force: true,
                    ..Inv::show_prompt()
                },
                Inv {
                    force: true,
                    ..Inv::dry_run()
                },
            ],
        );
        assert!(
            v[0].stdout
                .contains("----- PROMPT (job plain-n-0) -----\nMONITOR MODE")
        );
        assert!(v.iter().all(|s| s.calls.is_empty()));
    }

    // The memory/caps readout: `00` lines (no memory), `03` messages.
    compare(
        "config 00/03",
        &format!("{MAIL}agent_memory_lines=00\nagent_messages_max=03\nscheduled_timeout_min=07\n"),
        &|fx| {
            job(
                fx,
                "w.md",
                &monitor(
                    "## Agent: ops\n## Permission: act\n## Routes: message\n## Model: big\n",
                    "B\n",
                ),
            );
            put(fx, "scheduled/.state/w.memory.md", "old line\n");
        },
        &[Inv {
            force: true,
            ..Inv::show_prompt()
        }],
    );
}

/// The CARRY config case through a real run: four messages against a cap
/// written `03`, a `00` memory bound (the ledger trimmed to nothing), and
/// a `07` timeout in the call.
#[test]
fn monitor_config_readout_matches_bash() {
    bashref_test!();
    let _s = serial();
    let msg = |n| format!("===MESSAGE===\nsubject: s{n}\n---\nb\n===END===\n");
    let text = format!("{SNAP_NO}{}{}{}{}", msg(1), msg(2), msg(3), msg(4));
    let s = one(
        "config 00/03 run",
        &format!("{MAIL}agent_memory_lines=00\nagent_messages_max=03\nscheduled_timeout_min=07\n"),
        &|fx| {
            job(
                fx,
                "w.md",
                &monitor(
                    "## Agent: ops\n## Permission: act\n## Routes: message\n## Model: big\n",
                    "B\n",
                ),
            );
            put(fx, "scheduled/.state/w.memory.md", "old line\n");
            fx.respond(1, 0, None, &text);
        },
    );
    assert!(
        s.stdout.contains("message 4 dropped (cap 03)"),
        "{}",
        s.stdout
    );
    assert_eq!(s.mails.len(), 3);
    assert_eq!(s.tree["scheduled/.state/w.memory.md"], "");
    assert_eq!(s.calls[0].args, ["stub-large", "", "420"]);
}

#[test]
fn monitor_matches_bash() {
    bashref_test!();
    let _s = serial();
    let plain = |fx: &Fixture| {
        project(fx);
        job(
            fx,
            "w.md",
            &monitor("## Project: demo\n## Model: big\n", "Watch it.\n"),
        );
    };
    let agent = |fx: &Fixture| {
        project(fx);
        job(
            fx,
            "w.md",
            &monitor(
                "## Project: demo\n## Agent: ops\n## Permission: propose\n## Routes: message, brief\n",
                "Watch it.\n",
            ),
        );
    };

    // First run (no snapshot), then a signal with report and stub against
    // the saved snapshot, then a second signal the same day (the journal
    // file is overwritten), then the stub refused as already present.
    let v = compare(
        "first run, signal, again",
        MAIL,
        &|fx| {
            plain(fx);
            fx.respond(1, 0, None, SNAP_NO);
            fx.respond(2, 0, None, &signal(REPORT, &stub("follow-up")));
            fx.respond(
                3,
                0,
                None,
                &signal("===REPORT===\nsecond\n===END===\n", &stub("follow-up")),
            );
        },
        &[Inv::force(), Inv::force(), Inv::force()],
    );
    assert!(v[0].stdout.contains("no signal — snapshot refreshed"));
    assert_eq!(
        v[2].journal[&format!("monitor-w-{DAY}.md")],
        "second\n",
        "{:?}",
        v[2].journal
    );
    assert!(
        v[2].stdout
            .contains("skip stub 'follow-up' (already in the pipeline)")
    );
    assert_eq!(v[2].calls[2].args, ["stub-large", "", "1800"]);

    // A signal with no report: no journal, no notification; the stub
    // still goes out (refused by slug_exists here: it is in backlog/).
    let s = one("signal no report", MAIL, &|fx| {
        plain(fx);
        put(fx, "backlog/taken.md", "x\n");
        fx.respond(1, 0, None, &signal("", &format!("{}{}", stub("taken"), "")));
    });
    assert!(s.journal.is_empty() && s.notifications.is_empty());
    one("signal stub only", MAIL, &|fx| {
        plain(fx);
        fx.respond(1, 0, None, &signal("", &stub("../x")));
    });

    // auth, 124 (with and without text), empty, and a non-zero status with
    // text (conclusive).
    for (name, rc, err, text) in [
        ("auth", 1, Some("STUB-AUTH-FAIL"), ""),
        ("auth in stdout", 0, None, "STUB-AUTH-FAIL\n"),
        ("124", 124, None, ""),
        ("124 with text", 124, None, SNAP_NO),
        ("empty", 0, None, "\n\n\n"),
        ("rc 3 empty", 3, None, ""),
        ("rc 3 with text", 3, None, SNAP_NO),
    ] {
        for (who, prep) in [("plain", &plain as &dyn Fn(&Fixture)), ("agent", &agent)] {
            one(&format!("{name} {who}"), MAIL, &|fx| {
                prep(fx);
                fx.respond(1, rc, err, text);
            });
        }
    }

    // Cooldown: fresh (skip, also on a dry run), lapsed (runs, the marker
    // is kept), and a non-numeric window (find fails: never active).
    compare(
        "cooldown set",
        MAIL,
        &|fx| {
            plain(fx);
            fresh(fx, ".auth-cooldown-fake");
        },
        &[Inv::force(), Inv::dry_run()],
    );
    for (name, cfg) in [
        ("cooldown lapsed", format!("{MAIL}auth_cooldown_min=5\n")),
        (
            "cooldown non-numeric",
            format!("{MAIL}auth_cooldown_min=abc\n"),
        ),
    ] {
        let s = one(name, &cfg, &|fx| {
            plain(fx);
            put(fx, ".auth-cooldown-fake", "");
            age(&fx.tasks().join(".auth-cooldown-fake"), 600);
            fx.respond(1, 0, None, SNAP_NO);
        });
        assert_eq!(s.calls.len(), 1, "{name}");
        assert!(s.tree.contains_key(".auth-cooldown-fake"), "{name}");
    }

    // Odd answers.
    for (name, text) in [
        (
            "crlf",
            "===SNAPSHOT===\r\nstate\r\n===END===\r\n===SIGNAL===\r\nyes\r\n===END===\r\n".to_owned(),
        ),
        (
            "spaced YES",
            format!("===SNAPSHOT===\ns\n===END===\n===SIGNAL===\n YES \n===END===\n{REPORT}"),
        ),
        (
            "two snapshots",
            "===SNAPSHOT===\nfirst\n===END===\n===SNAPSHOT===\nsecond\n===END===\n===SIGNAL===\nno\n===END===\n".to_owned(),
        ),
        (
            "start inside block",
            "===SNAPSHOT===\na\n===SNAPSHOT===\nb\n===END===\n===SIGNAL===\nno".to_owned(),
        ),
        (
            "report without end",
            "===SIGNAL===\nyes\n===END===\n===REPORT===\n# open\n\nto the end\n\n".to_owned(),
        ),
        (
            "blank snapshot",
            "===SNAPSHOT===\n\n\n===END===\n===SIGNAL===\nno\n===END===\n".to_owned(),
        ),
        ("no blocks at all", "just prose\n".to_owned()),
    ] {
        one(name, MAIL, &|fx| {
            plain(fx);
            put(fx, "scheduled/.state/w.snapshot.md", "kept\n");
            fx.respond(1, 0, None, &text);
        });
    }

    // Odd job slugs: raw for .run, snapshot and journal; the memory path
    // lowercased and stripped of whitespace.
    for (name, raw, memory) in [
        ("Watch.md", "Watch", "watch"),
        ("my job.md", "my job", "myjob"),
        ("x.y.md", "x.y", "x.y"),
    ] {
        let s = one(name, MAIL, &|fx| {
            job(
                fx,
                name,
                &monitor("## Agent: ops\n## Permission: propose\n", "W\n"),
            );
            fx.respond(1, 0, None, &signal(REPORT, ""));
        });
        for k in [
            format!("scheduled/.state/{raw}.run"),
            format!("scheduled/.state/{raw}.snapshot.md"),
            format!("scheduled/.state/{memory}.memory.md"),
        ] {
            assert!(
                s.tree.contains_key(&k),
                "{name}: {k} in {:?}",
                s.tree.keys()
            );
        }
        assert!(
            s.journal.contains_key(&format!("monitor-{raw}-{DAY}.md")),
            "{name}: {:?}",
            s.journal
        );
    }

    // Files the glob does not dispatch: a dotfile and a monitor without
    // `.md` (named in the WARNING line). A directory `d.md` is
    // `directory_job_matches_bash`'s (Task 1: bash's awk warnings there are
    // a recorded stderr departure).
    let s = one("odd files", MAIL, &|fx| {
        job(fx, ".hidden.md", &monitor("", "H\n"));
        job(fx, "stray.txt", &monitor("", "S\n"));
        job(fx, "w.md", &monitor("", "W\n"));
        fx.respond(1, 0, None, SNAP_NO);
    });
    assert_eq!(s.calls.len(), 1);
    assert!(
        s.stdout.contains("WARNING: 'stray.txt' looks like a job"),
        "{}",
        s.stdout
    );

    // A read agent: the stub template is withheld, but a stub it emits on a
    // signal is still written (bash gates the prompt only). A plain job
    // with no project likewise.
    let s = one("read agent stub", MAIL, &|fx| {
        project(fx);
        job(
            fx,
            "w.md",
            &monitor(
                "## Project: demo\n## Agent: ops\n## Permission: read\n## Routes: message\n",
                "W\n",
            ),
        );
        fx.respond(
            1,
            0,
            None,
            &format!(
                "{}===MESSAGE===\nsubject: s\n---\nb\n===END===\n",
                signal(REPORT, &stub("from-read"))
            ),
        );
    });
    assert!(
        s.tree.contains_key("suggestions/from-read.md"),
        "{:?}",
        s.tree
    );
    assert!(
        s.stdout
            .contains("===MESSAGE===/===BRIEF=== blocks refused"),
        "{}",
        s.stdout
    );
    let s = one("no project stub", MAIL, &|fx| {
        job(fx, "w.md", &monitor("", "W\n"));
        fx.respond(1, 0, None, &signal("", &stub("orphan")));
    });
    assert!(s.tree.contains_key("suggestions/orphan.md"), "{:?}", s.tree);

    // The routes through the whole run.
    let routes_text = format!(
        "{}===MESSAGE===\nsubject: [conv-1] draft\n---\nHello\n===END===\n===MESSAGE===\nsubject: two\n---\nagain\n===END===\n===BRIEF===\nslug: demo-topic\n---\n# Brief\nbody\n===END===\n===BRIEF===\nslug: ../../inbox/evil.md\n---\nx\n===END===\n===BRIEF===\nslug: done-one\n---\nx\n===END===\n",
        signal(REPORT, &stub("next"))
    );
    let s = one("routes delivered", MAIL, &|fx| {
        agent(fx);
        put(fx, "briefs/done/done-one-brief.md", "original\n");
        fx.respond(1, 0, None, &routes_text);
    });
    assert_eq!(s.mails.len(), 2);
    assert!(s.tree.contains_key("briefs/demo-topic-brief.md"));
    assert!(s.tree.contains_key("briefs/evil-brief.md"));
    let names: String = [
        "demo-topic",
        "../../inbox/evil.md",
        "done-one",
        ".hidden",
        "x.md",
        "x-brief",
        "",
        "twice",
        "twice",
    ]
    .iter()
    .map(|n| format!("===BRIEF===\nslug: {n}\n---\nbody of {n}\n===END===\n"))
    .collect();
    let s = one(
        "brief names",
        &format!("{MAIL}agent_briefs_max=20\n"),
        &|fx| {
            agent(fx);
            put(fx, "briefs/done/done-one-brief.md", "original\n");
            fx.respond(1, 0, None, &format!("{SNAP_NO}{names}"));
        },
    );
    assert!(
        s.stdout
            .contains("brief 'done-one-brief.md' already exists"),
        "{}",
        s.stdout
    );
    assert!(
        s.stdout.contains("brief 'twice-brief.md' already exists"),
        "{}",
        s.stdout
    );
    assert_eq!(s.tree["briefs/done/done-one-brief.md"], "original\n");
    let cut = format!(
        "{SNAP_NO}===MESSAGE===\nsubject: {}\n---\nb\n===END===\n",
        "é".repeat(150)
    );
    one("subject cut mid-character", MAIL, &|fx| {
        agent(fx);
        fx.respond(1, 0, None, &cut);
    });
    one("routes unconfigured mail", "", &|fx| {
        agent(fx);
        fx.respond(1, 0, None, &routes_text);
    });
    one("send fails", MAIL, &|fx| {
        agent(fx);
        failing_mailer(fx, &MAILER.replace("${MAIL_EXIT:-0}", "1"));
        fx.respond(1, 0, None, &routes_text);
    });
    let s = one("second send fails", MAIL, &|fx| {
        agent(fx);
        failing_mailer(
            fx,
            &MAILER.replace("${MAIL_EXIT:-0}", "$([ \"$n\" -ge 1 ] && echo 1 || echo 0)"),
        );
        fx.respond(1, 0, None, &routes_text);
    });
    assert_eq!(s.mails.len(), 2);
    assert!(!s.tree.keys().any(|k| k.starts_with("scheduled/.state")));
    one("plain job not scanned", MAIL, &|fx| {
        plain(fx);
        fx.respond(1, 0, None, &routes_text);
    });

    // Two runners, one paused: the template on the paused runner renders,
    // its monitor skips, the other runner's monitor runs and fails auth,
    // pausing only that runner.
    let s = one("two runners one paused", MAIL, &|fx| {
        script_provider(fx, "beta");
        fresh(fx, ".auth-cooldown-fake");
        job(
            fx,
            "a-tpl.md",
            "## Kind: template\n## Schedule: daily\n\nT\n",
        );
        job(fx, "b-mon.md", &monitor("", "A\n"));
        job(fx, "c-mon.md", &monitor("## Runner: beta\n", "B\n"));
        fx.respond(1, 1, Some("STUB-AUTH-FAIL"), "");
    });
    assert_eq!(s.calls.len(), 1);
    assert_eq!(s.calls[0].runner, "beta");
    assert!(
        s.stdout.contains("job 'a-tpl': rendered → "),
        "{}",
        s.stdout
    );
    assert!(
        s.stdout
            .contains("job 'b-mon': skipped, runner 'fake' is in auth cooldown")
    );
    assert!(s.tree.contains_key(".auth-cooldown-beta"));
    assert!(s.tree.contains_key(".auth-cooldown-fake"));
    // With fake's marker lapsed, a good call on fake leaves it in place.
    let s = one(
        "good call keeps lapsed marker",
        &format!("{MAIL}auth_cooldown_min=5\n"),
        &|fx| {
            script_provider(fx, "beta");
            put(fx, ".auth-cooldown-fake", "");
            age(&fx.tasks().join(".auth-cooldown-fake"), 600);
            job(fx, "b-mon.md", &monitor("", "A\n"));
            fx.respond(1, 0, None, SNAP_NO);
        },
    );
    assert!(s.tree.contains_key(".auth-cooldown-fake"));
}

fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

/// Like [`one`], but stderr is not compared: bash prints each failing
/// tool's message, Rust one line of its own (the departure family). Both
/// must print something.
fn one_stderr_differs(name: &str, prepare: &dyn Fn(&Fixture)) -> Side {
    let (bx, rx, cfg) = twins(MAIL, prepare);
    let inv = Inv::force();
    let mut bash = bash_side(&bx, &inv);
    let (mut rust, _) = rust_side(&rx, &cfg, &inv);
    assert!(!bash.stderr.is_empty() && !rust.stderr.is_empty(), "{name}");
    eprintln!(
        "{name}: bash stderr:\n{}rust stderr:\n{}",
        bash.stderr, rust.stderr
    );
    bash.stderr.clear();
    rust.stderr.clear();
    assert_eq!(rust, bash, "{name}");
    rust
}

/// Write failures inside the monitor, where bash's errexit is off: only an
/// ordinary user can hit them (root ignores mode bits), so
/// `scripts/test-linux` runs this again as nobody.
#[test]
fn monitor_nonroot_matches_bash() {
    bashref_test!();
    if is_root() {
        eprintln!("skipped: running as root, modes are ignored");
        return;
    }
    let _s = serial();
    let agent = |fx: &Fixture| {
        job(
            fx,
            "w.md",
            &monitor("## Agent: ops\n## Permission: propose\n", "W\n"),
        );
        fx.respond(1, 0, None, &signal(REPORT, ""));
    };

    // The journal directory cannot be created: the log still says
    // `report →`, the memory names it, the notification goes out, and the
    // run is stamped.
    let s = one_stderr_differs("journal not creatable", &|fx| {
        agent(fx);
        let personal = fx.root().join("brain/personal");
        std::fs::create_dir_all(&personal).unwrap();
        std::fs::set_permissions(&personal, std::fs::Permissions::from_mode(0o555)).unwrap();
    });
    assert!(s.stdout.contains("SIGNAL — report → "), "{}", s.stdout);
    assert!(s.tree.contains_key("scheduled/.state/w.run"));

    // `.state/` not writable: snapshot, memory and stamp all fail; the
    // stamp's status is the subshell's.
    let s = one_stderr_differs("state not writable", &|fx| {
        agent(fx);
        let state = fx.tasks().join("scheduled/.state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o555)).unwrap();
    });
    assert!(
        s.stdout.ends_with(
            "ai-scheduled: job 'w': monitor dispatch failed (exit 1) — no state write\n"
        ),
        "{}",
        s.stdout
    );
}
