//! `scheduled::agent`: the agent-layer texts and the memory ledger, Rust
//! only. The parity with bash `ai-scheduled` is in `scheduled_agent_diff.rs`.
//!
//! The expected texts are read out of `reference/ai-utils/ai-scheduled`
//! (the functions cut by name) and interpolated here, so these tests run
//! without bash.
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
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use support::bashref::{ai_scheduled_source, cut_functions};
use support::sched::fixed_now;

const PERMS: [Permission; 3] = [Permission::Read, Permission::Propose, Permission::Act];
const NONE_LINE: &str = "(none - this routine has no memory yet)";

fn settings(extra: &str) -> Settings {
    Settings::from_config(&Config::parse(extra, Path::new("/home/u")))
}

fn new_tree() -> (tempfile::TempDir, Tree) {
    let tmp = tempfile::tempdir().unwrap();
    let tree = Tree::new(tmp.path().join("tasks"));
    (tmp, tree)
}

fn ledger(tree: &Tree, slug: &str) -> std::path::PathBuf {
    tree.agent_memory_path(slug).unwrap()
}

fn write_ledger(tree: &Tree, slug: &str, bytes: &[u8]) {
    std::fs::create_dir_all(tree.sched_state()).unwrap();
    std::fs::write(ledger(tree, slug), bytes).unwrap();
}

fn heading() -> &'static str {
    "\n\n--- PRIOR RUNS (this routine's own memory: never repeat an action already listed here) ---\n"
}

#[test]
fn plain_job_gets_no_bytes() {
    let (_tmp, tree) = new_tree();
    write_ledger(
        &tree,
        "w",
        b"2026-12-01 10:00 | perm=act | signal=yes | x\n",
    );
    let s = settings("agent_mail_to=op@example.test\n");
    let both = [Route::Brief, Route::Message];
    for perm in [None, Some(Permission::Read), Some(Permission::Act)] {
        assert_eq!(permission_block(None, perm), "");
        assert_eq!(operator_routes_spec(None, perm, &both, &s), "");
        // An empty agent is no agent (bash `[ -n "$agent" ]`).
        assert_eq!(permission_block(Some(""), perm), "");
        assert_eq!(operator_routes_spec(Some(""), perm, &both, &s), "");
    }
    assert_eq!(agent_memory_block(&tree, "w", None, 40), "");
    assert_eq!(agent_memory_block(&tree, "w", Some(""), 40), "");
    // An agent with no permission (bash's `*) return 0`) gets nothing either.
    assert_eq!(permission_block(Some("a"), None), "");
    assert_eq!(operator_routes_spec(Some("a"), None, &both, &s), "");
}

#[test]
fn memory_trimmed_to_bound() {
    let (_tmp, tree) = new_tree();
    for i in 1..=45 {
        append_agent_memory(
            &tree,
            "Watch Job",
            Permission::Propose,
            "yes",
            &format!("run {i}"),
            40,
            fixed_now(),
        )
        .unwrap();
    }
    let text = std::fs::read_to_string(ledger(&tree, "watchjob")).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 40);
    assert_eq!(
        lines[0],
        "2026-12-06 09:41 | perm=propose | signal=yes | run 6"
    );
    assert_eq!(
        lines[39],
        "2026-12-06 09:41 | perm=propose | signal=yes | run 45"
    );
    assert!(text.ends_with("run 45\n"));
    // mktemp's 0600, kept by mv; no temp file left behind.
    let mode = std::fs::metadata(ledger(&tree, "watchjob"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let names: Vec<_> = std::fs::read_dir(tree.sched_state())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["watchjob.memory.md"]);

    // The block reads the same bounded tail, trailing newline stripped.
    let block = agent_memory_block(&tree, "WATCHJOB", Some("a"), 3);
    assert_eq!(block, format!("{}{}", heading(), lines[37..].join("\n")));
}

#[test]
fn memory_line_format_and_refused_slug() {
    let (_tmp, tree) = new_tree();
    append_agent_memory(&tree, "w", Permission::Act, "no", "", 40, fixed_now()).unwrap();
    append_agent_memory(&tree, "w", Permission::Read, "", "sent 1", 40, fixed_now()).unwrap();
    assert_eq!(
        std::fs::read_to_string(ledger(&tree, "w")).unwrap(),
        "2026-12-06 09:41 | perm=act | signal=no | nothing\n\
         2026-12-06 09:41 | perm=read | signal= | sent 1\n"
    );
    // The local time of `now`, not UTC.
    let east = fixed_now().with_timezone(&chrono::FixedOffset::east_opt(2 * 3600).unwrap());
    append_agent_memory(&tree, "e", Permission::Act, "yes", "x", 40, east).unwrap();
    assert_eq!(
        std::fs::read_to_string(ledger(&tree, "e")).unwrap(),
        "2026-12-06 11:41 | perm=act | signal=yes | x\n"
    );

    // A slug that reduces to nothing: no write, not even the state dir.
    let (_tmp2, tree2) = new_tree();
    append_agent_memory(&tree2, " \t", Permission::Act, "yes", "x", 40, fixed_now()).unwrap();
    assert!(!tree2.sched_state().exists());
    assert_eq!(agent_memory_block(&tree2, " \t", Some("a"), 40), "");
}

#[test]
fn memory_lines_zero_keeps_nothing() {
    // `agent_memory_lines=00` survives bash's `0)` case and `tail -n 00`
    // keeps no line: the ledger is emptied and the block reads as none.
    let (_tmp, tree) = new_tree();
    let lines = settings("agent_memory_lines=00\n").memory_lines;
    append_agent_memory(&tree, "w", Permission::Act, "yes", "x", lines, fixed_now()).unwrap();
    assert_eq!(std::fs::read(ledger(&tree, "w")).unwrap(), b"");
    write_ledger(&tree, "w", b"a\nb\n");
    assert_eq!(
        agent_memory_block(&tree, "w", Some("a"), lines),
        format!("{}{NONE_LINE}", heading())
    );
}

#[test]
fn memory_block_reads_like_bash() {
    let (_tmp, tree) = new_tree();
    let none = format!("{}{NONE_LINE}", heading());
    // Absent ledger, absent state dir.
    assert_eq!(agent_memory_block(&tree, "w", Some("a"), 40), none);
    for (bytes, want) in [
        (&b""[..], none.clone()),
        (b" \n\t\n\r\n", none.clone()),
        // Only the tail is tested for content: one real line followed by
        // 40 blank lines reads as none.
        (
            format!("real\n{}", "\n".repeat(40)).as_bytes(),
            none.clone(),
        ),
        (b"a\nb", format!("{}a\nb", heading())),
        // tail -n 3 is "b\n\n\n"; $(...) strips every trailing newline.
        (b"a\nb\n\n\n", format!("{}b", heading())),
        (b"  x  \n", format!("{}  x  ", heading())),
    ] {
        write_ledger(&tree, "w", bytes);
        let got = agent_memory_block(&tree, "w", Some("a"), 3);
        assert_eq!(got, want, "{bytes:?}");
    }
    // A directory in its place is not a regular file.
    std::fs::remove_file(ledger(&tree, "w")).unwrap();
    std::fs::create_dir(ledger(&tree, "w")).unwrap();
    assert_eq!(agent_memory_block(&tree, "w", Some("a"), 40), none);
}

#[test]
fn memory_lines_zero_or_junk_is_40() {
    for cfg in [
        "",
        "agent_memory_lines=\n",
        "agent_memory_lines=0\n",
        "agent_memory_lines=abc\n",
        "agent_memory_lines=-3\n",
        "agent_memory_lines= 5\n",
    ] {
        assert_eq!(settings(cfg).memory_lines, 40, "{cfg:?}");
    }
    assert_eq!(settings("agent_memory_lines=12\n").memory_lines, 12);
    assert_eq!(settings("agent_memory_lines=040\n").memory_lines, 40);
    // Bash keeps `00`, and `tail -n 00` reads no line.
    assert_eq!(settings("agent_memory_lines=00\n").memory_lines, 0);
    // GNU tail saturates a count too large for it.
    assert_eq!(
        settings("agent_memory_lines=99999999999999999999999\n").memory_lines,
        u32::MAX
    );
}

#[test]
fn routes_parse_case_commas_unknown() {
    let job = |v: &str| format!("## Kind: monitor\n## Routes: {v}\n\nbody\n");
    assert_eq!(
        routes_from_job(job("Message, BRIEF, bogus,brief").as_bytes()),
        [Route::Brief, Route::Message]
    );
    assert_eq!(routes_from_job(job("message").as_bytes()), [Route::Message]);
    assert_eq!(routes_from_job(job("messages briefs").as_bytes()), []);
    assert_eq!(routes_from_job(b"## Kind: monitor\n"), []);
    assert_eq!(
        routes_from_job(b"## Routes\nbrief\tMESSAGE\r\n"),
        [Route::Brief, Route::Message]
    );
}

/// The body of `name` in the reference.
fn body(name: &str) -> String {
    cut_functions(&ai_scheduled_source(), &[name])
}

/// The text between `start` (excluded) and the first `end` after it.
fn between<'a>(s: &'a str, start: &str, end: &str) -> &'a str {
    let from = s.find(start).unwrap_or_else(|| panic!("{start:?}")) + start.len();
    let len = s[from..].find(end).unwrap_or_else(|| panic!("{end:?}"));
    &s[from..from + len]
}

/// A double-quoted bash string with nothing but `$name` expansions in it.
fn plain(raw: &str) -> &str {
    assert!(!raw.contains(['\\', '`', '"']), "{raw}");
    raw
}

#[test]
fn cutter_handles_one_line_definitions() {
    let src = ai_scheduled_source();
    assert_eq!(
        cut_functions(&src, &["log"]),
        "log() { echo \"ai-scheduled: $*\"; }\n"
    );
    let pb = cut_functions(&src, &["permission_block"]);
    assert!(pb.starts_with("permission_block() {\n"), "{pb}");
    assert!(pb.ends_with("\n}\n"), "{pb}");
}

#[test]
fn texts_derive_from_reference() {
    let pb = body("permission_block");
    let txt = plain(between(&pb, "    txt=\"", "\"\n"));
    for (perm, word) in PERMS.iter().zip(["read", "propose", "act"]) {
        let rule = plain(between(
            &pb,
            &format!("        {word})\n            rule=\""),
            "\"\n",
        ));
        let want = txt
            .replace("$agent", "watcher")
            .replace("$perm", word)
            .replace("$rule", rule);
        assert!(!want.contains('$'), "{want}");
        assert_eq!(
            permission_block(Some("watcher"), Some(*perm)),
            format!("\n\n{want}")
        );
    }
    assert!(pb.contains("    printf '\\n\\n%s' \"$txt\"\n}"), "{pb}");

    let mb = body("agent_memory_block");
    let none = plain(between(&mb, "    recent=\"", "\"\n"));
    let head = plain(between(
        &mb,
        "printf '\\n\\n%s\\n%s' \\\n        \"",
        "\" \\\n",
    ));
    assert_eq!(none, NONE_LINE);
    assert_eq!(format!("\n\n{head}\n"), heading());

    let rs = body("operator_routes_spec");
    let item = plain(between(&rs, "    printf '\\n\\n%s' \"", "\n\n$msg_spec"));
    assert!(rs.contains("\n\n$msg_spec\n\n$brief_spec\"\n}"), "{rs}");
    let no_msg = plain(between(
        &rs,
        "grep -qx message; then\n        msg_spec=\"",
        "\"\n",
    ));
    let msg_on = plain(between(
        &rs,
        "[ -n \"$AGENT_MAIL_TO\" ]; then\n        msg_spec=\"",
        "\"\n",
    ));
    let msg_off = plain(between(&rs, "    else\n        msg_spec=\"", "\"\n"));
    let brief_on = plain(between(
        &rs,
        "grep -qx brief; then\n        brief_spec=\"",
        "\"\n",
    ));
    let brief_off = plain(between(&rs, "    else\n        brief_spec=\"", "\"\n"));

    for (cfg, mm, bm) in [
        ("agent_mail_to=op@example.test\n", "3", "2"),
        (
            "agent_mail_to=op@example.test\nagent_messages_max=03\nagent_briefs_max=00\n",
            "03",
            "00",
        ),
        ("agent_messages_max=1\nagent_briefs_max=1\n", "1", "1"),
    ] {
        let s = settings(cfg);
        let mail = s.mail_to.is_some();
        for routes in [
            &[][..],
            &[Route::Message],
            &[Route::Brief],
            &[Route::Brief, Route::Message],
        ] {
            for perm in PERMS {
                let got = operator_routes_spec(Some("watcher"), Some(perm), routes, &s);
                if perm == Permission::Read || routes.is_empty() {
                    assert_eq!(got, "", "{perm:?} {routes:?}");
                    continue;
                }
                let msg = if !routes.contains(&Route::Message) {
                    no_msg.to_owned()
                } else if mail {
                    msg_on.replace("$AGENT_MESSAGES_MAX", mm)
                } else {
                    msg_off.to_owned()
                };
                let brief = if routes.contains(&Route::Brief) {
                    brief_on.replace("$AGENT_BRIEFS_MAX", bm)
                } else {
                    brief_off.to_owned()
                };
                let want = format!("\n\n{item}\n\n{msg}\n\n{brief}");
                assert!(!want.contains('$'), "{want}");
                assert_eq!(got, want, "{cfg:?} {perm:?} {routes:?}");
            }
        }
    }
}
