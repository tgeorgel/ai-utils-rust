//! `reference/ai-utils/tests/test_operator_routes.py`, ported case by case:
//! each test is named after its Python twin and asserts what it asserts,
//! running `scheduled::jobs_run` with `--force` (or `--dry-run
//! --show-prompt`) through the same `fake` provider (`ai_run` copies the
//! canned response) and the same recording mailer.
//!
//! The Python test passes `FAKE_RESPONSE`, `MAIL_LOG` and `MAIL_EXIT`
//! through the environment; here they are written into the provider and the
//! mailer, so no test touches the process environment.
mod support;

use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};
use support::launcher::Fixture;
use support::sched::{Inv, MAILER, Side, fixture, rust_side, serial};

/// The Python test's `PROVIDER`, with `$FAKE_RESPONSE` written in.
const PROVIDER: &str = r#"
ai_run() { cat "$FAKE_RESPONSE" > "$5"; return 0; }
ai_json_text() { cat "$1"; }
ai_usage_table() { :; }
ai_is_auth_failure() { return 1; }
ai_model_alias() { printf '%s\n' "$1"; }
ai_preamble_extra() { :; }
"#;

const SNAPSHOT: &str = "===SNAPSHOT===\nstate\n===END===\n===SIGNAL===\nno\n===END===\n";
const MAIL: &str = "agent_mail_to=op@example.test\nagent_mail_reply_to=op+agent@example.test\n";

struct T {
    fx: Fixture,
    cfg: String,
}

impl T {
    /// `setUp`: the `fake` provider, the mailer, `config` with the mail
    /// lines, `tasks/scheduled/` and no `tasks/inbox`.
    fn new() -> T {
        let (fx, _) = fixture("");
        let response = fx.root().join("response.txt");
        std::fs::write(
            fx.root().join("app/providers/fake.sh"),
            PROVIDER.replace("$FAKE_RESPONSE", &response.to_string_lossy()),
        )
        .unwrap();
        std::fs::create_dir_all(fx.tasks().join("scheduled")).unwrap();
        let mut t = T {
            fx,
            cfg: String::new(),
        };
        t.config(MAIL);
        t
    }

    fn config(&mut self, extra: &str) {
        let root = self.fx.root().display().to_string();
        self.cfg = self.fx.config(&format!(
            "default_runner=fake\nbrain_root={root}/brain\nagent_mail_cmd={root}/fakemail\n{extra}"
        ));
    }

    /// The mailer with `MAIL_EXIT=1`: it records the call, then fails.
    fn mail_exit_1(&self) {
        let mailer = MAILER
            .replace("$MAIL_LOG", &self.fx.root().join("mail").to_string_lossy())
            .replace("${MAIL_EXIT:-0}", "1");
        std::fs::write(self.fx.root().join("fakemail"), mailer).unwrap();
    }

    fn tasks(&self) -> &Path {
        self.fx.tasks()
    }
    fn briefs(&self) -> PathBuf {
        self.tasks().join("briefs")
    }
    fn state(&self) -> PathBuf {
        self.tasks().join("scheduled/.state")
    }

    /// `job(perm, agent, routes)`; `routes: None` writes no `## Routes`.
    fn job(&self, perm: &str, agent: bool, routes: Option<&str>) {
        let mut head = String::from("## Kind: monitor\n## Schedule: daily\n");
        if agent {
            head.push_str(&format!("## Agent: liaison\n## Permission: {perm}\n"));
            if let Some(r) = routes {
                head.push_str(&format!("## Routes: {r}\n"));
            }
        }
        std::fs::write(
            self.tasks().join("scheduled/watch.md"),
            format!("{head}\nWatch something.\n"),
        )
        .unwrap();
    }

    fn agent(&self, perm: &str) {
        self.job(perm, true, Some("Message, brief"));
    }

    fn run_inv(&self, response: &str, inv: Inv) -> Side {
        std::fs::write(self.fx.root().join("response.txt"), response).unwrap();
        rust_side(&self.fx, &self.cfg, &inv).0
    }

    fn run_job(&self, response: &str) -> Side {
        self.run_inv(response, Inv::force())
    }

    fn prompt(&self) -> String {
        let r = self.run_inv(
            "",
            Inv {
                force: true,
                ..Inv::show_prompt()
            },
        );
        assert_eq!(r.status, 0, "{}", r.stderr);
        r.stdout
    }

    /// `(args lines, body)` of each mail, in call order.
    fn mails(&self) -> Vec<(Vec<String>, String)> {
        support::sched::mails(&self.fx)
            .into_iter()
            .map(|m| {
                (
                    String::from_utf8(m.args)
                        .unwrap()
                        .lines()
                        .map(str::to_owned)
                        .collect(),
                    String::from_utf8(m.body).unwrap(),
                )
            })
            .collect()
    }

    fn brief_names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.briefs())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

fn blocks(message: &str, brief: &str) -> String {
    format!(
        "{SNAPSHOT}===MESSAGE===\nsubject: {message}\n---\nb\n===END===\n===BRIEF===\nslug: {brief}\n---\nb\n===END===\n"
    )
}

// ── prompt gating ───────────────────────────────────────────────────────

#[test]
fn test_routes_offered_only_to_agent_routines_above_read() {
    let _s = serial();
    let t = T::new();
    t.agent("propose");
    assert!(t.prompt().contains("5. OPERATOR ROUTES"));
    t.agent("read");
    assert!(!t.prompt().contains("OPERATOR ROUTES"));
    t.job("propose", false, None);
    assert!(!t.prompt().contains("OPERATOR ROUTES"));
}

#[test]
fn test_routes_are_opt_in_per_routine() {
    let _s = serial();
    let t = T::new();
    t.job("propose", true, None);
    assert!(!t.prompt().contains("OPERATOR ROUTES"));
    let r = t.run_job(&blocks("s", "x"));
    assert!(
        r.stdout.contains("no 'message' in ## Routes"),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains("no 'brief' in ## Routes"), "{}", r.stdout);
    assert_eq!(t.mails(), vec![]);
    assert!(!t.briefs().exists());
}

#[test]
fn test_single_route_grants_only_itself() {
    let _s = serial();
    let t = T::new();
    t.job("propose", true, Some("brief, bogus"));
    let p = t.prompt();
    assert!(p.contains("This routine has no message route"), "{p}");
    assert!(p.contains("===BRIEF===\nslug:"), "{p}");
    t.run_job(&blocks("s", "only"));
    assert_eq!(t.mails(), vec![]);
    assert!(t.briefs().join("only-brief.md").exists());
}

#[test]
fn test_routes_header_not_fed_back_as_instructions() {
    let _s = serial();
    let t = T::new();
    t.agent("propose");
    assert!(!t.prompt().contains("## Routes"));
}

#[test]
fn test_message_route_withdrawn_when_unconfigured() {
    let _s = serial();
    let mut t = T::new();
    t.config("");
    t.agent("propose");
    let p = t.prompt();
    assert!(p.contains("No message route is configured"), "{p}");
    assert!(!p.contains("===MESSAGE===\nsubject:"), "{p}");
}

// ── delivery ────────────────────────────────────────────────────────────

#[test]
fn test_messages_and_brief_delivered() {
    let _s = serial();
    let t = T::new();
    t.agent("propose");
    let r = t.run_job(&format!(
        "{SNAPSHOT}===MESSAGE===\nsubject: [conv-1] draft\n---\nHello\n===END===\n===BRIEF===\nslug: demo-topic\n---\n# Brief\nbody\n===END===\n"
    ));
    assert_eq!(r.status, 0, "{}", r.stderr);
    let mails = t.mails();
    assert_eq!(mails.len(), 1);
    let (args, body) = &mails[0];
    assert_eq!(
        args,
        &[
            "-s",
            "[liaison] [conv-1] draft",
            "-S",
            "reply-to=op+agent@example.test",
            "-.",
            "op@example.test"
        ]
    );
    assert_eq!(body, "Hello\n");
    assert_eq!(
        std::fs::read_to_string(t.briefs().join("demo-topic-brief.md")).unwrap(),
        "# Brief\nbody\n"
    );
    let memory = std::fs::read_to_string(t.state().join("watch.memory.md")).unwrap();
    assert!(memory.contains("messages=1, briefs=demo-topic"), "{memory}");
    assert!(t.state().join("watch.run").exists());
}

#[test]
fn test_brief_name_cannot_escape_briefs() {
    let _s = serial();
    let t = T::new();
    t.agent("propose");
    t.run_job(&format!(
        "{SNAPSHOT}===BRIEF===\nslug: ../../inbox/evil.md\n---\nx\n===END===\n"
    ));
    assert!(!t.tasks().join("inbox").exists());
    assert_eq!(t.brief_names(), ["evil-brief.md"]);
}

#[test]
fn test_existing_brief_never_overwritten() {
    let _s = serial();
    let t = T::new();
    t.agent("propose");
    std::fs::create_dir_all(t.briefs().join("done")).unwrap();
    std::fs::write(t.briefs().join("done/old-brief.md"), "original\n").unwrap();
    let r = t.run_job(&format!(
        "{SNAPSHOT}===BRIEF===\nslug: old\n---\nnew\n===END===\n"
    ));
    assert!(r.stdout.contains("already exists"), "{}", r.stdout);
    assert!(!t.briefs().join("old-brief.md").exists());
    assert_eq!(
        std::fs::read_to_string(t.briefs().join("done/old-brief.md")).unwrap(),
        "original\n"
    );
}

#[test]
fn test_caps_are_enforced() {
    let _s = serial();
    let mut t = T::new();
    t.config("agent_mail_to=op@example.test\nagent_messages_max=1\nagent_briefs_max=1\n");
    t.agent("propose");
    let msg = |n| format!("===MESSAGE===\nsubject: s{n}\n---\nb\n===END===\n");
    let brief = |n| format!("===BRIEF===\nslug: b{n}\n---\nb\n===END===\n");
    t.run_job(&format!(
        "{SNAPSHOT}{}{}{}{}",
        msg(1),
        msg(2),
        brief(1),
        brief(2)
    ));
    assert_eq!(t.mails().len(), 1);
    assert_eq!(t.brief_names(), ["b1-brief.md"]);
}

#[test]
fn test_failed_send_makes_run_inconclusive() {
    let _s = serial();
    let t = T::new();
    t.agent("propose");
    t.mail_exit_1();
    let r = t.run_job(&blocks("s", "later"));
    assert!(r.stdout.contains("FAILED to send"), "{}", r.stdout);
    assert!(!t.briefs().exists());
    assert!(!t.state().join("watch.run").exists());
    assert!(!t.state().join("watch.snapshot.md").exists());
    assert!(!t.state().join("watch.memory.md").exists());
}

#[test]
fn test_read_permission_refuses_routes() {
    let _s = serial();
    let t = T::new();
    t.agent("read");
    let r = t.run_job(&blocks("s", "x"));
    assert!(r.stdout.contains("refused"), "{}", r.stdout);
    assert_eq!(t.mails(), vec![]);
    assert!(!t.briefs().exists());
}

#[test]
fn test_plain_job_output_is_never_scanned() {
    let _s = serial();
    let t = T::new();
    t.job("propose", false, None);
    let r = t.run_job(&blocks("s", "x"));
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.mails(), vec![]);
    assert!(!t.briefs().exists());
    assert!(!r.stdout.contains("brief"), "{}", r.stdout);
}

#[test]
fn test_unconfigured_mail_refuses_message_but_writes_brief() {
    let _s = serial();
    let mut t = T::new();
    t.config("");
    t.agent("propose");
    let r = t.run_job(&blocks("s", "kept"));
    assert!(
        r.stdout.contains("no agent_mail_to configured"),
        "{}",
        r.stdout
    );
    assert_eq!(t.mails(), vec![]);
    assert!(t.briefs().join("kept-brief.md").exists());
}
