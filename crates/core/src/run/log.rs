//! `DONE.md` entries: the shape of bash's `{ echo "## …" … } >> "$LOG"`
//! blocks in `ai-task --run`.

use chrono::NaiveDateTime;
use std::path::Path;

/// One `DONE.md` block:
///
/// ```text
/// ## <now> - <task>
///
/// **Runner:** <runner>
/// **Graded by:** <grader>      (only when given)
/// **Branch:** <branch>         (only when given)
/// **Status:** <status>
/// **Result:** `<result>`       (only when given)
///
/// ```
pub fn entry(
    now: NaiveDateTime,
    task: &str,
    runner: &str,
    graded_by: Option<&str>,
    branch: Option<&str>,
    status: &str,
    result: Option<&Path>,
) -> String {
    let mut s = format!(
        "## {} - {task}\n\n**Runner:** {runner}\n",
        now.format("%Y-%m-%d %H:%M")
    );
    if let Some(g) = graded_by {
        s.push_str(&format!("**Graded by:** {g}\n"));
    }
    if let Some(b) = branch {
        s.push_str(&format!("**Branch:** {b}\n"));
    }
    s.push_str(&format!("**Status:** {status}\n"));
    if let Some(r) = result {
        s.push_str(&format!("**Result:** `{}`\n", r.display()));
    }
    s.push('\n');
    s
}
