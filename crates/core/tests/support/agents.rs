//! Fixtures for the `ai-agent` views (`ai_core::agents`): bash `ai-agent`
//! and the Rust views on the same trees.
//!
//! The bash side runs a copy of `ai-agent` in `launcher::Fixture`'s `app/`,
//! next to `lib.sh`, `config` and `providers/`, so its default agents root
//! is `app/agents`, which is also the `default_root` the Rust side is
//! given. It runs from an empty `<root>/cwd`, at the `date` shim's instant;
//! the Rust `validate` gets the same instant.

use super::launcher::{Fixture, output_retrying};
use ai_core::agents::{self, AgentsView};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One view, as the bash flags name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode<'a> {
    List,
    Show(&'a str),
    Validate,
    Publish(Option<&'a str>),
}

impl Mode<'_> {
    pub fn cli(&self) -> Vec<String> {
        match self {
            Mode::List => Vec::new(),
            Mode::Show(s) => vec![format!("--show={s}")],
            Mode::Validate => vec!["--validate".into()],
            Mode::Publish(None) => vec!["--publish-plan".into()],
            Mode::Publish(Some(s)) => vec![format!("--publish-plan={s}")],
        }
    }
}

/// Every view of a fixture whose known routine is `known`: list,
/// validate, show (known, unknown, empty), publish plan (all, known,
/// unknown, empty).
pub fn modes(known: &str) -> Vec<Mode<'_>> {
    vec![
        Mode::List,
        Mode::Validate,
        Mode::Show(known),
        Mode::Show("no-such-routine"),
        Mode::Show(""),
        Mode::Publish(None),
        Mode::Publish(Some(known)),
        Mode::Publish(Some("no-such-routine")),
        Mode::Publish(Some("")),
    ]
}

/// One run, masked (`<TREE>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Out {
    pub stdout: String,
    pub stderr: String,
    pub status: i32,
}

/// A fixture: `app/ai-agent`, an `app/providers/fake.sh`, and `config` =
/// `extra`. Returns the config text for the Rust side.
pub fn fixture(extra: &str) -> (Fixture, String) {
    let fx = Fixture::new();
    let reference = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../reference/ai-utils");
    std::fs::copy(reference.join("ai-agent"), fx.root().join("app/ai-agent"))
        .expect("copy ai-agent");
    write(
        &fx.root().join("app/providers/fake.sh"),
        "# a runner name\n",
    );
    let cfg = fx.config(extra);
    (fx, cfg)
}

/// The default agents root of both sides: `app/agents`.
pub fn default_root(fx: &Fixture) -> PathBuf {
    fx.root().join("app/agents")
}

/// bash `ai-agent <mode>`.
pub fn bash(fx: &Fixture, mode: Mode) -> Out {
    let args = mode.cli();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cmd = fx.command("ai-agent", &args, &[]);
    let cwd = fx.root().join("cwd");
    std::fs::create_dir_all(&cwd).expect("create cwd");
    cmd.current_dir(&cwd);
    let out = output_retrying(&mut cmd);
    masked(
        fx,
        &out.stdout,
        &out.stderr,
        out.status.code().unwrap_or(-1),
    )
}

/// `agents_dir`, then the view, as `ai-agent` runs them: the warning and
/// the view's own stderr go to one stream.
pub fn rust(fx: &Fixture, cfg: &str, mode: Mode) -> Out {
    let ctx = super::eval::ctx(fx, cfg);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let view: AgentsView = agents::agents_dir(&ctx.cfg, &default_root(fx), &mut err);
    let status = match mode {
        Mode::List => agents::list(&ctx, &view, &mut out),
        Mode::Show(s) => agents::show(&ctx, &view, s, &mut out, &mut err),
        Mode::Validate => agents::validate(&ctx, &view, super::sched::fixed_now(), &mut out),
        Mode::Publish(s) => agents::publish_plan(&ctx, &view, s, &mut out),
    };
    masked(fx, &out, &err, i32::from(status))
}

fn masked(fx: &Fixture, stdout: &[u8], stderr: &[u8], status: i32) -> Out {
    let m = |b: &[u8]| super::mask(&String::from_utf8_lossy(b), fx.root());
    Out {
        stdout: m(stdout),
        stderr: m(stderr),
        status,
    }
}

/// Writes `path`, creating its directory.
pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).expect("create dir");
    std::fs::write(path, text).expect("write file");
}

/// A charter with a Domain, Sources and `ceiling`.
pub fn charter(base: &Path, agent: &str, ceiling: &str) {
    write(
        &base.join(agent).join("AGENT.md"),
        &format!(
            "## Domain: The {agent} domain.\n## Sources: repositories, pipeline-state\n## Permission-Ceiling: {ceiling}\n\n# {agent}\n\nProse.\n"
        ),
    );
}

/// `<base>/<agent>/routines/<file>`.
pub fn routine(base: &Path, agent: &str, file: &str, text: &str) {
    write(&base.join(agent).join("routines").join(file), text);
}

/// A routine text: Kind, Schedule, Agent, then `extra` header lines.
pub fn job(kind: &str, schedule: &str, agent: &str, extra: &str) -> String {
    format!(
        "## Kind: {kind}\n## Schedule: {schedule}\n## Agent: {agent}\n{extra}\n# Routine\n\nDo it.\n"
    )
}

/// The worked example of `reference/ai-utils/agents/CONTRACT.md`: the
/// charter and the routine, each the body of the four-backtick block under
/// its `### \`…\`` heading.
pub fn contract_example() -> (String, String) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../reference/ai-utils/agents/CONTRACT.md");
    let text = std::fs::read_to_string(path).expect("read CONTRACT.md");
    let block = |heading: &str| -> String {
        let mut lines = text.lines().skip_while(|l| *l != heading).skip(1);
        assert!(
            lines.by_ref().any(|l| l == "````markdown"),
            "no block under {heading}"
        );
        let body: Vec<&str> = lines.take_while(|l| *l != "````").collect();
        assert!(!body.is_empty(), "empty block under {heading}");
        format!("{}\n", body.join("\n"))
    };
    (
        block("### `release-hygiene/AGENT.md`"),
        block("### `release-hygiene/routines/stale-branches.md`"),
    )
}

/// Installs the CONTRACT example under `base`.
pub fn install_contract(base: &Path) {
    let (agent, routine_text) = contract_example();
    write(&base.join("release-hygiene/AGENT.md"), &agent);
    routine(base, "release-hygiene", "stale-branches.md", &routine_text);
}

/// One fixture: its config, a routine slug the show/publish views look
/// up, its setup, and substrings the Rust `--validate` output must hold
/// (so a fixture typo cannot make both sides print `OK` and still pass).
pub struct Case {
    pub name: &'static str,
    pub config: &'static str,
    pub known: &'static str,
    pub setup: fn(&Fixture),
    pub expect: &'static [&'static str],
}

fn a(fx: &Fixture) -> PathBuf {
    default_root(fx)
}

fn task(fx: &Fixture, rel: &str, text: &str) {
    write(&fx.tasks().join(rel), text);
}

#[cfg(unix)]
fn symlink(target: &str, link: &Path) {
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(target, link).expect("symlink");
}

fn two_agents(fx: &Fixture) {
    let base = a(fx);
    charter(&base, "alpha", "act");
    charter(&base, "beta", "propose");
    routine(
        &base,
        "alpha",
        "daily-check.md",
        &job("monitor", "daily", "alpha", "## Permission: propose\n"),
    );
    routine(
        &base,
        "alpha",
        "weekly-plan.md",
        &job(
            "planner",
            "weekly-mon",
            "alpha",
            "## Permission: read\n## Runner: fake\n",
        ),
    );
    routine(
        &base,
        "beta",
        "report.md",
        &job("template", "every:6h", "beta", "## Project: demo\n"),
    );
    task(fx, "projects/demo.md", "# demo\n");
    task(
        fx,
        "scheduled/daily-check.md",
        &job("monitor", "daily", "alpha", "## Permission: propose\n"),
    );
}

fn odd_names(fx: &Fixture) {
    let base = a(fx);
    charter(&base, "alpha", "act");
    // A dotfile routine, the empty slug, an uppercase one, a long one, a
    // non-ASCII kind (padding is by bytes), blank fields (`?`), a bad
    // permission (`?`).
    routine(
        &base,
        "alpha",
        ".hidden.md",
        &job("monitor", "daily", "alpha", ""),
    );
    routine(&base, "alpha", ".md", &job("monitor", "daily", "alpha", ""));
    routine(
        &base,
        "alpha",
        "Upper.md",
        &job("monitor", "daily", "alpha", ""),
    );
    routine(
        &base,
        "alpha",
        "a-very-long-routine-name-past-the-column.md",
        &job("modèle", "every:12h", "alpha", ""),
    );
    routine(&base, "alpha", "blank.md", "# nothing\n");
    routine(
        &base,
        "alpha",
        "badperm.md",
        &job("monitor", "daily", "alpha", "## Permission: admin\n"),
    );
    routine(
        &base,
        "alpha",
        "spaced.md",
        "## Kind:   Monitor  \n## Schedule:  every:6h \n## Agent:  Alpha extra\n## Permission:  Read  more\n",
    );
    routine(
        &base,
        "alpha",
        "nextline.md",
        "## Kind\nmonitor\n## Schedule\ndaily\n## Agent\nalpha\n",
    );
    routine(
        &base,
        "alpha",
        "crlf.md",
        "## Kind: monitor\r\n## Schedule: daily\r\n## Agent: alpha\r\n",
    );
    // Not routines: a non-.md file, a .md directory, a symlinked routine.
    write(&base.join("alpha/routines/notes.txt"), "x\n");
    std::fs::create_dir_all(base.join("alpha/routines/dir.md")).unwrap();
    symlink("blank.md", &base.join("alpha/routines/link.md"));
    // Not agents: a symlinked AGENT.md, a directory without one, a file at
    // depth 1, a symlinked agent directory, an AGENT.md directory.
    write(&base.join("ghost/x"), "");
    symlink("../alpha/AGENT.md", &base.join("ghost/AGENT.md"));
    routine(
        &base,
        "ghost",
        "g.md",
        &job("monitor", "daily", "ghost", ""),
    );
    routine(
        &base,
        "nocharter",
        "n.md",
        &job("monitor", "daily", "nocharter", ""),
    );
    write(&base.join("stray.md"), "## Domain: x\n");
    symlink("alpha", &base.join("aliased"));
    std::fs::create_dir_all(base.join("dirchart/AGENT.md")).unwrap();
    // Agents: a hidden one, one whose routines/ is a symlink (lists
    // nothing), one with no routines/, one with an empty routines/, one
    // whose name is not kebab-case.
    charter(&base, ".dot", "propose");
    routine(&base, ".dot", "d.md", &job("monitor", "daily", ".dot", ""));
    charter(&base, "linked", "propose");
    symlink("../alpha/routines", &base.join("linked/routines"));
    charter(&base, "bare", "propose");
    charter(&base, "hollow", "propose");
    std::fs::create_dir_all(base.join("hollow/routines")).unwrap();
    charter(&base, "Mixed_Case", "propose");
    routine(
        &base,
        "Mixed_Case",
        "m.md",
        &job("monitor", "daily", "Mixed_Case", ""),
    );
}

fn charter_only(fx: &Fixture, text: &str) {
    let base = a(fx);
    write(&base.join("alpha/AGENT.md"), text);
    routine(
        &base,
        "alpha",
        "r.md",
        &job("monitor", "daily", "alpha", "## Permission: act\n"),
    );
}

fn one_routine(fx: &Fixture, ceiling: &str, file: &str, text: &str) {
    let base = a(fx);
    charter(&base, "alpha", ceiling);
    routine(
        &base,
        "alpha",
        "ok.md",
        &job("monitor", "daily", "alpha", ""),
    );
    routine(&base, "alpha", file, text);
}

fn defs(fx: &Fixture) {
    let base = fx.root().join("defs");
    charter(&base, "alpha", "propose");
    routine(
        &base,
        "alpha",
        "r.md",
        &job("monitor", "daily", "alpha", ""),
    );
    routine(&base, "alpha", "s.md", &job("monitor", "daily", "beta", ""));
    // The default root also holds agents: never a fallback.
    charter(&a(fx), "fallback", "act");
    routine(
        &a(fx),
        "fallback",
        "f.md",
        &job("monitor", "daily", "fallback", ""),
    );
}

/// Every fixture of `agents_match_bash` and `views_write_nothing`.
pub fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "no agents root",
            config: "",
            known: "r",
            setup: |_| {},
            expect: &["(no agents defined)"],
        },
        Case {
            name: "empty agents root",
            config: "",
            known: "r",
            setup: |fx| std::fs::create_dir_all(default_root(fx)).unwrap(),
            expect: &["(no agents defined)"],
        },
        Case {
            name: "agents without routines",
            config: "",
            known: "r",
            setup: |fx| {
                charter(&a(fx), "alpha", "read");
                charter(&a(fx), "beta", "read");
                std::fs::create_dir_all(a(fx).join("beta/routines")).unwrap();
            },
            expect: &["OK: agents/alpha/AGENT.md", "OK: agents/beta/AGENT.md"],
        },
        Case {
            name: "contract example",
            config: "",
            known: "stale-branches",
            setup: |fx| install_contract(&a(fx)),
            expect: &[
                "OK: agents/release-hygiene/AGENT.md",
                "## Project 'some-project' has no <TREE>/tasks/projects/some-project.md",
            ],
        },
        Case {
            name: "contract example with its project",
            config: "",
            known: "stale-branches",
            setup: |fx| {
                install_contract(&a(fx));
                task(fx, "projects/some-project.md", "# p\n");
            },
            expect: &["OK: agents/release-hygiene/routines/stale-branches.md"],
        },
        Case {
            name: "two agents, three routines, one published",
            config: "",
            known: "daily-check",
            setup: two_agents,
            expect: &[
                "OK: agents/alpha/routines/daily-check.md",
                "OK: agents/alpha/routines/weekly-plan.md",
                "OK: agents/beta/routines/report.md",
            ],
        },
        Case {
            name: "odd names",
            config: "",
            known: "Upper",
            setup: odd_names,
            expect: &[
                "ERROR: agents/alpha/routines/.hidden.md: file name must be",
                "ERROR: agents/alpha/routines/.md: file name must be",
                "OK: agents/alpha/routines/spaced.md",
                "OK: agents/alpha/routines/nextline.md",
                "OK: agents/alpha/routines/crlf.md",
                "OK: agents/.dot/AGENT.md",
                "ERROR: agents/Mixed_Case/routines/m.md: ## Agent is 'mixedcase' but the routine lives under agents/Mixed_Case/\n",
            ],
        },
        Case {
            name: "charter missing domain",
            config: "",
            known: "r",
            setup: |fx| charter_only(fx, "## Sources: email\n## Permission-Ceiling: act\n"),
            expect: &["ERROR: agents/alpha/AGENT.md: ## Domain is missing or empty\n"],
        },
        Case {
            name: "charter missing sources",
            config: "",
            known: "r",
            setup: |fx| {
                charter_only(
                    fx,
                    "## Domain: d\n## Sources:   \n## Permission-Ceiling: act\n",
                )
            },
            expect: &["ERROR: agents/alpha/AGENT.md: ## Sources is missing or empty\n"],
        },
        Case {
            name: "charter empty",
            config: "",
            known: "r",
            setup: |fx| charter_only(fx, ""),
            expect: &[
                "ERROR: agents/alpha/AGENT.md: ## Domain is missing or empty; ## Sources is missing or empty; ## Permission-Ceiling is '<unset>', expected read|propose|act\n",
            ],
        },
        Case {
            name: "charter next-line fields and a spaced ceiling",
            config: "",
            known: "r",
            setup: |fx| {
                charter_only(
                    fx,
                    "## Domain\nd\n## Sources\nemail, crm\n## Permission-Ceiling:  Pro Pose \n",
                )
            },
            expect: &[
                "OK: agents/alpha/AGENT.md",
                "## Permission 'act' exceeds the charter ceiling 'propose'",
            ],
        },
        Case {
            name: "bad ceiling",
            config: "",
            known: "r",
            setup: |fx| {
                charter_only(
                    fx,
                    "## Domain: d\n## Sources: s\n## Permission-Ceiling: Admin\n",
                )
            },
            expect: &[
                "ERROR: agents/alpha/AGENT.md: ## Permission-Ceiling is 'admin', expected read|propose|act\n",
                "OK: agents/alpha/routines/r.md",
            ],
        },
        Case {
            name: "slug outside [a-z0-9-]",
            config: "",
            known: "Bad_Slug",
            setup: |fx| {
                let t = job("monitor", "daily", "alpha", "");
                one_routine(fx, "act", "Bad_Slug.md", &t);
                routine(&a(fx), "alpha", "with space.md", &t);
                routine(&a(fx), "alpha", "dots.v2.md", &t);
            },
            expect: &[
                "ERROR: agents/alpha/routines/Bad_Slug.md: file name must be <slug>.md with <slug> in [a-z0-9-]\n",
                "ERROR: agents/alpha/routines/with space.md: file name must be",
                "ERROR: agents/alpha/routines/dots.v2.md: file name must be",
            ],
        },
        Case {
            name: "bad kind",
            config: "",
            known: "k",
            setup: |fx| {
                one_routine(fx, "act", "k.md", &job("cron", "daily", "alpha", ""));
                routine(
                    &a(fx),
                    "alpha",
                    "nokind.md",
                    "## Schedule: daily\n## Agent: alpha\n",
                );
                routine(
                    &a(fx),
                    "alpha",
                    "spaced.md",
                    &job(" Mon Itor ", "daily", "alpha", ""),
                );
            },
            expect: &[
                "ERROR: agents/alpha/routines/k.md: ## Kind is 'cron', expected template|monitor|planner\n",
                "ERROR: agents/alpha/routines/nokind.md: ## Kind is '<unset>', expected template|monitor|planner\n",
                "OK: agents/alpha/routines/spaced.md",
            ],
        },
        Case {
            name: "invalid schedule",
            config: "",
            known: "s1",
            setup: |fx| {
                one_routine(fx, "act", "s1.md", &job("monitor", "hourly", "alpha", ""));
                for (f, s) in [
                    ("s2.md", "every:0h"),
                    ("s3.md", "Daily"),
                    ("s4.md", "weekly-MON"),
                    ("s5.md", "every: 6 h"),
                    ("s6.md", "every:06h"),
                    ("s7.md", "every:h"),
                ] {
                    routine(&a(fx), "alpha", f, &job("monitor", s, "alpha", ""));
                }
                routine(
                    &a(fx),
                    "alpha",
                    "s8.md",
                    "## Kind: monitor\n## Agent: alpha\n",
                );
            },
            expect: &[
                "ERROR: agents/alpha/routines/s1.md: ## Schedule is 'hourly', not a valid schedule\n",
                "## Schedule is 'every:0h', not a valid schedule",
                "## Schedule is 'Daily', not a valid schedule",
                "## Schedule is 'weekly-MON', not a valid schedule",
                "OK: agents/alpha/routines/s5.md",
                "OK: agents/alpha/routines/s6.md",
                "## Schedule is 'every:h', not a valid schedule",
                "## Schedule is '<unset>', not a valid schedule",
            ],
        },
        Case {
            name: "missing agent",
            config: "",
            known: "m",
            setup: |fx| {
                one_routine(fx, "act", "m.md", "## Kind: monitor\n## Schedule: daily\n");
                routine(
                    &a(fx),
                    "alpha",
                    "punct.md",
                    &job("monitor", "daily", "!!!", ""),
                );
            },
            expect: &[
                "ERROR: agents/alpha/routines/m.md: ## Agent is missing (required: it is what marks a job file as agent-layer)\n",
                "ERROR: agents/alpha/routines/punct.md: ## Agent is missing",
            ],
        },
        Case {
            name: "agent naming another directory",
            config: "",
            known: "o",
            setup: |fx| {
                one_routine(fx, "act", "o.md", &job("monitor", "daily", "Beta", ""));
                routine(
                    &a(fx),
                    "alpha",
                    "p.md",
                    &job("monitor", "daily", "ALPHA extra", ""),
                );
            },
            expect: &[
                "ERROR: agents/alpha/routines/o.md: ## Agent is 'beta' but the routine lives under agents/alpha/\n",
                "OK: agents/alpha/routines/p.md",
            ],
        },
        Case {
            name: "bad permission",
            config: "",
            known: "p",
            setup: |fx| {
                one_routine(
                    fx,
                    "act",
                    "p.md",
                    &job("monitor", "daily", "alpha", "## Permission: admin\n"),
                )
            },
            expect: &[
                "ERROR: agents/alpha/routines/p.md: ## Permission does not parse, expected read|propose|act\n",
            ],
        },
        Case {
            name: "permission over the ceiling",
            config: "",
            known: "act",
            setup: |fx| {
                one_routine(
                    fx,
                    "read",
                    "act.md",
                    &job("monitor", "daily", "alpha", "## Permission: Act\n"),
                );
                routine(
                    &a(fx),
                    "alpha",
                    "propose.md",
                    &job("monitor", "daily", "alpha", "## Permission: propose\n"),
                );
                routine(
                    &a(fx),
                    "alpha",
                    "read.md",
                    &job("monitor", "daily", "alpha", "## Permission: read\n"),
                );
                charter(&a(fx), "beta", "propose");
                routine(
                    &a(fx),
                    "beta",
                    "b-act.md",
                    &job("monitor", "daily", "beta", "## Permission: act\n"),
                );
                routine(
                    &a(fx),
                    "beta",
                    "b-default.md",
                    &job("monitor", "daily", "beta", ""),
                );
            },
            expect: &[
                "ERROR: agents/alpha/routines/act.md: ## Permission 'act' exceeds the charter ceiling 'read'\n",
                "ERROR: agents/alpha/routines/propose.md: ## Permission 'propose' exceeds the charter ceiling 'read'\n",
                "OK: agents/alpha/routines/read.md",
                "ERROR: agents/beta/routines/b-act.md: ## Permission 'act' exceeds the charter ceiling 'propose'\n",
                "OK: agents/beta/routines/b-default.md",
            ],
        },
        Case {
            name: "unknown project",
            config: "",
            known: "u",
            setup: |fx| {
                one_routine(
                    fx,
                    "act",
                    "u.md",
                    &job("monitor", "daily", "alpha", "## Project: nowhere extra\n"),
                );
                routine(
                    &a(fx),
                    "alpha",
                    "k.md",
                    &job("monitor", "daily", "alpha", "## Project: demo\n"),
                );
                task(fx, "projects/demo.md", "# demo\n");
            },
            expect: &[
                "ERROR: agents/alpha/routines/u.md: ## Project 'nowhere' has no <TREE>/tasks/projects/nowhere.md\n",
                "OK: agents/alpha/routines/k.md",
            ],
        },
        Case {
            name: "unknown runner",
            config: "",
            known: "g",
            setup: |fx| {
                one_routine(
                    fx,
                    "act",
                    "g.md",
                    &job("monitor", "daily", "alpha", "## Runner: Ghost extra\n"),
                );
                routine(
                    &a(fx),
                    "alpha",
                    "any.md",
                    &job("monitor", "daily", "alpha", "## Runner: any\n"),
                );
                routine(
                    &a(fx),
                    "alpha",
                    "fake.md",
                    &job("monitor", "daily", "alpha", "## Runner: FAKE\n"),
                );
            },
            expect: &[
                "ERROR: agents/alpha/routines/g.md: ## Runner 'ghost' has no providers/ghost.sh\n",
                "OK: agents/alpha/routines/any.md",
                "OK: agents/alpha/routines/fake.md",
            ],
        },
        Case {
            name: "duplicate slug across agents",
            config: "",
            known: "same",
            setup: |fx| {
                let base = a(fx);
                charter(&base, "alpha", "act");
                charter(&base, "beta", "act");
                for agent in ["alpha", "beta"] {
                    let t = job("monitor", "daily", agent, "");
                    routine(&base, agent, "same.md", &t);
                    routine(&base, agent, ".md", &t);
                }
                // `seen_slugs` is split on spaces: "a b" makes "a" a dupe.
                routine(
                    &base,
                    "alpha",
                    "a b.md",
                    &job("monitor", "daily", "alpha", ""),
                );
                routine(
                    &base,
                    "alpha",
                    "a.md",
                    &job("monitor", "daily", "alpha", ""),
                );
            },
            expect: &[
                "OK: agents/alpha/routines/same.md",
                "ERROR: agents/beta/routines/same.md: slug 'same' is already used by another routine\n",
                "ERROR: agents/alpha/routines/a.md: slug 'a' is already used by another routine\n",
            ],
        },
        Case {
            name: "collision with a plain job",
            config: "",
            known: "plain",
            setup: |fx| {
                one_routine(fx, "act", "plain.md", &job("monitor", "daily", "alpha", ""));
                routine(
                    &a(fx),
                    "alpha",
                    "live.md",
                    &job("monitor", "daily", "alpha", ""),
                );
                task(
                    fx,
                    "scheduled/plain.md",
                    "## Kind: template\n## Schedule: daily\n",
                );
                task(
                    fx,
                    "scheduled/live.md",
                    &job("monitor", "daily", "alpha", ""),
                );
            },
            expect: &[
                "ERROR: agents/alpha/routines/plain.md: slug 'plain' collides with the non-agent job <TREE>/tasks/scheduled/plain.md\n",
                "OK: agents/alpha/routines/live.md",
            ],
        },
        Case {
            name: "every error at once",
            config: "",
            known: "X_1",
            setup: |fx| {
                let base = a(fx);
                charter(&base, "alpha", "act");
                routine(
                    &base,
                    "alpha",
                    "X_1.md",
                    &job("monitor", "daily", "alpha", ""),
                );
                write(&base.join("beta/AGENT.md"), "## Permission-Ceiling: read\n");
                routine(
                    &base,
                    "beta",
                    "X_1.md",
                    "## Kind: cron\n## Schedule: never\n## Agent: alpha\n## Permission: act\n## Project: nowhere\n## Runner: ghost\n",
                );
                task(fx, "scheduled/X_1.md", "## Kind: template\n");
            },
            expect: &[
                "ERROR: agents/beta/AGENT.md: ## Domain is missing or empty; ## Sources is missing or empty\n",
                "ERROR: agents/beta/routines/X_1.md: file name must be <slug>.md with <slug> in [a-z0-9-]; ## Kind is 'cron', expected template|monitor|planner; ## Schedule is 'never', not a valid schedule; ## Agent is 'alpha' but the routine lives under agents/beta/; ## Permission 'act' exceeds the charter ceiling 'read'; ## Project 'nowhere' has no <TREE>/tasks/projects/nowhere.md; ## Runner 'ghost' has no providers/ghost.sh; slug 'X_1' is already used by another routine; slug 'X_1' collides with the non-agent job <TREE>/tasks/scheduled/X_1.md\n",
            ],
        },
        Case {
            name: "agents_root set",
            config: "agents_root=$HOME/defs\n",
            known: "r",
            setup: defs,
            expect: &[
                "OK: <TREE>/defs/alpha/AGENT.md",
                "ERROR: <TREE>/defs/alpha/routines/s.md: ## Agent is 'beta' but the routine lives under <TREE>/defs/alpha/\n",
            ],
        },
        Case {
            name: "agents_root with a trailing slash",
            config: "agents_root=$HOME/defs/\n",
            known: "r",
            setup: defs,
            expect: &["OK: <TREE>/defs/alpha/AGENT.md"],
        },
        Case {
            name: "agents_root with two trailing slashes",
            config: "agents_root=$HOME/defs//\n",
            known: "r",
            setup: defs,
            expect: &["OK: <TREE>/defs//alpha/AGENT.md"],
        },
        Case {
            name: "agents_root missing",
            config: "agents_root=$HOME/nowhere\n",
            known: "f",
            setup: defs,
            expect: &["(no agents defined)"],
        },
        Case {
            name: "agents_root a file",
            config: "agents_root=$HOME/defs.txt\n",
            known: "f",
            setup: |fx| {
                defs(fx);
                write(&fx.root().join("defs.txt"), "x\n");
            },
            expect: &["(no agents defined)"],
        },
        Case {
            name: "agents_root a symlink",
            config: "agents_root=$HOME/deflink\n",
            known: "r",
            setup: |fx| {
                defs(fx);
                symlink("defs", &fx.root().join("deflink"));
            },
            expect: &["(no agents defined)"],
        },
    ]
}

/// Every entry under `root`, symlinks not followed: relative path to its
/// kind, bytes or link target, mode and mtime.
pub fn snapshot(root: &Path) -> BTreeMap<PathBuf, (String, Vec<u8>, u32, std::time::SystemTime)> {
    use std::os::unix::fs::PermissionsExt;
    fn go(
        base: &Path,
        dir: &Path,
        out: &mut BTreeMap<PathBuf, (String, Vec<u8>, u32, std::time::SystemTime)>,
    ) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let meta = std::fs::symlink_metadata(&p).expect("lstat");
            let ft = meta.file_type();
            let (kind, bytes) = if ft.is_symlink() {
                let t = std::fs::read_link(&p).expect("readlink");
                ("link", t.into_os_string().into_encoded_bytes())
            } else if ft.is_dir() {
                ("dir", Vec::new())
            } else {
                ("file", std::fs::read(&p).unwrap_or_default())
            };
            out.insert(
                p.strip_prefix(base).unwrap().to_path_buf(),
                (
                    kind.to_owned(),
                    bytes,
                    meta.permissions().mode(),
                    meta.modified().expect("mtime"),
                ),
            );
            if ft.is_dir() {
                go(base, &p, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    go(root, root, &mut out);
    out
}
