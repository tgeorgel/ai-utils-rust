//! The planner kind of `scheduled::jobs_run`: the `read` skip, the cap
//! (counted on stubs written, not parsed), `NONE` as a successful run, the
//! done context's order and the prompt texts. The byte comparison with bash
//! is `scheduled_planner_diff.rs`.
#[macro_use]
mod support;

use ai_core::scheduled::planner::{PROMPT, planner_prompt};
use pretty_assertions::assert_eq;
use std::time::{Duration, SystemTime};
use support::bashref::{assigned, joined};
use support::launcher::Fixture;
use support::sched::{Inv, fixed_now, fixture, job, rust_side, serial, set_mtime};

const RUNNER: &str = "default_runner=fake\n";

fn planner(extra: &str) -> String {
    format!("## Kind: planner\n## Schedule: daily\n{extra}\nPlan ahead.\n")
}

fn put(fx: &Fixture, rel: &str, text: &str) {
    let p = fx.tasks().join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn state(fx: &Fixture) -> std::path::PathBuf {
    fx.tasks().join("scheduled/.state")
}

fn stub(slug: &str) -> String {
    format!(
        "===SUGGESTION===\nslug: {slug}\nproject: demo\nkind: same-project\n---\n# {slug}\n\n## Project\ndemo\n\nDo it.\n===END===\n"
    )
}

#[test]
fn read_planner_skips_before_call() {
    let _s = serial();
    let (fx, cfg) = fixture(RUNNER);
    job(
        &fx,
        "p.md",
        &planner("## Agent: ops\n## Permission: read\n"),
    );
    // Skipped before the cooldown check: only the read line prints.
    put(&fx, ".auth-cooldown-fake", "");
    set_mtime(
        &fx.tasks().join(".auth-cooldown-fake"),
        SystemTime::from(fixed_now()),
    );
    for inv in [Inv::force(), Inv::show_prompt()] {
        let (side, _) = rust_side(&fx, &cfg, &inv);
        assert_eq!(
            side.stdout,
            "ai-scheduled: job 'p': permission 'read' — a planner cannot propose under this permission, skipping\n"
        );
        assert!(side.calls.is_empty());
        assert!(!state(&fx).exists(), "no .run, no memory");
    }
}

#[test]
fn cap_counts_written_not_parsed() {
    let _s = serial();
    let (fx, cfg) = fixture(&format!("{RUNNER}plan_ahead_max=2\n"));
    job(
        &fx,
        "p.md",
        &planner("## Agent: ops\n## Permission: propose\n"),
    );
    put(&fx, "backlog/taken.md", "x\n");
    fx.respond(
        1,
        0,
        None,
        &format!(
            "{}{}{}{}",
            stub("one"),
            stub("taken"),
            stub("three"),
            stub("four")
        ),
    );
    let (side, _) = rust_side(&fx, &cfg, &Inv::force());
    assert_eq!(
        side.stdout,
        "ai-scheduled: job 'p': wrote suggestion → one\n\
         ai-scheduled: job 'p': skip stub 'taken' (already in the pipeline)\n\
         ai-scheduled: job 'p': wrote suggestion → three\n\
         ai-scheduled: job 'p': planner wrote 2 suggestion(s), 2 skipped (cap 2)\n"
    );
    assert!(fx.tasks().join("suggestions/one.md").is_file());
    assert!(fx.tasks().join("suggestions/three.md").is_file());
    assert!(!fx.tasks().join("suggestions/four.md").exists());
    assert_eq!(
        side.notifications,
        ["ai-scheduled [fake]: Planner 2 ranked follow-up(s) in suggestions/ (from 'p')."]
    );
    let m = std::fs::read_to_string(state(&fx).join("p.memory.md")).unwrap();
    assert_eq!(
        m,
        "2026-12-06 09:41 | perm=propose | signal=yes | stubs=one,three\n"
    );
    assert!(state(&fx).join("p.run").is_file());
}

#[test]
fn none_is_a_successful_run() {
    let _s = serial();
    let (fx, cfg) = fixture(RUNNER);
    job(
        &fx,
        "p.md",
        &planner("## Agent: ops\n## Permission: propose\n"),
    );
    fx.respond(1, 0, None, "Nothing stands out.\nNONE\n");
    let (side, _) = rust_side(&fx, &cfg, &Inv::force());
    assert_eq!(
        side.stdout,
        "ai-scheduled: job 'p': planner proposed nothing worth queueing\n"
    );
    assert!(side.notifications.is_empty());
    assert!(state(&fx).join("p.run").is_file());
    let m = std::fs::read_to_string(state(&fx).join("p.memory.md")).unwrap();
    assert_eq!(m, "2026-12-06 09:41 | perm=propose | signal=no | nothing\n");
    assert!(!fx.tasks().join("suggestions").exists());

    // `NONE ` is not the line: it is parsed as stubs (none), and the run
    // is still stamped with the summary line.
    std::fs::remove_dir_all(state(&fx)).unwrap();
    fx.respond(2, 0, None, "NONE \n");
    let (side, _) = rust_side(&fx, &cfg, &Inv::force());
    assert_eq!(
        side.stdout,
        "ai-scheduled: job 'p': planner wrote 0 suggestion(s), 0 skipped (cap 5)\n"
    );
    assert!(state(&fx).join("p.run").is_file());
}

/// `ls -t done/*.md | head -15`: newest first, ties in name order, 15
/// entries taken before `[ -f ]` (a dangling symlink uses a slot), dotfiles
/// left out, `.task.md` files kept.
#[test]
fn done_context_newest_fifteen() {
    let _s = serial();
    let (fx, cfg) = fixture(RUNNER);
    job(&fx, "p.md", &planner(""));
    let base = SystemTime::from(fixed_now()) - Duration::from_secs(86_400);
    let done = fx.tasks().join("done");
    std::fs::create_dir_all(&done).unwrap();
    // 18 files at one instant (ties), one newer, one dotfile newest of all.
    for i in 0..18 {
        let p = done.join(format!("t{i:02}.md"));
        std::fs::write(&p, format!("# t\n## Summary\nsum {i}\n## Other\nx\n")).unwrap();
        set_mtime(&p, base);
    }
    let newest = done.join("z.task.md");
    std::fs::write(&newest, "no summary\n").unwrap();
    set_mtime(&newest, base + Duration::from_secs(60));
    let dot = done.join(".hidden.md");
    std::fs::write(&dot, "## Summary\nhidden\n").unwrap();
    set_mtime(&dot, base + Duration::from_secs(120));
    std::os::unix::fs::symlink(done.join("gone"), done.join("a-dangling.md")).unwrap();

    let (side, _) = rust_side(&fx, &cfg, &Inv::show_prompt());
    let start = side.stdout.find("--- RECENT COMPLETED WORK").unwrap();
    let end = side.stdout.find("--- PROJECT FILES").unwrap();
    let ctx = &side.stdout[start..end];
    let names: Vec<&str> = ctx.lines().filter_map(|l| l.strip_prefix("### ")).collect();
    // The dangling link (its own mtime, the newest) takes the first slot
    // and is then skipped; z.task.md; then t00..t12.
    let mut want = vec!["z.task.md".to_owned()];
    want.extend((0..13).map(|i| format!("t{i:02}.md")));
    assert_eq!(names, want, "{ctx}");
    assert!(ctx.contains("### z.task.md\n(no ## Summary section)\n\n"));
    assert!(ctx.contains("### t00.md\n## Summary\nsum 0\n\n"));
    assert!(!ctx.contains("hidden"));
}

#[test]
fn texts_derive_from_reference() {
    let src = support::bashref::cut_functions(
        &support::bashref::ai_scheduled_source(),
        &["dispatch_planner"],
    );
    assert_eq!(
        assigned(&src, "prompt", 0),
        joined(
            &PROMPT,
            &[
                "perm_block",
                "PLAN_AHEAD_MAX",
                "slug",
                "done_ctx",
                "proj_ctx",
                "queue_ctx",
                "fail_ctx",
                "mem_block"
            ]
        )
    );
    // A `$name` in a part is never expanded again.
    let p = planner_prompt(["", "5", "$slug", "$done_ctx", "", "", "", ""]);
    assert!(p.contains("by the '$slug' planner"), "{p}");
}
