//! Bash `ai-scheduled`'s agent-layer functions vs `scheduled::agent`: the
//! permission block, the PRIOR RUNS block, the memory ledger, `## Routes`
//! parsing and the OPERATOR ROUTES spec, function by function.
//!
//! The bash side sources `lib.sh` and the five definitions cut from
//! `ai-scheduled` by name, sets the globals they read, and calls them in a
//! fixture (`date` shim, `TZ=UTC`); the Rust side reads the same values
//! through `Settings` and the fixed instant. The prompt-level comparison is
//! `monitor_matches_bash`'s.
#[macro_use]
mod support;

use ai_core::config::Config;
use ai_core::job::Permission;
use ai_core::scheduled::Settings;
use ai_core::scheduled::agent::{
    Route, agent_memory_block, append_agent_memory, operator_routes_spec, permission_block,
    routes_from_job,
};
use ai_core::tree::Tree;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use support::bashref::{ai_scheduled_source, cut_functions};
use support::launcher::Fixture;
use support::sched::fixed_now;

const FUNCTIONS: [&str; 5] = [
    "permission_block",
    "agent_memory_block",
    "append_agent_memory",
    "routes_from_job",
    "operator_routes_spec",
];

const PERMS: [Option<Permission>; 4] = [
    Some(Permission::Read),
    Some(Permission::Propose),
    Some(Permission::Act),
    None,
];

/// A bash single-quoted word.
fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn perm_word(p: Option<Permission>) -> &'static str {
    p.map_or("", Permission::as_str)
}

fn route_lines(routes: &[Route]) -> String {
    routes
        .iter()
        .map(|r| match r {
            Route::Brief => "brief\n",
            Route::Message => "message\n",
        })
        .collect()
}

/// The comparisons of one run: a bash command whose stdout is compared
/// with the Rust text.
#[derive(Default)]
struct Cases {
    script: String,
    want: Vec<(String, String)>,
}

impl Cases {
    fn add(&mut self, label: String, bash: String, rust: String) {
        let n = self.want.len();
        self.script
            .push_str(&format!("{bash} > \"$HOME/out/{n}\"\n"));
        self.want.push((label, rust));
    }
}

/// Runs `script` after `lib.sh` and the cut functions; bash must succeed
/// with nothing on stderr.
fn run_bash(fx: &Fixture, script: &str) {
    let fns = fx.root().join("app/agent-fns.sh");
    std::fs::write(&fns, cut_functions(&ai_scheduled_source(), &FUNCTIONS)).unwrap();
    std::fs::create_dir_all(fx.root().join("out")).unwrap();
    let out = fx.bash_lib(&format!("source \"$HOME/app/agent-fns.sh\"\n{script}"));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert!(out.status.success(), "bash status {:?}", out.status);
}

fn check(fx: &Fixture, cases: &Cases) {
    run_bash(fx, &cases.script);
    for (n, (label, rust)) in cases.want.iter().enumerate() {
        let bash = std::fs::read(fx.root().join(format!("out/{n}"))).unwrap();
        assert_eq!(&String::from_utf8_lossy(&bash), rust, "{label}");
    }
}

fn settings(cfg: &str, home: &Path) -> Settings {
    Settings::from_config(&Config::parse(cfg, home))
}

/// Every file of a state directory: name to (bytes, mode); `None` when
/// the directory does not exist.
fn state(dir: &Path) -> Option<BTreeMap<String, (Vec<u8>, u32)>> {
    let rd = std::fs::read_dir(dir).ok()?;
    Some(
        rd.map(|e| {
            let e = e.unwrap();
            let mode = e.metadata().unwrap().permissions().mode() & 0o7777;
            let bytes = std::fs::read(e.path()).unwrap_or_default();
            (e.file_name().into_string().unwrap(), (bytes, mode))
        })
        .collect(),
    )
}

#[test]
fn agent_texts_match_bash() {
    bashref_test!();
    let fx = Fixture::new();
    let home = fx.root();
    let mut cases = Cases::default();

    // permission_block: read, propose, act and none, with and without agent.
    for agent in ["", "watcher", "o'brien x"] {
        for perm in PERMS {
            let a = (!agent.is_empty()).then_some(agent);
            cases.add(
                format!("permission_block {agent:?} {perm:?}"),
                format!("permission_block {} {}", sq(agent), sq(perm_word(perm))),
                permission_block(a, perm),
            );
        }
    }

    // routes_from_job on job files.
    let jobs = [
        "## Kind: monitor\n\nbody\n",
        "## Kind: monitor\n## Routes: message\n",
        "## Kind: monitor\n## Routes: Brief\n",
        "## Kind: monitor\n## Routes: Message, BRIEF, bogus,brief\n",
        "## Kind: monitor\n## Routes\nbrief\tMESSAGE\r\n",
        "## Routes: message message;brief messages\n",
        "## Routes:\n",
        "## routes:  ,brief,,\n## Routes: message\n",
    ];
    for (i, body) in jobs.iter().enumerate() {
        let path = home.join(format!("job{i}.md"));
        std::fs::write(&path, body).unwrap();
        cases.add(
            format!("routes_from_job {body:?}"),
            format!("routes_from_job {}", sq(&path.to_string_lossy())),
            route_lines(&routes_from_job(body.as_bytes())),
        );
    }

    // operator_routes_spec: routes none, message, brief and both, mail
    // configured or not, caps 3/2, 1/1 and as written (03/00).
    let configs = [
        (
            "agent_mail_to=op@example.test\n",
            "op@example.test",
            "3",
            "2",
        ),
        (
            "agent_mail_to=op@example.test\nagent_messages_max=1\nagent_briefs_max=1\n",
            "op@example.test",
            "1",
            "1",
        ),
        ("", "", "3", "2"),
        (
            "agent_messages_max=03\nagent_briefs_max=00\nagent_mail_to=op@example.test\n",
            "op@example.test",
            "03",
            "00",
        ),
    ];
    for (cfg, mail, mm, bm) in configs {
        let s = settings(cfg, home);
        for (i, body) in jobs[..4].iter().enumerate() {
            let routes = routes_from_job(body.as_bytes());
            let path = home.join(format!("job{i}.md"));
            for agent in ["", "watcher"] {
                for perm in PERMS {
                    let a = (!agent.is_empty()).then_some(agent);
                    cases.add(
                        format!("operator_routes_spec {cfg:?} {routes:?} {agent:?} {perm:?}"),
                        format!(
                            "AGENT_MAIL_TO={} AGENT_MESSAGES_MAX={mm} AGENT_BRIEFS_MAX={bm} \
                             operator_routes_spec {} {} \"$(routes_from_job {})\"",
                            sq(mail),
                            sq(agent),
                            sq(perm_word(perm)),
                            sq(&path.to_string_lossy())
                        ),
                        operator_routes_spec(a, perm, &routes, &s),
                    );
                }
            }
        }
    }

    // agent_memory_block: absent, blank and 45 lines, under several bounds.
    let rust_tree = Tree::new(home.join("r/tasks"));
    let bash_state = home.join("b/tasks/scheduled/.state");
    std::fs::create_dir_all(rust_tree.sched_state()).unwrap();
    std::fs::create_dir_all(&bash_state).unwrap();
    let forty_five: String = (1..=45)
        .map(|i| {
            format!(
                "2026-12-0{} 10:00 | perm=act | signal=yes | run {i}\n",
                i % 9 + 1
            )
        })
        .collect();
    let blank_tail = format!("real\n{}", "\n".repeat(40));
    let ledgers: [(&str, Option<&str>); 7] = [
        ("absent", None),
        ("blank", Some(" \n\t\n\n")),
        ("full", Some(&forty_five)),
        ("blanktail", Some(&blank_tail)),
        ("nonl", Some("a\nb")),
        ("trailing", Some("a\nb\n\n\n")),
        ("empty", Some("")),
    ];
    for (slug, bytes) in ledgers {
        if let Some(b) = bytes {
            std::fs::write(rust_tree.agent_memory_path(slug).unwrap(), b).unwrap();
            std::fs::write(bash_state.join(format!("{slug}.memory.md")), b).unwrap();
        }
        for raw in ["40", "3", "00", "99999999999999999999999"] {
            let lines = settings(&format!("agent_memory_lines={raw}\n"), home).memory_lines;
            for (asked, agent) in [
                (slug.to_owned(), "watcher"),
                (slug.to_uppercase(), "w"),
                (slug.to_owned(), ""),
            ] {
                let a = (!agent.is_empty()).then_some(agent);
                cases.add(
                    format!("agent_memory_block {asked} {agent:?} {raw}"),
                    format!(
                        "AGENT_MEMORY_LINES={raw} SCHED_STATE_DIR={} agent_memory_block {} {}",
                        sq(&bash_state.to_string_lossy()),
                        sq(&asked),
                        sq(agent)
                    ),
                    agent_memory_block(&rust_tree, &asked, a, lines),
                );
            }
        }
    }
    // A slug that reduces to nothing.
    cases.add(
        "agent_memory_block refused".into(),
        format!(
            "AGENT_MEMORY_LINES=40 SCHED_STATE_DIR={} agent_memory_block ' \t' watcher",
            sq(&bash_state.to_string_lossy())
        ),
        agent_memory_block(&rust_tree, " \t", Some("watcher"), 40),
    );
    check(&fx, &cases);
}

/// One `append_agent_memory` scenario: a seed ledger, then `runs` appends.
struct Appends {
    slug: &'static str,
    seed: Option<&'static str>,
    lines_raw: &'static str,
    perm: Permission,
    signal: &'static str,
    /// `{i}` is the run number.
    outcome: &'static str,
    runs: usize,
}

#[test]
fn memory_ledger_matches_bash() {
    bashref_test!();
    let fx = Fixture::new();
    let home = fx.root();
    let scenarios = [
        Appends {
            slug: "watch",
            seed: None,
            lines_raw: "40",
            perm: Permission::Propose,
            signal: "yes",
            outcome: "sent message {i}",
            runs: 45,
        },
        Appends {
            slug: "Mixed Case",
            seed: Some("x"),
            lines_raw: "3",
            perm: Permission::Act,
            signal: "no",
            outcome: "",
            runs: 2,
        },
        Appends {
            slug: "zero",
            seed: Some("old\n"),
            lines_raw: "00",
            perm: Permission::Read,
            signal: "",
            outcome: "{i}",
            runs: 3,
        },
        Appends {
            slug: " \t",
            seed: None,
            lines_raw: "40",
            perm: Permission::Act,
            signal: "yes",
            outcome: "x",
            runs: 1,
        },
    ];
    let mut script = String::new();
    let mut dirs = Vec::new();
    for (n, a) in scenarios.iter().enumerate() {
        let rust_tree = Tree::new(home.join(format!("r{n}/tasks")));
        let bash_state = home.join(format!("b{n}/tasks/scheduled/.state"));
        let lines = settings(&format!("agent_memory_lines={}\n", a.lines_raw), home).memory_lines;
        if let Some(seed) = a.seed {
            for dir in [rust_tree.sched_state(), bash_state.clone()] {
                std::fs::create_dir_all(&dir).unwrap();
                let slug = a.slug.replace(' ', "").to_lowercase();
                std::fs::write(dir.join(format!("{slug}.memory.md")), seed).unwrap();
            }
        }
        for i in 1..=a.runs {
            let outcome = a.outcome.replace("{i}", &i.to_string());
            append_agent_memory(
                &rust_tree,
                a.slug,
                a.perm,
                a.signal,
                &outcome,
                lines,
                fixed_now(),
            )
            .unwrap();
            script.push_str(&format!(
                "AGENT_MEMORY_LINES={} SCHED_STATE_DIR={} append_agent_memory {} {} {} {}\n",
                a.lines_raw,
                sq(&bash_state.to_string_lossy()),
                sq(a.slug),
                sq(a.perm.as_str()),
                sq(a.signal),
                sq(&outcome)
            ));
        }
        dirs.push((a.slug, rust_tree.sched_state(), bash_state));
    }
    run_bash(&fx, &script);
    for (slug, rust, bash) in dirs {
        let (r, b) = (state(&rust), state(&bash));
        assert_eq!(r, b, "{slug:?}");
        if slug.trim().is_empty() {
            assert_eq!(r, None, "a refused slug creates nothing");
        }
    }
}
