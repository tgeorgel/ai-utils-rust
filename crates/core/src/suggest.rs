//! The follow-up suggester (`generate_suggestions`, `ai-task` l.274–409)
//! and the stub writer it shares with `ai-scheduled` (`write_stub`,
//! `slug_exists`, lib.sh l.1599–1666).
//!
//! The suggester runs on the verified-success path only, before the task is
//! archived (it reads the task file where it is). It writes to
//! `suggestions/` and nowhere else. Bash calls it as
//! `generate_suggestions || true`: nothing here can change the run's
//! outcome, so every failure is swallowed.
//!
//! A stub may target the origin project or a project the origin names under
//! `## Relationships` and that has its own project file; `write_stub`
//! enforces that bound, not the prompt.

use crate::ctx::Ctx;
use crate::project::project_relationship_targets;
use crate::prompt::cat;
use crate::providers::{Provider, RunRequest};
use crate::queue::slug_file_in_dir;
use crate::tree::Tree;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

/// `ai-task`'s `STUB_LOG_PREFIX`.
const LOG_PREFIX: &str = "ai-task: ";

/// `slug_exists`: true when `<slug>.md` (bare or date-prefixed, `.task.md`
/// included) is in `inbox/`, `suggestions/`, `backlog/`,
/// `backlog-for-review/` or `run/`, or `<slug>.task.md` in `done/`.
/// `review/` is not looked at. A trailing `.md` is ignored.
pub fn slug_exists(tree: &Tree, slug: &str) -> bool {
    if slug.is_empty() {
        return false;
    }
    let slug = slug.strip_suffix(".md").unwrap_or(slug);
    [
        tree.inbox(),
        tree.suggestions(),
        tree.backlog(),
        tree.backlog_review(),
        tree.run(),
    ]
    .iter()
    .any(|d| slug_file_in_dir(d, ".md", slug))
        || slug_file_in_dir(&tree.done(), ".task.md", slug)
}

/// `write_stub <stub> <origin> [<allowed>]`: writes
/// `suggestions/<slug>.md` with the stub's body, printing one line to `out`
/// prefixed with `log_prefix`. False when the stub is refused.
///
/// - The slug (`slug:` line) is reduced to its last path component and to
///   `[A-Za-z0-9-]`; a slug already in the pipeline is skipped.
/// - With `allowed` given and not empty, the `project:` line (last path
///   component, `[A-Za-z0-9._-]`) must be one of them and have a project
///   file. `None` (bash's empty argument) checks no target.
/// - The body is every line after the first `---` line; one that is only
///   whitespace is refused.
///
/// Write errors are ignored, as bash's are under `|| true`.
pub fn write_stub(
    tree: &Tree,
    stub: &str,
    origin: &str,
    allowed: Option<&[String]>,
    log_prefix: &str,
    out: &mut dyn Write,
) -> bool {
    let slug = stub_slug(stub);
    if slug.is_empty() {
        let _ = writeln!(
            out,
            "{log_prefix}job '{origin}': suggestion had no usable slug — not written"
        );
        return false;
    }
    if slug_exists(tree, &slug) {
        let _ = writeln!(
            out,
            "{log_prefix}job '{origin}': skip stub '{slug}' (already in the pipeline)"
        );
        return false;
    }
    let allowed = allowed.map(|a| a.join("\n")).unwrap_or_default();
    if !allowed.is_empty() {
        let target = keep(&basename(&field(stub, "project")), |c| {
            matches!(c, '.' | '_' | '-')
        });
        let permitted = !target.is_empty()
            && allowed.split('\n').any(|a| a == target)
            && tree.projects().join(format!("{target}.md")).is_file();
        if !permitted {
            let shown = if target.is_empty() { "none" } else { &target };
            let _ = writeln!(
                out,
                "{log_prefix}job '{origin}': refuse stub '{slug}' — target project '{shown}' is not a permitted target"
            );
            return false;
        }
    }
    let dir = tree.suggestions();
    let _ = std::fs::create_dir_all(&dir);
    let body = body(stub);
    if body.chars().all(is_space) {
        let _ = writeln!(
            out,
            "{log_prefix}job '{origin}': suggestion '{slug}' had an empty body — not written"
        );
        return false;
    }
    let _ = std::fs::write(dir.join(format!("{slug}.md")), format!("{body}\n"));
    let _ = writeln!(out, "{log_prefix}job '{origin}': wrote suggestion → {slug}");
    true
}

/// A stub's file name: its `slug:` value (`awk -F': *'`), reduced to its
/// last path component and to `[A-Za-z0-9-]`
/// (`basename … | tr -cd '[:alnum:]-'`). Empty means no usable slug.
pub(crate) fn stub_slug(stub: &str) -> String {
    keep(&basename(&field(stub, "slug")), |c| c == '-')
}

/// The planner's memory name for a stub: its `slug:` value reduced to
/// `[A-Za-z0-9-]` with no `basename` (`awk -F': *' '/^slug:/{print $2;
/// exit}' | tr -cd '[:alnum:]-'`), so `a/b` gives `ab`.
pub(crate) fn stub_slug_flat(stub: &str) -> String {
    keep(&field(stub, "slug"), |c| c == '-')
}

/// A cap as `[ "$written" -ge "$MAX" ]` reads it: an integer, surrounding
/// whitespace allowed; `None` when `[` cannot read it (it prints an error
/// and the test fails), which caps nothing.
pub(crate) fn cap(raw: &str) -> Option<i64> {
    raw.trim_matches(is_space).parse::<i64>().ok()
}

/// `generate_suggestions`: asks the executor for follow-up stubs and writes
/// them; the number written. Nothing when the suggester is disabled or the
/// task has no project. `project` is the task's raw `## Project`, `model`
/// the executor's; `env` is what the run has exported (an isolated run's
/// worktree variables), passed to the agent call. `checkpoint` is called
/// right after the agent call's wait ([`crate::run::RunDeps::checkpoint`]).
#[allow(clippy::too_many_arguments)]
pub fn generate(
    ctx: &Ctx,
    provider: &dyn Provider,
    task_file: &Path,
    result_file: &Path,
    project: &str,
    task_name: &str,
    model: &str,
    env: &[(String, String)],
    checkpoint: &dyn Fn(),
    out: &mut dyn Write,
) -> u32 {
    if !ctx.cfg.suggest_enabled() || project.is_empty() {
        return 0;
    }
    let tree = &ctx.tree;
    let mut allowed = vec![project.to_owned()];
    let mut targets = format!("- {project} (kind: same-project)");
    for (verb, alias) in project_relationship_targets(tree, project) {
        // An alias with no project file of its own cannot be a target.
        if verb.is_empty()
            || alias.is_empty()
            || !tree.projects().join(format!("{alias}.md")).is_file()
        {
            continue;
        }
        targets.push_str(&format!("\n- {alias} (kind: {verb})"));
        allowed.push(alias);
    }
    if allowed.len() == 1 {
        targets.push_str("\n(The origin project declares no ## Relationships, so it is the ONLY permitted target.)");
    }
    // `$SUGGEST_MAX` as the config spells it.
    let max = ctx.cfg.suggest_max_raw();

    let text = ask(
        ctx,
        provider,
        &prompt(project, task_name, max, &targets, task_file, result_file),
        model,
        env,
        checkpoint,
    );
    if text.is_empty() {
        let _ = writeln!(
            out,
            "ai-task: suggester returned nothing for '{task_name}' — no follow-ups proposed"
        );
        return 0;
    }
    if text.split('\n').any(|l| l == "NONE") {
        let _ = writeln!(
            out,
            "ai-task: suggester proposed no follow-ups for '{task_name}'"
        );
        return 0;
    }

    let cap = cap(max);
    let (mut written, mut skipped) = (0u32, 0u32);
    for stub in split(&text).values() {
        if cap.is_some_and(|c| i64::from(written) >= c) {
            skipped += 1;
            continue;
        }
        let stub = stub.trim_end_matches('\n');
        if write_stub(tree, stub, task_name, Some(&allowed), LOG_PREFIX, out) {
            written += 1;
        } else {
            skipped += 1;
        }
    }
    let _ = writeln!(
        out,
        "ai-task: suggester wrote {written} follow-up(s) for '{task_name}', {skipped} skipped (cap {max})"
    );
    written
}

/// The suggester call under `set +e`: the executor's provider and model, no
/// working directory, the task timeout. The response text; empty when there
/// is none, whatever the exit status.
fn ask(
    ctx: &Ctx,
    provider: &dyn Provider,
    prompt: &str,
    model: &str,
    env: &[(String, String)],
    checkpoint: &dyn Fn(),
) -> String {
    let (Ok(json), Ok(errf)) = (
        tempfile::NamedTempFile::new(),
        tempfile::NamedTempFile::new(),
    ) else {
        return String::new();
    };
    let req = RunRequest {
        prompt: prompt.to_owned(),
        model: model.to_owned(),
        workdir: None,
        timeout: Duration::from_secs(ctx.cfg.task_timeout_min().saturating_mul(60)),
        json_out: json.path().to_path_buf(),
        err_out: errf.path().to_path_buf(),
        env: env.to_vec(),
    };
    let _ = provider.run(&req);
    checkpoint();
    let text = provider.json_text(json.path());
    checkpoint();
    text
}

/// The suggester prompt, copied from `ai-task` (`tests/prompt.rs` compares
/// it with the reference). Both files are read as `$(cat …)` reads them:
/// trailing newlines removed.
pub fn prompt(
    project: &str,
    task_name: &str,
    max: &str,
    targets: &str,
    task_file: &Path,
    result_file: &Path,
) -> String {
    let task_text = cat(task_file);
    let result_text = cat(result_file);
    format!(
        r#"SUGGESTER MODE: A task just completed and PASSED evaluation in project '{project}'. Propose the follow-up task stubs, if any, that the user may want to queue next.

Rules:
- Silence is the default. Only propose work you would genuinely bet is worth doing. Zero suggestions is a correct and common answer.
- Propose AT MOST {max} stubs.
- A stub may target the ORIGIN project or a project the origin declares under ## Relationships, and NO other project. The permitted targets, with the kind each one takes, are exactly:
{targets}
- A 'mirror' target means a CODE task there: propagate this change to the equivalent surface. A 'content' target means a WRITING task there: a page, an article, a release note. Any other verb keeps its own name as the kind and means the same thing: what the origin owes that target.
- Never invent a target. A stub naming a project not listed above is discarded.
- Do NOT propose anything the result report already implies is done, and no trivial or obvious cleanup.
- Each stub must be concrete: a clear title, what to do, and acceptance criteria. Scope each to under ~5 files and split anything larger.
- Scope every acceptance criterion to what the task itself creates: no baseline-plus-predicted-delta totals, and no global invariant the task does not own.

Output ONLY the stubs, each fenced EXACTLY as below, with no preamble and no closing remark. If nothing is worth proposing, output the single line: NONE

===SUGGESTION===
slug: <kebab-case-unique-slug>
project: <one of the permitted targets above>
kind: <same-project, or that target's relationship verb>
---
# <Title>

## Project
<the same target project alias>

## Origin
Suggested after '{task_name}' completed in '{project}'.

<body: what to do, plus acceptance criteria>
===END===

--- ORIGINAL TASK ---
{task_text}

--- RESULT REPORT (what was done) ---
{result_text}"#
    )
}

/// The awk splitter: each `===SUGGESTION===` line (a prefix match) starts
/// `stub-NNN`, each `===END===` line ends it, other lines go to the open
/// stub. A stub with no line makes no file; an unterminated last one is
/// kept. In file-name order, as `stub-*` globs them.
pub(crate) fn split(text: &str) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    let (mut n, mut cur, mut inblk) = (0u32, String::new(), false);
    for line in text.split('\n') {
        if line.starts_with("===SUGGESTION===") {
            n += 1;
            cur = format!("stub-{n:03}");
            inblk = true;
        } else if line.starts_with("===END===") {
            inblk = false;
        } else if inblk {
            let f: &mut String = files.entry(cur.clone()).or_default();
            f.push_str(line);
            f.push('\n');
        }
    }
    files
}

/// `awk -F': *' '/^<key>:/{print $2; exit}'`: on the first line starting
/// with `<key>:`, the text after the colon and its spaces, up to the next
/// colon.
fn field(stub: &str, key: &str) -> String {
    stub.split('\n')
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
        .map(|rest| {
            let rest = rest.trim_start_matches(' ');
            rest.split(':').next().unwrap_or_default().to_owned()
        })
        .unwrap_or_default()
}

/// `basename`: the last path component; `/` for a string of slashes. An
/// argument starting with `-` is an option to it, and prints nothing.
pub(crate) fn basename_bytes(b: &[u8]) -> &[u8] {
    if b.len() > 1 && b[0] == b'-' {
        return b"";
    }
    let mut end = b.len();
    while end > 0 && b[end - 1] == b'/' {
        end -= 1;
    }
    if end == 0 {
        return if b.is_empty() { b"" } else { b"/" };
    }
    let t = &b[..end];
    match t.iter().rposition(|&c| c == b'/') {
        Some(i) => &t[i + 1..],
        None => t,
    }
}

fn basename(s: &str) -> String {
    String::from_utf8_lossy(basename_bytes(s.as_bytes())).into_owned()
}

/// `tr -cd '[:alnum:]<extra>'` in the C locale.
fn keep(s: &str, extra: impl Fn(char) -> bool) -> String {
    s.chars()
        .filter(|&c| c.is_ascii_alphanumeric() || extra(c))
        .collect()
}

/// `printf '%s\n' "$stub" | awk 'p{print} /^---$/{p=1}'` inside `$(...)`:
/// the lines after the first `---` line, trailing newlines removed.
fn body(stub: &str) -> String {
    let mut lines = stub.split('\n');
    let _ = lines.by_ref().find(|l| *l == "---");
    let rest: Vec<&str> = lines.collect();
    rest.join("\n").trim_end_matches('\n').to_owned()
}

/// `[[:space:]]` in the C locale.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_stops_at_the_next_colon() {
        assert_eq!(field("x\nslug: fix:thing\nslug: b", "slug"), "fix");
        assert_eq!(field("slug:a", "slug"), "a");
        assert_eq!(field("slug:", "slug"), "");
        assert_eq!(field("slugs: a", "slug"), "");
        assert_eq!(field(" slug: a", "slug"), "");
        assert_eq!(field("slug: a\r", "slug"), "a\r");
    }

    #[test]
    fn basename_like_coreutils() {
        assert_eq!(basename(""), "");
        assert_eq!(basename("///"), "/");
        assert_eq!(basename("a/b/"), "b");
        assert_eq!(basename("../../x"), "x");
        assert_eq!(basename("-"), "-");
        assert_eq!(basename("-x"), "");
        for (a, b) in [
            (&b"../x.md"[..], &b"x.md"[..]),
            (b"a//", b"a"),
            (b"-x.md", b""),
        ] {
            assert_eq!(basename_bytes(a), b, "{}", a.escape_ascii());
        }
    }

    #[test]
    fn body_after_the_first_separator() {
        assert_eq!(body("a\n---\nb\n---\nc\n\n"), "b\n---\nc");
        assert_eq!(body("a\n---\r\nb"), "");
        assert_eq!(body("no separator"), "");
    }

    #[test]
    fn split_keeps_unterminated_and_drops_empty_blocks() {
        let s = split("x\n===SUGGESTION===\n===END===\n===SUGGESTION===x\na\n===SUGGESTION===\nb");
        let v: Vec<_> = s.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(v, [("stub-002", "a\n"), ("stub-003", "b\n")]);
    }
}
