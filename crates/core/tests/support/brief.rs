//! Runs single functions of the bash `ai-brief`, for parity tests.
//!
//! `ai-brief` cannot be sourced (it runs the launcher), so a function is
//! extracted from the fixture's copy with the awk of
//! `reference/ai-utils/tests/test_criteria_lint.sh` and sourced after
//! `lib.sh`, under `set -euo pipefail` as `ai-brief` runs.

use std::process::{Command, Output};

use super::launcher::{FIXED_EPOCH, Fixture, GIT_ENV, output_retrying};

/// `set -euo pipefail; source lib.sh; <func extracted from ai-brief>;
/// <script>` in bash, from `$HOME`, in the environment of `Fixture::bash_lib`
/// (cleared: no `LANG`, so the C locale). Exits 97 when `func` cannot be
/// extracted.
pub fn bash_fn(fixture: &Fixture, func: &str, script: &str) -> Output {
    let root = fixture.root();
    let fn_file = root.join(format!(".fn-{func}.sh"));
    let program = format!(
        r#"set -euo pipefail
source "$AIU_LIB"
awk '/^{func}\(\) \{{/{{f=1}} f{{print}} f&&/^\}}$/{{exit}}' "$AIU_BRIEF" > "$AIU_FN_FILE"
[ -s "$AIU_FN_FILE" ] || {{ echo "bash_fn: could not extract {func}" >&2; exit 97; }}
. "$AIU_FN_FILE"
{script}"#
    );
    let system_path = std::env::var("PATH").unwrap_or_default();
    let mut cmd = Command::new("bash");
    cmd.arg("-c")
        .arg(program)
        .current_dir(root)
        .env_clear()
        .env("AIU_LIB", root.join("app/lib.sh"))
        .env("AIU_BRIEF", root.join("app/ai-brief"))
        .env("AIU_FN_FILE", &fn_file)
        .env("HOME", root)
        .env("TASKS_DIR", root.join("tasks"))
        .env(
            "PATH",
            format!("{}:{system_path}", root.join("bin").display()),
        )
        .env("TZ", "UTC")
        .env("AIU_FIXED_EPOCH", FIXED_EPOCH.to_string());
    for (k, v) in GIT_ENV {
        cmd.env(k, v);
    }
    output_retrying(&mut cmd)
}
