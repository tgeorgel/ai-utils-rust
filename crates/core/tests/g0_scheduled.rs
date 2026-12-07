//! G0 scheduled scenarios end to end (spec §7), on the harness in
//! `support/g0.rs`: job sweeps (`G0::jobs_once`, `scheduled::jobs_run` on
//! the G0 clock with the recording mailer), the human's promotion out of
//! `backlog-for-review/` or `suggestions/` (`G0::promote_from`), the 1b-4
//! brief launcher (`G0::decompose_once`) and unattended task sweeps
//! (`G0::drive`). Every agent call, the jobs' included, takes the next
//! scripted stub response. Rust only.
#[macro_use]
mod support;

use ai_core::brief::decompose::DecomposeOutcome;
use ai_core::brief::launch::LaunchOutcome;
use ai_core::scheduled::JobsOutcome;
use ai_core::sweep::SweepOutcome;
use std::fs;
use support::g0::*;

/// Scripts call `n` (1-based) to return `text`.
fn respond(g: &G0, n: usize, text: &str) {
    g.fx.respond(n, 0, None, text);
}

/// Scripts calls `n` and `n + 1` as one task's work and its passing grade.
fn script_task(g: &G0, n: usize) {
    respond(g, n, WORK.2);
    respond(g, n + 1, PASS.2);
}

/// Entries of `tasks/<dir>`, sorted; empty when it does not exist.
fn ls(g: &G0, dir: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(g.path(dir))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The G0 clock's local date, as the template and the journal name it.
fn today() -> String {
    fake_now().1.format("%Y-%m-%d").to_string()
}

/// The last job sweep's stdout and stderr.
fn job_output(g: &G0) -> (String, String) {
    g.job_outputs.borrow().last().cloned().unwrap_or_default()
}

/// The tasks archived in `done/`, by name, sorted.
fn archived_tasks(g: &G0) -> Vec<String> {
    let mut v: Vec<String> = g.archived().into_iter().map(|(_, t)| t).collect();
    v.sort();
    v
}

/// A task body a run can finish: one acceptance criterion, so the grader
/// is called.
const WORK_BODY: &str = "Do the digest.\n\n## Acceptance Criteria\n- it works\n";

const DIGEST: &str = "## Kind: template\n## Schedule: daily\n## Project: demo\n\nDo the digest.\n\n## Acceptance Criteria\n- it works\n";

/// A daily template renders into `backlog-for-review/`; nothing runs until
/// the human promotes it, then a sweep runs it to `done/`. A job sweep
/// later that day renders nothing; the next day's renders a new task.
#[test]
fn g0_template_to_done() {
    let _s = support::sched::serial();
    let g = G0::scheduled("", &[]);
    script_task(&g, 1);
    g.job("digest", DIGEST);

    let day1 = today();
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    let name = format!("{day1}_digest.md");
    assert_eq!(ls(&g, "backlog-for-review"), [name.as_str()]);
    assert_eq!(
        g.read(&format!("backlog-for-review/{name}")),
        format!("## Project\ndemo\n\n## Runner\nalpha\n\n{WORK_BODY}")
    );
    let (out, err) = job_output(&g);
    assert_eq!(err, "");
    assert!(
        out.contains("job 'digest': rendered → backlog-for-review (human review gate): "),
        "{out}"
    );
    assert!(g.path("scheduled/.state/digest.run").is_file());

    // The review gate: nothing runs before the promotion.
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert!(g.events().is_empty());
    assert!(g.fx.calls().is_empty());

    g.promote_from("backlog-for-review", &name);
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    let task = format!("{day1}_digest");
    assert_eq!(g.events(), [(task.clone(), completed())]);
    assert_eq!(archived_tasks(&g), [task]);
    assert_eq!(g.fx.calls().len(), 2);

    // Later that day: not due, nothing rendered.
    advance(60);
    let stamp = g.read("scheduled/.state/digest.run");
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert_eq!(job_output(&g), (String::new(), String::new()));
    assert!(ls(&g, "backlog-for-review").is_empty());
    assert_eq!(g.read("scheduled/.state/digest.run"), stamp);

    // The next day: a new task, under the new date.
    advance(24 * 60);
    let day2 = today();
    assert_ne!(day1, day2);
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert_eq!(ls(&g, "backlog-for-review"), [format!("{day2}_digest.md")]);
    assert_ne!(g.read("scheduled/.state/digest.run"), stamp);
    assert!(ls(&g, "inbox").is_empty());
    g.no_state_files();
}

/// The same with `## Automation: auto` on the project: the template goes
/// straight to `inbox/` and runs with no promotion.
#[test]
fn g0_template_automation_auto() {
    let _s = support::sched::serial();
    let g = G0::scheduled("", &[]);
    fs::write(
        g.path("projects/demo.md"),
        "# demo\n\n## Automation\nauto\n",
    )
    .unwrap();
    script_task(&g, 1);
    g.job("digest", DIGEST);

    let day1 = today();
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    let name = format!("{day1}_digest.md");
    assert_eq!(ls(&g, "inbox"), [name.as_str()]);
    assert!(ls(&g, "backlog-for-review").is_empty());
    let (out, _) = job_output(&g);
    assert!(
        out.contains(
            "job 'digest': rendered → inbox (## Automation: auto — review gate bypassed): "
        ),
        "{out}"
    );

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    let task = format!("{day1}_digest");
    assert_eq!(g.events(), [(task.clone(), completed())]);
    assert_eq!(archived_tasks(&g), [task]);

    // The next day renders the next one into inbox/ too.
    advance(24 * 60);
    let day2 = today();
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert_eq!(ls(&g, "inbox"), [format!("{day2}_digest.md")]);
    g.no_state_files();
}

const WATCH: &str = "## Kind: monitor\n## Schedule: daily\n## Project: demo\n\nWatch the thing.\n";

fn no_signal(state: &str) -> String {
    format!("===SNAPSHOT===\n{state}\n===END===\n===SIGNAL===\nno\n===END===\n")
}

/// The first run writes a snapshot. A no-signal run is silent and
/// refreshes it. A signal writes the journal report and one suggestion,
/// which the human promotes and a sweep runs to `done/`.
#[test]
fn g0_monitor_silence_then_signal() {
    let _s = support::sched::serial();
    let g = G0::scheduled("", &[]);
    respond(&g, 1, &no_signal("state one"));
    respond(&g, 2, &no_signal("state two"));
    respond(
        &g,
        3,
        "===SNAPSHOT===\nstate three\n===END===\n===SIGNAL===\nyes\n===END===\n===REPORT===\n# It changed\n\nTwo became three.\n===END===\n===SUGGESTION===\nslug: follow-up\nproject: demo\nkind: same-project\n---\n# Follow up\n\n## Project\ndemo\n\nDo the follow-up.\n\n## Acceptance Criteria\n- it works\n===END===\n",
    );
    script_task(&g, 4);
    g.job("watch", WATCH);
    let snapshot = "scheduled/.state/watch.snapshot.md";
    let journal = g.fx.root().join("brain/personal/journal");

    // First run: snapshot written, nothing else.
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    let prompt = String::from_utf8_lossy(&g.fx.calls()[0].prompt).into_owned();
    assert!(
        prompt.ends_with("(none — this is the first run of this monitor)"),
        "{prompt}"
    );
    assert_eq!(g.read(snapshot), "state one\n");
    let (out, err) = job_output(&g);
    assert_eq!(err, "");
    assert_eq!(
        out,
        "ai-scheduled: job 'watch': no signal — snapshot refreshed, nothing else written\n"
    );

    // Same instant: not due, no call.
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert_eq!(g.fx.calls().len(), 1);

    // Next day, no signal: silent, the snapshot refreshed from the last run.
    advance(24 * 60);
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    let prompt = String::from_utf8_lossy(&g.fx.calls()[1].prompt).into_owned();
    assert!(prompt.ends_with("\nstate one"), "{prompt}");
    assert_eq!(g.read(snapshot), "state two\n");
    assert!(!journal.exists());
    assert!(ls(&g, "suggestions").is_empty());
    assert!(g.notifications.0.borrow().is_empty());

    // Next day, a signal: report and one suggestion.
    advance(24 * 60);
    let day = today();
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    let prompt = String::from_utf8_lossy(&g.fx.calls()[2].prompt).into_owned();
    assert!(prompt.ends_with("\nstate two"), "{prompt}");
    assert_eq!(g.read(snapshot), "state three\n");
    let report = journal.join(format!("monitor-watch-{day}.md"));
    assert_eq!(
        fs::read_to_string(&report).unwrap(),
        "# It changed\n\nTwo became three.\n"
    );
    assert_eq!(ls(&g, "suggestions"), ["follow-up.md"]);
    let (out, _) = job_output(&g);
    assert!(
        out.contains("job 'watch': wrote suggestion → follow-up\n"),
        "{out}"
    );
    assert_eq!(
        g.notifications.0.borrow().clone(),
        [format!(
            "ai-scheduled [alpha]: Monitor signal watch: {}",
            report.display()
        )]
    );
    assert!(ls(&g, "inbox").is_empty());

    // Nothing runs until the suggestion is promoted.
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert!(g.events().is_empty());
    g.promote_from("suggestions", "follow-up.md");
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(g.events(), [("follow-up".to_owned(), completed())]);
    assert_eq!(archived_tasks(&g), ["follow-up"]);
    assert_eq!(g.fx.calls().len(), 5);
    g.no_state_files();
}

/// An agent monitor at `propose` with `## Routes: brief` writes
/// `briefs/x-brief.md`. The 1b-4 launcher decomposes it into
/// `backlog-for-review/`, and nothing reaches `inbox/` until the human
/// promotes the task.
#[test]
fn g0_routine_brief_to_review() {
    let _s = support::sched::serial();
    let g = G0::scheduled("", &[]);
    g.job(
        "liaison",
        "## Kind: monitor\n## Schedule: daily\n## Agent: ops\n## Permission: propose\n## Routes: brief\n\nTalk to the operator.\n",
    );
    respond(
        &g,
        1,
        &format!(
            "{}===BRIEF===\nslug: x\n---\n## Project\ndemo\n\n## Goal\nShip x.\n===END===\n",
            no_signal("talking")
        ),
    );
    let archive = g.ctx.tree.briefs_done().join("x-brief.md");
    let task = "2026-12-07_x-task";
    respond(
        &g,
        2,
        &format!(
            "===TASK_FILE_BEGIN: {task}.md===\n## Project\ndemo\n\n## Brief\n{}\n\n## Tasks\n1. Do x.\n\n## Acceptance Criteria\n- it works\n===TASK_FILE_END===\n",
            archive.display()
        ),
    );
    script_task(&g, 3);

    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert_eq!(
        g.read("briefs/x-brief.md"),
        "## Project\ndemo\n\n## Goal\nShip x.\n"
    );
    let (out, err) = job_output(&g);
    assert_eq!(err, "");
    assert!(
        out.contains(&format!(
            "job 'liaison': wrote brief → {}\n",
            g.path("briefs/x-brief.md").display()
        )),
        "{out}"
    );
    let memory = g.read("scheduled/.state/liaison.memory.md");
    assert!(
        memory.ends_with(" | perm=propose | signal=no | briefs=x\n"),
        "{memory}"
    );
    assert!(g.path("scheduled/.state/liaison.run").is_file());
    assert!(ls(&g, "inbox").is_empty());

    // The brief launcher decomposes it into the review queue.
    let o = g.decompose_once();
    assert!(matches!(o, LaunchOutcome::Started(_)), "{o:?}");
    assert!(matches!(
        g.decompositions()[..],
        [DecomposeOutcome::Published { tasks: 1, .. }]
    ));
    assert!(archive.is_file());
    assert_eq!(ls(&g, "backlog-for-review"), [format!("{task}.md")]);
    assert!(ls(&g, "inbox").is_empty());

    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert!(g.events().is_empty());
    g.promote_from("backlog-for-review", &format!("{task}.md"));
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert_eq!(g.events(), [(task.to_owned(), completed())]);
    assert_eq!(archived_tasks(&g), [task]);
    assert_eq!(g.fx.calls().len(), 4);
    g.no_state_files();
}

fn monitor_on(runner: &str) -> String {
    format!("## Kind: monitor\n## Schedule: daily\n## Runner: {runner}\n\nWatch {runner}.\n")
}

/// The Review Focus sweep: runner A (`alpha`) is in auth cooldown, and the
/// sweep holds a monitor on A, a monitor on B (`beta`), a template on A and
/// a second monitor on B. The template renders, A's monitor logs the skip
/// and stamps nothing, B's monitors run, and an auth failure on B sets B's
/// marker only. Once the cooldown has lapsed (on the G0 clock, which starts
/// at the wall clock the markers are touched with), A's monitor runs and
/// stamps, and its good call leaves A's marker in place.
#[test]
fn g0_auth_pauses_one_runner() {
    let _s = support::sched::serial();
    let g = G0::scheduled("", &[]);
    let alpha = g.ctx.tree.cooldown_path("alpha").unwrap();
    let beta = g.ctx.tree.cooldown_path("beta").unwrap();
    let state = |slug: &str| g.path(&format!("scheduled/.state/{slug}.run"));

    // A's monitor meets an auth failure: A paused, nothing stamped.
    g.job("a-watch", &monitor_on("alpha"));
    g.fx.respond(1, 0, None, AUTH_FAIL.2);
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert!(alpha.is_file());
    assert!(!beta.exists());
    assert!(!state("a-watch").exists());
    let (out, _) = job_output(&g);
    assert!(
        out.contains("job 'a-watch': auth failure on runner 'alpha' — deferred, no state write, that runner paused"),
        "{out}"
    );
    assert_eq!(
        g.notifications.0.borrow().clone(),
        [
            "-u critical ai-scheduled [alpha]: Auth Failure Monitor 'a-watch' deferred: re-authenticate this runner."
        ]
    );
    let alpha_set = fs::metadata(&alpha).unwrap().modified().unwrap();

    // The paused sweep.
    g.job("b-watch", &monitor_on("beta"));
    g.job(
        "c-digest",
        "## Kind: template\n## Schedule: daily\n## Project: demo\n## Runner: alpha\n\nDo the digest.\n",
    );
    g.job("d-watch", &monitor_on("beta"));
    respond(&g, 2, &no_signal("b"));
    g.fx.respond(3, 0, None, AUTH_FAIL.2);
    advance(1);
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    let (out, _) = job_output(&g);
    assert!(
        out.contains(
            "job 'a-watch': skipped, runner 'alpha' is in auth cooldown — retries once it lapses\n"
        ),
        "{out}"
    );
    assert!(!state("a-watch").exists());
    assert!(state("b-watch").is_file());
    assert_eq!(
        ls(&g, "backlog-for-review"),
        [format!("{}_c-digest.md", today())]
    );
    assert!(state("c-digest").is_file());
    assert!(
        out.contains("job 'd-watch': auth failure on runner 'beta' — deferred, no state write, that runner paused"),
        "{out}"
    );
    assert!(!state("d-watch").exists());
    assert!(beta.is_file());
    assert_eq!(fs::metadata(&alpha).unwrap().modified().unwrap(), alpha_set);
    let runners: Vec<String> = g.fx.calls().into_iter().map(|c| c.runner).collect();
    assert_eq!(runners, ["alpha", "beta", "beta"]);

    // Still within the window: A and the second B monitor stay paused.
    advance(1);
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    assert_eq!(g.fx.calls().len(), 3);

    // After the cooldown, both run and stamp; the markers stay.
    advance(COOLDOWN_MIN + 1);
    respond(&g, 4, &no_signal("a"));
    respond(&g, 5, &no_signal("d"));
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    let runners: Vec<String> = g.fx.calls().into_iter().map(|c| c.runner).collect();
    assert_eq!(runners, ["alpha", "beta", "beta", "alpha", "beta"]);
    assert!(state("a-watch").is_file());
    assert!(state("d-watch").is_file());
    assert!(alpha.is_file());
    assert!(beta.is_file());
    assert_eq!(fs::metadata(&alpha).unwrap().modified().unwrap(), alpha_set);
    assert_eq!(g.read("scheduled/.state/a-watch.snapshot.md"), "a\n");
}

fn stub(slug: &str) -> String {
    format!(
        "===SUGGESTION===\nslug: {slug}\nproject: demo\nkind: same-project\n---\n# {slug}\n\n## Project\ndemo\n\nDo {slug}.\n\n## Acceptance Criteria\n- it works\n===END===\n"
    )
}

/// Three ranked stubs with `plan_ahead_max=2` give the first two
/// suggestions. A later `NONE` run stamps and writes nothing.
#[test]
fn g0_planner_proposes_ranked() {
    let _s = support::sched::serial();
    let g = G0::scheduled("plan_ahead_max=2\n", &[]);
    g.job(
        "plan",
        "## Kind: planner\n## Schedule: daily\n## Agent: ops\n## Permission: propose\n\nPlan ahead.\n",
    );
    respond(
        &g,
        1,
        &format!("{}{}{}", stub("first"), stub("second"), stub("third")),
    );
    respond(&g, 2, "NONE\n");

    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    let prompt = String::from_utf8_lossy(&g.fx.calls()[0].prompt).into_owned();
    assert!(prompt.contains("Propose AT MOST 2 stubs."), "{prompt}");
    assert_eq!(ls(&g, "suggestions"), ["first.md", "second.md"]);
    let (out, _) = job_output(&g);
    assert!(
        out.contains("job 'plan': planner wrote 2 suggestion(s), 1 skipped (cap 2)\n"),
        "{out}"
    );
    assert_eq!(
        g.notifications.0.borrow().clone(),
        ["ai-scheduled [alpha]: Planner 2 ranked follow-up(s) in suggestions/ (from 'plan')."]
    );
    let memory = g.read("scheduled/.state/plan.memory.md");
    assert!(
        memory.ends_with(" | perm=propose | signal=yes | stubs=first,second\n"),
        "{memory}"
    );
    let stamp = g.read("scheduled/.state/plan.run");
    assert!(ls(&g, "inbox").is_empty());
    assert_eq!(g.drive(), SweepOutcome::EmptyInbox);
    assert!(g.events().is_empty());

    // The next day: NONE stamps, writes nothing.
    advance(24 * 60);
    assert_eq!(g.jobs_once(), JobsOutcome::Swept);
    let (out, _) = job_output(&g);
    assert_eq!(
        out,
        "ai-scheduled: job 'plan': planner proposed nothing worth queueing\n"
    );
    assert_ne!(g.read("scheduled/.state/plan.run"), stamp);
    assert_eq!(ls(&g, "suggestions"), ["first.md", "second.md"]);
    let memory = g.read("scheduled/.state/plan.memory.md");
    assert_eq!(memory.lines().count(), 2);
    assert!(
        memory.ends_with(" | perm=propose | signal=no | nothing\n"),
        "{memory}"
    );
    assert_eq!(g.notifications.0.borrow().len(), 1);
    assert!(ls(&g, "inbox").is_empty());
    assert_eq!(g.fx.calls().len(), 2);
}
