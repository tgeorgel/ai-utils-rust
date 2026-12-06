//! Test commands never inherit this process's `AI_RUNNER` when `evaluate`
//! is given none: bash `ai-task` always sets it, or it is unset. Alone in
//! its own binary, because it sets an environment variable of the process.
#[macro_use]
mod support;

use support::eval::{Case, run_rust};

#[test]
fn ai_runner_not_inherited_when_unset() {
    bashref_test!();
    // SAFETY: the only test in this binary; nothing reads the environment
    // concurrently.
    unsafe { std::env::set_var("AI_RUNNER", "leaked") };
    let (_fx, o) = run_rust(&Case::new(
        "",
        "# t\n## Test Command\necho \"r=${AI_RUNNER:-unset}\"; exit 1\n",
    ));
    assert_eq!(o.code, 1);
    assert!(o.report.as_deref().unwrap().contains("r=unset"), "{o:?}");
}
