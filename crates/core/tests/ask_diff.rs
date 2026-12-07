//! Differential: bash `ai-ask` against `ask::run` on twin trees, with the
//! scriptable `stub` provider on both sides. Compared as bytes: stdout,
//! stderr, the status, every call (prompt, model, `<WORKDIR>`, timeout,
//! and the working directory's listing at call time), and every file under
//! the fixture root (tasks tree, agents root, journal) with its mode; each
//! side's tree is also compared with itself before and after, mtimes
//! included.
//!
//! Masks: `<TREE>` (the fixture root), `<WORKDIR>` (the call's temp
//! directory), and bash's own diagnostic prefix
//! (`<TREE>/app/ai-ask: line N: ` read as `ai-ask: `). A prompt cut inside
//! a character is compared lossily (the lossy-prompt family).

#[macro_use]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use support::ask::{
    Ax, BASE, Inv, PLUS_0530, Side, assert_untouched, bash_side, rust_side, shell_tree,
};
use support::propose::Bytes;

type Prepare<'a> = &'a dyn Fn(&Ax);

fn twins(cfg: &str, prepare: Prepare) -> (Ax, Ax) {
    let (b, r) = (Ax::new(cfg), Ax::new(cfg));
    prepare(&b);
    prepare(&r);
    (b, r)
}

/// `<TREE>/app/ai-ask: line N: ` (bash's own diagnostics) as `ai-ask: `.
fn bash_prefix(s: &mut Side) {
    let text = String::from_utf8_lossy(&s.stderr.0).into_owned();
    if !text.contains("/app/ai-ask: line ") {
        return;
    }
    let re = regex::Regex::new(r"(?m)^<TREE>/app/ai-ask: line [0-9]+: ").unwrap();
    s.stderr = Bytes(re.replace_all(&text, "ai-ask: ").into_owned().into_bytes());
}

/// Both prompts as `from_utf8_lossy` reads them; bash's must really be
/// cut (not UTF-8) for the case to mean something.
fn lossy_prompts(bash: &mut Side, rust: &mut Side) {
    assert!(
        bash.calls
            .iter()
            .any(|c| std::str::from_utf8(&c.prompt.0).is_err()),
        "no cut prompt"
    );
    for c in bash.calls.iter_mut().chain(rust.calls.iter_mut()) {
        c.prompt = Bytes(
            String::from_utf8_lossy(&c.prompt.0)
                .into_owned()
                .into_bytes(),
        );
    }
}

fn same(rust: &Side, bash: &Side, what: &str) {
    if rust == bash {
        return;
    }
    let (r, b) = (format!("{rust:#?}"), format!("{bash:#?}"));
    if r.len() + b.len() < 60_000 {
        pretty_assertions::assert_eq!(rust, bash, "{what}");
    }
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ask-diff-mismatch");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("rust.txt"), &r).unwrap();
    fs::write(dir.join("bash.txt"), &b).unwrap();
    panic!("{what}: sides differ, see {}", dir.display());
}

/// Runs `invs` in order on both twins; every pair must be equal, and no
/// invocation may change either tree. Returns the Rust sides.
fn compare_with(name: &str, cfg: &str, prepare: Prepare, invs: &[Inv], lossy: bool) -> Vec<Side> {
    eprintln!("case {name}");
    let (bx, rx) = twins(cfg, prepare);
    invs.iter()
        .enumerate()
        .map(|(i, inv)| {
            let what = format!("{name} #{i} {inv:?}");
            let mut bash = assert_untouched(&bx, &what, || bash_side(&bx, inv));
            bash_prefix(&mut bash);
            let mut rust = assert_untouched(&rx, &what, || rust_side(&rx, inv));
            if lossy {
                lossy_prompts(&mut bash, &mut rust);
            }
            same(&rust, &bash, &what);
            rust
        })
        .collect()
}

fn compare(name: &str, cfg: &str, prepare: Prepare, invs: &[Inv]) -> Vec<Side> {
    compare_with(name, cfg, prepare, invs, false)
}

/// The shell tree plus: agents sorted around `-` (`mail-ops`), a
/// symlinked agent directory, a dotdir, a directory with no charter, a
/// domain over 70 bytes cut inside `é`, and routines `a.md`, `a-b.md`,
/// `Foo.md` (raw slug vs normalised memory path) and a dotfile.
fn listing_tree(ax: &Ax) {
    shell_tree(ax);
    ax.put(
        "agents/mail-ops/AGENT.md",
        format!("## Domain\n{}é and more\n", "d".repeat(69)),
    );
    ax.put("agents/mail-ops/routines/a.md", "## Kind: monitor\nA\n");
    ax.put("agents/mail-ops/routines/a-b.md", "## Kind: monitor\nAB\n");
    ax.put("agents/mail-ops/routines/Foo.md", "## Kind: monitor\nFOO\n");
    ax.put(
        "agents/mail-ops/routines/.hidden.md",
        "## Kind: monitor\nHID\n",
    );
    ax.put("tasks/scheduled/a-b.md", "## Kind: monitor\nAB-PUB\n");
    ax.put("tasks/scheduled/Foo.md", "## Kind: monitor\nFOO-PUB\n");
    ax.put("elsewhere/real/AGENT.md", "## Domain: Linked in\n");
    ax.put("elsewhere/real/routines/r.md", "## Kind: monitor\nR\n");
    std::os::unix::fs::symlink(ax.path("elsewhere/real"), ax.path("agents/linked")).unwrap();
    ax.put(".hidden-agent", "");
    ax.put("agents/.dot/AGENT.md", "## Domain: hidden\n");
    fs::create_dir_all(ax.path("agents/nocharter/routines")).unwrap();
    ax.put("agents/nocharter/routines/x.md", "x\n");
    ax.put("agents/plain/AGENT.md", "no domain here\n");
}

#[test]
fn listing_matches_bash() {
    bashref_test!();
    let sides = compare(
        "listing",
        BASE,
        &listing_tree,
        &[Inv::list(), Inv::ask("", &[])],
    );
    // Measured: the glob sorts whole paths, so `mail-ops/` precedes `mail/`.
    let out = sides[0].out();
    let pos = |n: &str| {
        out.find(&format!("  {n} "))
            .unwrap_or_else(|| panic!("{n}: {out}"))
    };
    assert!(
        pos("mail-ops") < pos("mail") && pos("idle") < pos("linked"),
        "{out}"
    );
    assert!(!out.contains(".dot") && !out.contains("nocharter"), "{out}");
    compare("empty agents root", BASE, &|_: &Ax| {}, &[Inv::list()]);
    compare(
        "no agents_root, no app/agents",
        "ask_runner=stub\n",
        &|_: &Ax| {},
        &[Inv::list()],
    );
    compare(
        "no agents_root, app/agents",
        "ask_runner=stub\n",
        &|ax: &Ax| {
            ax.put("app/agents/x/AGENT.md", "## Domain: default root\n");
        },
        &[Inv::list(), Inv::context("x")],
    );
    compare(
        "agents_root with a trailing slash",
        "ask_runner=stub\nagents_root=$HOME/agents/\n",
        &listing_tree,
        &[Inv::list(), Inv::context("idle")],
    );
}

#[test]
fn refusals_match_bash() {
    bashref_test!();
    let cfg_missing = "ask_runner=stub\nagents_root=$HOME/missing\n";
    compare(
        "refusals",
        BASE,
        &listing_tree,
        &[
            Inv::ask("A", &["hi"]),
            Inv::ask("a/b", &["hi"]),
            Inv::ask("../mail", &["hi"]),
            Inv::ask("mail_x", &["hi"]),
            Inv::ask("nosuch", &["hi"]),
            Inv::ask("nocharter", &["hi"]),
            Inv::ask("mail", &[]),
            Inv::ask("mail", &[]).stdin(""),
            Inv::ask("mail", &[]).stdin(" \n\t\n"),
            Inv::ask("mail", &["  "]),
            // A non-empty argument: stdin is not read.
            Inv::ask("mail", &[" "]).stdin("a real question\n"),
        ],
    );
    // The explicit-missing warning comes first, on every path.
    compare(
        "explicit missing agents_root",
        cfg_missing,
        &shell_tree,
        &[
            Inv::list(),
            Inv::ask("A", &["hi"]),
            Inv::ask("mail", &["hi"]),
            Inv::context("mail"),
        ],
    );
}

/// The context's cases: published vs draft, never run, a `.run` with
/// non-digits, a memory with and without `report=` (the last match wins,
/// `basename` of `../x.md` and of `dir/`), a snapshot over 4000 bytes cut
/// inside `é`, a charter over 6000 bytes.
fn context_tree(ax: &Ax) {
    listing_tree(ax);
    let s = "tasks/scheduled/.state";
    // mail-ops: a.md never run; a-b.md published, `.run` "17x59..." with
    // the digits of RUN_EPOCH split; Foo.md published, no `.run`.
    ax.put(&format!("{s}/a-b.run"), "1791x231180 tail\nsecond 1\n");
    ax.put(
        &format!("{s}/a-b.memory.md"),
        "2026-10-01 | report=../up/first.md, more\n2026-10-02 | report=dir/, report=../x.md\n",
    );
    ax.put("brain/personal/journal/x.md", "X-REPORT\n");
    ax.put(
        &format!("{s}/foo.memory.md"),
        "2026-10-03 | perm=propose | signal=no | nothing to report\n",
    );
    ax.put(
        &format!("{s}/Foo.snapshot.md"),
        format!("{}é{}\n", "s".repeat(3999), "t".repeat(10)),
    );
    ax.put(&format!("{s}/a.snapshot.md"), "small snapshot\n");
    ax.put(
        "agents/mail-ops/AGENT.md",
        format!("## Domain: big\n{}\n", "c".repeat(7000)),
    );
}

#[test]
fn context_matches_bash() {
    bashref_test!();
    compare(
        "context",
        BASE,
        &context_tree,
        &[
            Inv::context("mail"),
            Inv::context("mail-ops"),
            Inv::context("idle"),
            Inv::context("linked"),
            Inv::context("plain"),
            Inv::context("mail").zone(PLUS_0530),
            // --context with a question: the question is ignored.
            Inv {
                context: true,
                ..Inv::ask("mail", &["ignored"])
            },
        ],
    );
    // Every cap exceeded (definition 6000, ledger 100000, report 4000),
    // and NULs in the context: printed raw by --context, dropped with a
    // warning by `$(ask_context)`.
    let sides = compare(
        "caps and NULs",
        BASE,
        &|ax: &Ax| {
            shell_tree(ax);
            let s = "tasks/scheduled/.state";
            ax.put(
                "tasks/scheduled/inbound.md",
                format!("DEF\0{}\n", "d".repeat(7000)),
            );
            let mut ledger = "2026-10-05 | ok\n".repeat(7000);
            ledger.push_str("2026-10-06 | report=big.md\n");
            ax.put(&format!("{s}/inbound.memory.md"), ledger);
            ax.put(
                "brain/personal/journal/big.md",
                format!("{}\n", "r".repeat(5000)),
            );
            ax.answer(0, None, "ok\n");
        },
        &[Inv::context("mail"), Inv::ask("mail", &["q"])],
    );
    let out = sides[0].out();
    for want in [
        "[truncated: 6000 of 7005 bytes shown]",
        "[truncated: 100000 of 112027 bytes shown]",
        "[truncated: 4000 of 5001 bytes shown]",
    ] {
        assert!(out.contains(want), "{want}");
    }
    assert!(sides[0].stdout.0.contains(&0), "--context prints the NUL");
    assert_eq!(
        sides[1].err(),
        "ai-ask: warning: command substitution: ignored null byte in input\n"
    );
    // `.run` values `date` may refuse or that overflow.
    let sides = compare(
        "run stamps",
        BASE,
        &|ax: &Ax| {
            shell_tree(ax);
            ax.put("agents/mail/routines/b.md", "B\n");
            ax.put("tasks/scheduled/b.md", "B-PUB\n");
            ax.put("tasks/scheduled/.state/b.run", "99999999999999999999\n");
            ax.put("agents/mail/routines/c.md", "C\n");
            ax.put("tasks/scheduled/c.md", "C-PUB\n");
            ax.put("tasks/scheduled/.state/c.run", "-5\n");
            ax.put("agents/mail/routines/d.md", "D\n");
            ax.put("tasks/scheduled/d.md", "D-PUB\n");
            ax.put("tasks/scheduled/.state/d.run", "no digits\n");
        },
        &[Inv::context("mail")],
    );
    // Measured: `date` refuses the 20 digits and the line ends empty.
    let (out, err) = (sides[0].out(), sides[0].err());
    assert!(
        err.contains("date: invalid date '@99999999999999999999'"),
        "{err}"
    );
    assert!(out.contains("Status: published; last run \n"), "{out}");
    assert!(
        out.contains("Status: published; last run 1970-01-01 00:00\n"),
        "{out}"
    );
}

/// A routine whose slug reduces to empty (` .md`): `agent_memory_path`
/// fails. Under `--context` errexit stops the script after the partial
/// output; inside the prompt's `$(ask_context)` it does not.
#[test]
fn errexit_routine_matches_bash() {
    bashref_test!();
    let prepare = |ax: &Ax| {
        shell_tree(ax);
        ax.put("agents/mail/routines/ .md", "BLANK-SLUG\n");
        // A literal `.md` is a dotfile: the glob skips it.
        ax.put("agents/mail/routines/.md", "DOT-MD\n");
        ax.put("agents/mail/routines/z.md", "AFTER\n");
        ax.answer(0, None, "fine\n");
    };
    let sides = compare(
        "errexit",
        BASE,
        &prepare,
        &[Inv::context("mail"), Inv::ask("mail", &["q"])],
    );
    assert_eq!(sides[0].status, 1, "{:?}", sides[0]);
    assert_eq!(sides[1].status, 0, "{:?}", sides[1]);
    // ` .md` sorts first: --context stops right after its ledger header.
    let out = sides[0].out();
    assert!(
        out.ends_with("=== ROUTINE   ===\nStatus: NOT published (defined only; it does not run)\n\n--- definition ---\nBLANK-SLUG\n\n--- memory ledger (one line per conclusive run, oldest first) ---\n"),
        "{out}"
    );
    assert!(!out.contains("AFTER"), "{out}");
    let p = String::from_utf8_lossy(&sides[1].calls[0].prompt.0).into_owned();
    assert!(p.contains("AFTER") && !p.contains("DOT-MD"), "{p}");
}

#[test]
fn questions_match_bash() {
    bashref_test!();
    let answers = |ax: &Ax| {
        context_tree(ax);
        for i in 1..=6 {
            ax.respond(i, 0, None, format!("answer {i}\n\n\n"));
        }
    };
    compare(
        "questions",
        BASE,
        &answers,
        &[
            Inv::ask("mail", &["when", "did", "it", "run?"]),
            Inv::ask("mail", &[]).stdin("from stdin\n\n"),
            Inv::ask("mail", &[]).stdin(b"nul\0in it\n".as_slice()),
            Inv::ask("mail", &["a  'quoted' $HOME `x` question"]),
            Inv::ask("idle", &["anything?"]),
            Inv::ask("mail", &["q"]).zone(PLUS_0530),
        ],
    );
    // The snapshot cut inside `é` reaches the prompt: lossy.
    compare_with(
        "cut prompt",
        BASE,
        &|ax: &Ax| {
            context_tree(ax);
            ax.answer(0, None, "ok\n");
        },
        &[Inv::ask("mail-ops", &["q"])],
        true,
    );
    // ask_model goes through the provider's alias.
    compare(
        "model alias",
        &format!("{BASE}ask_model=big\n"),
        &|ax: &Ax| {
            shell_tree(ax);
            ax.answer(0, None, "ok\n");
        },
        &[Inv::ask("mail", &["q"])],
    );
    // ask_runner unset: default_runner.
    compare(
        "default_runner",
        "default_runner=stub\nagents_root=$HOME/agents\n",
        &|ax: &Ax| {
            shell_tree(ax);
            ax.answer(0, None, "ok\n");
        },
        &[Inv::ask("mail", &["q"])],
    );
}

#[test]
fn call_failures_match_bash() {
    bashref_test!();
    compare(
        "no runner",
        "ask_runner=\ndefault_runner=\nagents_root=$HOME/agents\n",
        &shell_tree,
        &[Inv::ask("mail", &["q"])],
    );
    compare(
        "unusable provider",
        "ask_runner=nosuch\nagents_root=$HOME/agents\n",
        &shell_tree,
        &[Inv::ask("mail", &["q"])],
    );
    compare(
        "cooldown",
        BASE,
        &|ax: &Ax| {
            shell_tree(ax);
            ax.put("tasks/.auth-cooldown-stub", "");
        },
        &[Inv::ask("mail", &["q"])],
    );
    compare(
        "stale cooldown, upper-case runner",
        "ask_runner=STUB\nagents_root=$HOME/agents\nauth_cooldown_min=1\n",
        &|ax: &Ax| {
            shell_tree(ax);
            ax.answer(0, None, "called\n");
            let m = ax.put("tasks/.auth-cooldown-stub", "");
            let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
            fs::File::options()
                .write(true)
                .open(m)
                .unwrap()
                .set_modified(old)
                .unwrap();
        },
        &[Inv::ask("mail", &["q"])],
    );
    let outcomes = |ax: &Ax| {
        shell_tree(ax);
        let replies: [(i32, Option<&str>, &[u8]); 8] = [
            (0, Some("STUB-AUTH-FAIL"), b""),
            (124, None, b"partial\n"),
            (0, None, b""),
            (3, None, b" \n\t\n"),
            (0, None, b"first line\nwith\0nul\n"),
            (0, None, b"caf\xe9 latin-1\n"),
            (2, None, b"answered anyway\n"),
            (0, None, b"STUB-AUTH-FAIL quoted in the answer\n"),
        ];
        for (i, (rc, e, t)) in replies.iter().enumerate() {
            ax.respond(i + 1, *rc, *e, t);
        }
    };
    compare(
        "outcomes",
        BASE,
        &outcomes,
        &(0..8).map(|_| Inv::ask("mail", &["q"])).collect::<Vec<_>>(),
    );
}

#[test]
fn tty_line_matches_bash() {
    bashref_test!();
    let sides = compare(
        "stderr is a terminal",
        BASE,
        &|ax: &Ax| {
            shell_tree(ax);
            ax.respond(1, 0, None, "ok\n");
            ax.respond(2, 0, None, "");
        },
        &[
            Inv::ask("mail", &["q"]).tty(),
            Inv::ask("mail", &["q"]).tty(),
            Inv::context("mail").tty(),
            // Stdin a terminal too: not read, so no question.
            Inv::ask("mail", &[]).tty(),
        ],
    );
    assert_eq!(sides[0].err(), "asking mail (runner stub)...\n");
    assert_eq!(sides[3].status, 2, "{:?}", sides[3]);
    assert!(
        sides[3]
            .err()
            .starts_with("ai-ask: no question for 'mail'\nUsage:")
    );
    assert_eq!(
        sides[1].err(),
        "asking mail (runner stub)...\nai-ask: empty answer (exit 0)\n"
    );
}

/// Unreadable state files: an ordinary user only (root reads them).
#[test]
fn ask_nonroot_matches_bash() {
    bashref_test!();
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root ignores mode bits");
        return;
    }
    let prepare = |ax: &Ax| {
        shell_tree(ax);
        ax.answer(0, None, "ok\n");
        for f in ["inbound.snapshot.md", "inbound.memory.md"] {
            let p = ax.path(&format!("tasks/scheduled/.state/{f}"));
            fs::set_permissions(&p, fs::Permissions::from_mode(0o000)).unwrap();
        }
    };
    let sides = compare(
        "unreadable state",
        BASE,
        &prepare,
        &[Inv::context("mail"), Inv::ask("mail", &["q"])],
    );
    // --context stops at the unreadable ledger; the prompt goes on.
    assert_eq!(sides[0].status, 1, "{:?}", sides[0]);
    assert_eq!(sides[1].status, 0, "{:?}", sides[1]);
    eprintln!("measured stderr (context): {}", sides[0].err());
    eprintln!("measured stderr (prompt): {}", sides[1].err());
}
