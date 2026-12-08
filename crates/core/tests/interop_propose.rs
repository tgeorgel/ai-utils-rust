//! Proposal interop: `review/<task>.proposal` and `.proposal.json` written
//! by one engine are applied by the other. Each cross case has a control
//! twin drafted and applied by the drafting engine alone; the two must end
//! byte-identical (stdout, stderr, status, notifications, calls, every file
//! under `tasks/` with its mode).
//!
//! Two legs per direction:
//! - clean: the task and its sibling are edited, the proposal gains its
//!   `_Applied <date>._` line and the JSON is removed;
//! - stale: a target is edited by hand between draft and apply; the apply
//!   refuses (exit 1), every file is unchanged, the JSON stays, no
//!   `_Applied` line.
//!
//! The history cache (`.history/<project>.md`) is shared both ways by
//! `history_diff::cache_shared_with_bash`. Linux only (`AIU_BASHREF=1`).
#[macro_use]
mod support;

use ai_core::propose::Mode;
use support::diff::{bash_prefix, same};
use support::propose::{ANSWER, Px, Side, bash_side, rust_side, shell_tree};

const TASK: &str = "review/2026-11-06_first.md";
const SIBLING: &str = "inbox/2026-11-06_second.md";
const PROPOSAL: &str = "review/2026-11-06_first.proposal";
const JSON: &str = "review/2026-11-06_first.proposal.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Engine {
    Bash,
    Rust,
}

fn side(px: &Px, engine: Engine, mode: Mode) -> Side {
    let mut s = match engine {
        Engine::Bash => bash_side(px, mode, "first"),
        Engine::Rust => rust_side(px, mode, "first"),
    };
    bash_prefix(&mut s.stderr, "ai-propose");
    s
}

fn fixture() -> Px {
    let px = Px::new("");
    shell_tree(&px);
    px.respond(1, 0, None, ANSWER);
    px
}

/// Drafts with `drafter`, runs `between`, applies with `applier`. Returns
/// the apply's side and the proposal as drafted.
fn draft_then_apply(
    drafter: Engine,
    applier: Engine,
    between: &dyn Fn(&Px),
) -> (Side, Vec<u8>, Px) {
    let px = fixture();
    let d = side(&px, drafter, Mode::Draft);
    assert_eq!(d.status, 0, "{drafter:?} draft: {d:?}");
    assert!(px.path(JSON).is_file(), "{drafter:?} draft wrote no JSON");
    let drafted = px.read(PROPOSAL);
    between(&px);
    let a = side(&px, applier, Mode::Apply);
    (a, drafted, px)
}

/// The cross apply against the control, clean then stale.
fn interop(drafter: Engine, applier: Engine) {
    let what = format!("{drafter:?} draft, {applier:?} apply");

    // Clean.
    let (cross, drafted, cx) = draft_then_apply(drafter, applier, &|_| {});
    let (control, _, _) = draft_then_apply(drafter, drafter, &|_| {});
    same(&cross, &control, &what, "interop-propose-mismatch");
    assert_eq!(cross.status, 0, "{what}: {cross:?}");
    let task = String::from_utf8(cx.read(TASK)).unwrap();
    assert!(
        task.contains("- sed -n '32,63p' cols prints 32 names\n"),
        "{task}"
    );
    assert!(
        task.contains("- [FAIL] sed -n '31,62p' starts at the CREATE line\n"),
        "history rewritten: {task}"
    );
    let sibling = String::from_utf8(cx.read(SIBLING)).unwrap();
    assert!(
        sibling.contains("- sed -n '32,63p' cols again\n"),
        "{sibling}"
    );
    assert!(!cx.path(JSON).exists(), "{what}: JSON not removed");
    let mut applied = drafted.clone();
    applied.extend_from_slice(b"\n_Applied 2026-12-06 09:41._\n");
    assert_eq!(
        String::from_utf8_lossy(&cx.read(PROPOSAL)),
        String::from_utf8_lossy(&applied),
        "{what}: the proposal gains exactly the _Applied line"
    );
    assert!(
        cross.out().contains("Next: ai-task --unblock first"),
        "{}",
        cross.out()
    );

    // Stale: the sibling edited by hand after the draft.
    let edit = |px: &Px| {
        let t = String::from_utf8(px.read(SIBLING)).unwrap();
        px.put(
            SIBLING,
            t.replace("'31,62p' cols again", "'31,64p' cols again"),
        );
    };
    let (cross, drafted, cx) = draft_then_apply(drafter, applier, &edit);
    let (control, _, _) = draft_then_apply(drafter, drafter, &edit);
    let what = format!("{what}, stale");
    same(&cross, &control, &what, "interop-propose-mismatch");
    assert_eq!(cross.status, 1, "{what}: {cross:?}");
    assert!(cx.path(JSON).is_file(), "{what}: JSON removed");
    assert_eq!(cx.read(PROPOSAL), drafted, "{what}: proposal changed");
    let task = String::from_utf8(cx.read(TASK)).unwrap();
    assert!(task.contains("'31,62p' cols prints"), "{what}: {task}");
}

#[test]
fn bash_draft_rust_apply() {
    bashref_test!();
    interop(Engine::Bash, Engine::Rust);
}

#[test]
fn rust_draft_bash_apply() {
    bashref_test!();
    interop(Engine::Rust, Engine::Bash);
}
