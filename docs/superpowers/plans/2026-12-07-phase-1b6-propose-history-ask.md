# Phase 1b-6 — `ai-propose`, `ai-history`, `ai-ask` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port the three human-facing conveniences into `core`, proven equal to the bash tool:
- `ai-propose`: draft checked task-file edits for a task in `review/`, and `--apply` them;
- `ai-history`: the project list, a project's facts, and the cached WHERE THINGS STAND paragraph;
- `ai-ask`: list the agents, print an agent's context, ask it one question.

It is proven by `test_propose.sh`, `test_ask.sh` and `test_history.sh` ported case by case, by differential tests against the bash scripts (and against the Python edit engine cut from `ai-propose`), by bash/Rust interop on the shared files (`review/<task>.proposal[.json]`, `.history/<project>.md`), and by one G0 scenario.

**Architecture:**

| File | Bash it ports |
|---|---|
| `oneshot.rs` | the call block the three scripts share: empty temp workdir, separate stdout/stderr captures, auth/124/text read; no cooldown write |
| `propose/difflib.rs` | Python `difflib.SequenceMatcher` + `unified_diff` (only what `unified_diff(a, b, 'before', 'after', lineterm='')` needs) |
| `propose/pyjson.rs` | Python `json.dump(obj, f, indent=1)` output (ASCII escapes) for the one shape `ai-propose` writes |
| `propose/engine.rs` | the `edit_engine` heredoc (ai-propose l.83–182): `parse`, `check`, `build`, `apply` |
| `propose/mod.rs` | the rest of `ai-propose`: resolve, context, prompt, call, orphans, header, notify, `--apply` under `inbox.lock`, `--context` |
| `ask.rs` | all of `ai-ask` after flag parsing |
| `history/mod.rs` | `_index`, the alias table and `_canon`, the row arrays, the one-project collections and the brief scan (ai-history l.94–218, 283–318) |
| `history/facts.rs` | `_display`, `_when`, `_first_sentence`, the project list, `print_facts` (l.56–92, 228–268, 329–426) |
| `history/stand.rs` | WHERE THINGS STAND: `history_input`, `history_fingerprint`, `history_generate`, the cache, `show_where_things_stand` (l.428–562) |

Each command has the shape of `agents::*`/`scheduled::jobs_run`: `(ctx, args, deps, out, err) -> u8` (the exit status). Flag parsing, `-h`, unknown options and the terminal checks stay in 1c; `core` receives parsed arguments and booleans.

**Tech Stack:** Rust ≥ 1.99, `ai-core` (1a–1b-5). **Two new dependencies:** `sha2` (the fingerprint must equal `sha256sum`'s hex, or each engine treats the other's cache as stale and pays a call) and `serde_json` (`--apply` must read Python-written JSON with `\uXXXX` escapes and surrogate pairs). No crate reproduces `difflib`'s output, so it is ported. At runtime: `bash`, GNU `timeout` (shell providers), `git` (history branches). Differential tests run on Linux with GNU tools, `python3` (present in `rust:1.99`) and `AIU_BASHREF=1`.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md`:
- §2 (fix proposals, project history, asking an agent);
- §5 layout (`src/jobs/`: "short app jobs (decompose, propose, history, ask)");
- §5.1 command table (`ai project:history`, `ai agent:ask`, `ai review:propose` / `--apply`);
- §5.2 ("Laravel queues … are used only for short app jobs started from the UI: decompose a brief, draft a proposal, history, ask");
- §7 (parity tests, interop).

Bash reference:
- `reference/ai-utils/ai-propose`, `ai-history`, `ai-ask` (all three, whole);
- `lib.sh`: `section_from_task`, `field_from_task`, `canonical_project`, `project_working_dir`, `project_isolation`, `project_field`, `worktree_key`, `worktree_action`, `task_slug_from_name`, `runner_from_task`, `model_from_task`, `agent_memory_path`, `agents_dir`, `cooldown_path`, `notify`;
- `tests/test_propose.sh`, `tests/test_ask.sh`, `tests/test_history.sh`;
- `CLAUDE.md`: "Views for the human" items 1–4 and "Fix proposals (`ai-propose`)" items 1–5.

**Roadmap context:** slice 6 of the 1b split. Row: "`test_propose.sh`, `test_ask.sh` and `test_history.sh` green against the shims". The shims are 1c; "green" here means ported case by case, each assertion group naming its Rust test in `docs/parity-tests.md`, and the scripts themselves run against the shims in 1c.

## Global Constraints

- **Same data and same text.** Reproduced byte for byte:
  - every line the three scripts print, on stdout and stderr, for every path `core` owns;
  - every byte written to `review/<task>.proposal`, `review/<task>.proposal.json`, `$TASKS_DIR/.history/<project>.md`, and the task files `--apply` edits (content and mode);
  - every prompt passed to the provider, with its model and timeout (the workdir is an empty temp dir, masked);
  - every notification: urgency, title and body.
- **The Python engine is the oracle for `propose/engine.rs`.** Its rules are Python's, not Rust's:
  - files are read in text mode: `\r\n` and a lone `\r` become `\n`, and `--apply` writes `\n` (a CRLF task file comes back LF);
  - `str.strip()`, `str.splitlines()` (which also splits on `\v \f \x1c \x1d \x1e \x85    `) and `str.count()` (non-overlapping) are Python's;
  - the regexes are `re.M | re.S` with lookaheads; port them by hand, the `regex` crate has no lookahead;
  - the diff is `difflib.unified_diff(old.splitlines(), new.splitlines(), 'before', 'after', lineterm='')`;
  - the JSON is `json.dump({'files': …, 'edits': […]}, indent=1)`: `ensure_ascii` escapes, `,` then a newline between items and `: ` between key and value (Python's separators once `indent` is set), one space per level, keys in insertion order, no trailing newline.
- **Nothing is applied automatically, nothing is unblocked.** Drafting writes only the two proposal files. `--apply` writes only the task files named in the JSON, re-checks every edit first, and is all or nothing. `ai-task --unblock` stays a separate command.
- **No cooldown marker is ever written** by any of the three, on any path. A runner already in cooldown is not called (`scheduled::cooldown_active`, made `pub(crate)`, with its ruled semantics: the window read raw, a non-integer is never active).
- **`ai-ask` writes nothing anywhere.** `ai-history` writes only `.history/<project>.md` (via a dotfile temp in `.history/`, then rename), and `--facts` and the project list write nothing. Tests snapshot the trees (path, size, mtime) before and after.
- **The call:** stdout and stderr to separate files, an empty temp working directory, no call env (none of the three exports anything), `ai_preamble_extra` not appended. Runner and model:
  - `ai-ask`: `ask_runner`, else `default_runner`; model `ai_model_alias(ask_model)`; timeout 300 s;
  - `ai-history`: `history_runner`, else `default_runner`; model `ai_model_alias(history_model)`; timeout 300 s;
  - `ai-propose`: `runner_from_task(task, default_runner)`; model `ai_model_alias(model_from_task(task))`, and when that is empty `ai_model_alias(default_model)`; timeout `propose_timeout_min` × 60 (empty, non-digit or `0` gives 10).
- **One clock.** `deps.now` wherever bash calls `date` (`Drafted …`, `_Applied …._`, the cache's `written:`). `ai-ask`'s `date -d "@<run>"` formats a past epoch in local time; that is `deps.local_time(epoch)`, injected, because a fixed offset is wrong across DST.
- **Unchanged from earlier slices:** no vendor name outside `providers/`; synthetic fixtures only (public repo); `core` reads no env and never the cwd; unit tests on macOS and Linux, differentials under `AIU_BASHREF=1`; masks `<TS>`, `<TREE>`, `<SHA>`, plus `<WORKDIR>` for the temp call directory.

## Where Laravel Rust comes in

**Not in this slice.** Every rule lives in `crates/core`, which has no Laravel types; the entry points are plain synchronous functions.
- **1c** adds the console commands of spec §5.1 and their shims:
  - `#[command("project:history")]` (`ai-history`): `-n`, `--facts`, `--refresh`, `-h`; the colour palette from `NO_COLOR`, `[ -t 1 ]` and `tput` (passed to `core` as a `Palette`); `[ -t 2 ]` for the "writing the summary" line;
  - `#[command("agent:ask")]` (`ai-ask`): `--context`, `--`, `-h`; reading the question from stdin when it is not a terminal; the production default agents root (as `ai-agent`'s, carried from 1b-5);
  - `#[command("review:propose")]` (`ai-propose`): `--apply`, `--context`, `-h`; and the production `ProposalLauncher` that `ai-task` uses (already carried: detached, no inherited lock fd, worktree variables), which calls `propose::draft`.
- **Phase 2** is where **Laravel queues** come in, and these three are exactly what spec §5.2 names: "Laravel queues (SQLite `database` driver, no Redis) are used only for short app jobs started from the UI: decompose a brief, draft a proposal, history, ask." Each is one bounded agent call (5 minutes for ask and history, `propose_timeout_min` for a proposal), so a queued job (`src/jobs/`) fits, unlike a monitor run. The job calls the same `core` function the command calls; the Tasks tab's **propose / apply** buttons (roadmap phase 2 exit) dispatch `propose::draft` and run `propose::apply`.
- **Phase 4** (Bots tab): the **Ask** composer dispatches `agent:ask` as a queued job.

## Decisions this plan makes

- **A shared call helper, not `scheduled::agent_call`.** That one stamps state, reads a job, and sets `PATH`. `oneshot::call(provider, prompt, model, timeout) -> io::Result<Oneshot { rc, auth, text }>` only runs the call in an empty `tempfile::tempdir()`, with two temp captures, and reports `rc`, `auth` (`is_auth_failure(json) || is_auth_failure(err)`) and `text` (`json_text`, trailing newlines stripped). Each command applies its own check order:
  - `ai-ask`: auth, then 124, then whitespace-only text;
  - `ai-history`: auth, then 124, then text normalised (blank lines removed, newlines to spaces, spaces squeezed, trimmed) and empty;
  - `ai-propose`: auth, then 124, then no non-whitespace byte in the raw answer.
- **Reuse only after a differential shows equality.** These are reused as they are: `taskfile::{section, field, runner_from_task, model_from_task, task_slug_from_name}`, `project::{canonical_project, project_working_dir, project_isolation}`, `worktree::{worktree_key, worktree_action}`, `tree::{cooldown_path, agent_memory_path}`, `agents::agents_dir`, `locks::lock_exclusive`, `notify::Notifier`, `providers::load_provider`. These are **not**, because bash differs:
  - `_index`'s token rule (`/^## Project/` is a prefix match, so `## Projects` counts; a whitespace-only line ends the search with an empty token) is not `project_from_task`: port it as `history::index_token`;
  - `_canon` keeps its own alias table (first alias wins in project-glob order) and must agree with `canonical_project`, which a test checks over the tokens of `test_history.sh` plus duplicate aliases;
  - `ai-ask` lists with globs and `[ -f ]` (symlinks followed, dotfiles skipped), not `agents.rs`'s `find -P`;
  - two `capped` functions: `ai-ask` keeps the head (`head -c`) and prints `[truncated: N of M bytes shown]`; `ai-propose` keeps the tail (`tail -c`) and prints `[... first K bytes cut ...]`;
  - three readings of `## Brief`: `ai-propose`'s `brief_of` (first non-blank line of the section, trimmed), `ai-history`'s awk scan (inline or next-line, case-insensitive, then the first token, backticks dropped, `.md` required), and `task_base_branch`'s;
  - `ai-propose`'s resolver (`find -name "${SLUG}.md" -o -name "*_${SLUG}.md"`, the slug globbed) is checked against `unblock.rs`'s before reuse.
- **Bytes where bash cuts bytes.** `head -c`, `tail -c`, `cut -c1-70`, `${line:0:107}`, `${#line}` and `fold -s -w 78` cut bytes in the C locale. `--context`, the proposal and the cache keep bytes; the prompt is a `String`, so a cut through a character becomes U+FFFD there (the lossy-prompt family, recorded).
- **Readdir order where bash has no sort.** `ai-history`'s `queued` and `review` lists print in `find`'s order. Rust reads with `fs::read_dir`, unsorted, which is the same directory order on the same filesystem; the differential pins it on Linux. Everything bash sorts (`sort -r`, `sort`, `ls -t`) is sorted the same way in Rust (byte order; `ls -t` is mtime descending, ties by name).
- **Terminal inputs are arguments.** `history::Palette { bold, red, green, yellow, cyan, dim, reset }` (`Palette::plain()` is all empty); `stderr_tty: bool`; `ask`'s question arrives as `Option<Vec<u8>>` read by 1c from a non-terminal stdin.
- **`--apply` writes into `inbox/`.** It takes `inbox.lock` with a 30 s wait (`inbox lock busy, try again`, exit 1), writes each file through a temp named like Python's `mkstemp` (`tmp` + 8 characters, no `.md`, so no `*.md` glob sees it), keeps the file's mode, and renames. The target paths are the ones in the JSON, as in bash. The 1b-5 inbox grep guard is not extended: these are new modules, and a `propose/` test asserts the only writes are `engine::apply`'s renames and the two proposal files.
- **Errexit, measured per site.** Pinned by differential, each in its task:
  - `ai-ask --context` runs `ask_context` with `set -e` live: a routine whose slug reduces to empty makes `mem=$(agent_memory_path …)` fail and the script stop after the partial output (exit 1); inside the prompt's `$(ask_context)` it does not stop;
  - `ai-history` renders facts three ways: `$(print_facts)` (no errexit), inside `if text=$(history_generate)` (no errexit), and the final direct call (errexit live);
  - `ai-propose`: a failed `edit_engine apply` ends the script before the `_Applied` line.
- **Raw values.** `ai-history -n 007` prints `last 007 finished` and lists 7; `-n` validation (`''|*[!0-9]*|0` → `ai-history: -n needs a positive number`, exit 2) is `core`'s, so `history::run` takes the raw text. `propose_timeout_min=08` passes bash's filter, then `$((08 * 60))` stops the script; Rust reads 8 minutes (the 1b-5 timeout departure family).
- **The usage text is derived.** Bash prints `usage` (the script's header block) on some refusals that are `core`'s (`ai-ask`'s "no question"). Each module carries `USAGE`, and a test cuts it from the reference with bash's own `sed` and compares.
- **Prompt texts are derived from the bash source**, as `brief/prompt.rs` and 1b-5 did: `ai-ask`'s `PROMPT` (interpolating `$AGENT`, `$QUESTION`, the context), `ai-history`'s prompt (`$PROJECT`, the input), `ai-propose`'s quoted `INSTRUCTIONS` heredoc. Nothing is retyped from this plan.
- **Ported tests use the stub provider.** `test_ask.sh` and `test_history.sh` drive a vendor provider through a fake CLI; their ports use `tests/fixtures/providers/script.sh` (auth failure via its `stderr=` line and a test-only `ai_is_auth_failure` pattern), and the vendor-provider path is recorded in `parity-tests.md` for 1b-7. `test_propose.sh`'s own stub is reproduced on `script.sh`.

## Review Focus

- **A task file changed between draft and apply.** A sibling claimed into `run/`, edited by hand, or deleted; the task itself edited. Expected: `--apply` refuses, nothing is written to any file, the JSON stays, no `_Applied` line. Pinned in Task 2 (`apply_refuses_changed_files`, differential).
- **Hostile edit targets.** `===EDIT ../../inbox/x.md===`, `===EDIT  first.md  ===`, an empty name, a name of another brief's task, and two pending tasks with the same basename in `inbox/` and `backlog-for-review/`. Expected: names reduced to their basename and looked up in the allowed set (the later duplicate wins, as Python's dict does); nothing outside the set is ever kept. Pinned in Task 1 (`engine_matches_python`) and Task 2.
- **Multibyte text at every cap.** A charter, snapshot or report cut inside `é` by `head -c`; a task cut by `tail -c`; a summary line over 107 bytes; a domain over 70 bytes; a paragraph folded at 78. Expected: `--context`, the proposal and the cache byte-identical to bash; the prompt lossy (recorded). Pinned in Tasks 2–5.
- **CRLF and odd text through the engine.** A CRLF task file, an answer with CRLF, `old` text containing ` `, and an edit whose `old` sits exactly at the first history heading. Expected: Python's result, including the file coming back LF after `--apply`. Pinned in Task 1.
- **The shared cache and proposal files.** A paragraph written by bash is shown by Rust with zero calls, and the reverse; a failed refresh leaves the cache bytes untouched; a bash draft is applied by Rust, and the reverse. Pinned in Task 5 and Task 6.

---

### Task 1: The edit engine (`propose/engine.rs`, `difflib.rs`, `pyjson.rs`)

**Files:**
- Create: `crates/core/src/propose/{mod.rs,engine.rs,difflib.rs,pyjson.rs}` (`mod.rs` only declares the submodules here)
- Modify: `crates/core/src/lib.rs` (`pub mod propose;`), `crates/core/Cargo.toml` (`serde_json = "1"`)
- Test: `crates/core/tests/propose_engine.rs`, `crates/core/tests/propose_engine_diff.rs`, `crates/core/tests/support/bashref.rs` (a helper that cuts the `python3 -I - "$@" <<'PY' … PY` heredoc from `ai-propose` into a file)

**Interfaces:**
- Produces:
  - `engine::Edit { file: String, old: String, new: String }`;
  - `engine::parse(raw: &str) -> (String, Vec<Edit>, String)` (cause, edits, commands), on text already newline-translated;
  - `engine::check(edit: &Edit, files: &[(String, PathBuf)]) -> Option<String>`: the refusal reason in Python's exact wording (`file is not this task or a pending task of the same brief`, `empty old text`, `old and new are identical`, `old text occurs {n} times, must occur exactly once`, `edit reaches into the evaluator history, which is never rewritten`); `files` is basename → path in insertion order, a later duplicate basename replacing the earlier path in place (Python dict);
  - `engine::build(raw: &Path, files: &[PathBuf], out_md: &Path, out_json: &Path, header: &str, out: &mut dyn Write, err: &mut dyn Write) -> u8` (Python's return code; prints `{k} edit(s) kept, {r} rejected` on `out`, `no ===CAUSE=== block in the answer` on `err`);
  - `engine::apply(in_json: &Path, out: &mut dyn Write, err: &mut dyn Write) -> u8` (prints `edited {p}` per file in first-touch order; `refused, nothing applied: {file}: {why}` / `…: edits overlap` on `err`);
  - `difflib::unified_diff(a: &[&str], b: &[&str], from: &str, to: &str) -> Vec<String>` (n = 3, lineterm `''`);
  - `pyjson::dump(files: &[(String, String)], edits: &[Edit]) -> String`.

- [ ] **Step 1: Write the failing tests**
  - `difflib_matches_python`: a table of `(old, new)` pairs — single-line change, insertion, deletion, change with more than 6 unchanged lines between hunks (two hunks), empty old side, identical except trailing line, 250 lines (autojunk: SequenceMatcher's popular-element rule applies at ≥ 200) — compared with literal expected outputs taken from `python3 -c` and pasted as constants with the generating command in a comment.
  - `pyjson_matches_python`: ASCII, `é`, ` `, an emoji (surrogate pair `😀`), `"`, `\\`, control characters, an empty edits list is never written (Python skips the JSON when nothing is kept).
  - `parse_reads_blocks`: `===CAUSE===` needing a following `===` line; `===COMMANDS===` ending at `===END===` or the end; an EDIT whose NEW is empty; an EDIT name with spaces stripped and reduced to its basename; text before the first block ignored.
  - `check_refusals`: one case per reason, plus `old` ending exactly at the history heading (allowed) and one byte past it (refused); `## Issues:` and `## Retries` both start history; `## Retries2` does not (`\b`).
  - `apply_all_or_nothing`: two files, the second stale → neither changed; overlapping edits on one file → `edits overlap`; mode `0640` kept; CRLF file comes back LF.
  - `engine_matches_python` (Linux, `bashref_test!`): runs the cut heredoc with `python3 -I - build …` and `… apply …` against twin fixture trees and Rust's `build`/`apply` against the other, for: the `test_propose.sh` answer, the Review Focus targets (traversal, padded name, empty name, other brief, duplicate basename in `inbox/` and `backlog-for-review/`), CRLF task, CRLF answer, ` ` in `old`, an answer with no CAUSE, a non-UTF-8 task file. Compares stdout, stderr (Python tracebacks masked to `<TRACEBACK>`), status, both output files byte for byte, and every task file's bytes and mode.
- [ ] **Step 2: Run them to verify they fail** — `cargo test -p ai-core --test propose_engine` → FAIL (module missing); `scripts/test-linux --test propose_engine_diff` → FAIL.
- [ ] **Step 3: Implement** the four files. `difflib.rs` ports `SequenceMatcher` (`find_longest_match`, `get_matching_blocks`, `get_opcodes`, `get_grouped_opcodes(n=3)`, the `b2j` junk/popular rules with `autojunk=True`) and `unified_diff`'s `_format_range_unified`. `engine::build` writes the markdown via `<out_md>.tmp` then rename, and the JSON via `<out_json>.tmp` then rename, or removes an existing JSON when nothing is kept — exactly Python's sequence. Files are read with `fs::read`, decoded as UTF-8 (failure is Python's `UnicodeDecodeError`: exit 1, `<TRACEBACK>`-family message, recorded), then newline-translated.
- [ ] **Step 4: Run them to verify they pass** — `cargo test -p ai-core --test propose_engine` → PASS; `scripts/test-linux --test propose_engine_diff -- --nocapture` → PASS, no `skipped`.
- [ ] **Step 5: Commit** — `feat(core): propose edit engine`.

### Task 2: `ai-propose` (`propose/mod.rs`, `oneshot.rs`)

**Files:**
- Create: `crates/core/src/oneshot.rs`
- Modify: `crates/core/src/propose/mod.rs`, `crates/core/src/lib.rs` (`pub mod oneshot;`), `crates/core/src/scheduled/mod.rs` (`cooldown_active` → `pub(crate)`)
- Test: `crates/core/tests/propose.rs` (the `test_propose.sh` port), `crates/core/tests/propose_diff.rs`, `crates/core/tests/support/` (a `propose` fixture builder shared with Task 6)

**Interfaces:**
- Consumes: Task 1's `engine::{build, apply}`.
- Produces:
  - `oneshot::Oneshot { rc: i32, auth: bool, text: String }`, `oneshot::call(provider: &dyn Provider, prompt: String, model: String, timeout: Duration) -> io::Result<Oneshot>`;
  - `propose::Mode { Draft, Apply, Context }`;
  - `propose::ProposeDeps<'a> { notifier: &'a dyn Notifier, now: &'a dyn Fn() -> DateTime<FixedOffset> }`;
  - `propose::run(ctx: &Ctx, mode: Mode, slug: &str, deps: &ProposeDeps, out: &mut dyn Write, err: &mut dyn Write) -> u8`;
  - `propose::draft(ctx, slug, deps, out, err) -> u8` (= `run(…, Mode::Draft, …)`, what the 1c `ProposalLauncher` and the phase 2 queued job call);
  - `propose::USAGE: &str`.

- [ ] **Step 1: Write the failing tests**
  - `tests/propose.rs`, one test per assertion group of `test_propose.sh`, same fixtures and answers, on the stub provider: `draft_keeps_three_rejects_three`, `apply_edits_task_and_sibling_only`, `apply_refuses_stale_all_or_nothing`, `failures_write_nothing_pause_nothing` (empty answer, auth, 124), `orphans_cleared_and_none_proposal`, `slug_resolution_refuses`. Each asserts what the shell test asserts.
  - `apply_refuses_changed_files` (Review Focus): sibling moved to `run/`, sibling deleted, task edited → exit 1, every file's bytes unchanged, JSON kept, no `_Applied`.
  - `lock_busy_refuses`: `inbox.lock` held by the test → `ai-propose: inbox lock busy, try again`, exit 1 (with a short injected wait; production is 30 s).
  - `propose_diff::propose_matches_bash` (Linux): twin trees and the bash script with `script.sh`, for draft, `--apply`, `--context`, every failure line (no task, ambiguous, no runner, cooldown, unusable provider, auth, 124, empty, unusable answer), orphan clearing, siblings over `MAX_SIBLINGS` (8, sorted by full path across `inbox/` and `backlog-for-review/`), the report pick (`*_<task>.md`, not `.task.md`, last by name), caps cut inside `é`, and a slug containing `[`/`*`. Compares stdout, stderr, status, notifications, calls (prompt, model, timeout), and every file under `tasks/`.
  - `usage_and_instructions_derive_from_reference`.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement** `oneshot::call`, then `propose::run` in bash's order: resolve (basename of the slug without `.md`; the find patterns; `no task matching` / `ambiguous` exit 1) → `--apply` (no JSON: `no checked edits for … (read …)` exit 1; lock; `engine::apply`; on success append `\n_Applied <now %Y-%m-%d %H:%M>._\n` to the proposal, remove the JSON, print `Next: ai-task --unblock <task name after the first _>`) → context → `--context` prints the prompt plus `\n` → orphan clearing → runner, cooldown, provider, model → call → raw answer to a temp file → files list → header → `engine::build` → log line and normal-urgency notification. Log lines are `ai-propose: …`, on `out` or `err` as bash's `log … >&2`.
- [ ] **Step 4: Run them to verify they pass** (macOS and `scripts/test-linux`, `--nocapture`, no skip).
- [ ] **Step 5: Commit** — `feat(core): ai-propose`.

### Task 3: `ai-ask` (`ask.rs`)

**Files:**
- Create: `crates/core/src/ask.rs`
- Modify: `crates/core/src/lib.rs`
- Test: `crates/core/tests/ask.rs` (the `test_ask.sh` port), `crates/core/tests/ask_diff.rs`

**Interfaces:**
- Consumes: `oneshot::call`, `agents::agents_dir`, `scheduled::cooldown_active`.
- Produces:
  - `ask::AskArgs<'a> { agent: Option<&'a str>, question: &'a str, context_only: bool, stdin: Option<&'a [u8]> }` (`question` already joined by 1c with single spaces; `stdin` is `Some` only when stdin is not a terminal);
  - `ask::AskDeps<'a> { default_agents_root: &'a Path, local_time: &'a dyn Fn(i64) -> DateTime<FixedOffset>, stderr_tty: bool }`;
  - `ask::run(ctx: &Ctx, args: &AskArgs, deps: &AskDeps, out: &mut dyn Write, err: &mut dyn Write) -> u8`;
  - `ask::USAGE: &str`.

- [ ] **Step 1: Write the failing tests**
  - `tests/ask.rs`, one test per group of `test_ask.sh`, same fixtures, stub provider: `listing_counts_routines`, `refusals_exit_2_no_call`, `context_shows_published_copy`, `question_by_argument_and_stdin`, `failures_exit_1_write_nothing`, `cooldown_runner_not_called`.
  - `ask_diff::ask_matches_bash` (Linux): listing (no agents dir, explicit missing `agents_root` warning, a symlinked agent dir, a dotdir, a domain over 70 bytes cut inside `é`), name refusals (`-x`, `A`, `a/b`, empty-after-check), `--context` (published vs draft, never run, last run, memory with and without `report=`, snapshot over 4000 bytes cut inside `é`, a routine named `.md` whose slug reduces to empty — the errexit case), a question by argument and by stdin, whitespace-only question, no runner, cooldown, unusable provider, auth, 124, empty answer, `stderr_tty` line. Compares stdout, stderr, status, calls, and the trees before/after.
  - `usage_and_prompt_derive_from_reference`.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement** in bash's order. The no-question refusal prints `ai-ask: no question for '<agent>'` then `USAGE` on `err`, exit 2. The answer is printed as `text` plus `\n`.
- [ ] **Step 4: Run them to verify they pass.**
- [ ] **Step 5: Commit** — `feat(core): ai-ask`.

### Task 4: `ai-history` facts (`history/mod.rs`, `history/facts.rs`)

**Files:**
- Create: `crates/core/src/history/{mod.rs,facts.rs}`
- Modify: `crates/core/src/lib.rs`
- Test: `crates/core/tests/history.rs` (the facts groups of `test_history.sh`), `crates/core/tests/history_diff.rs`

**Interfaces:**
- Produces:
  - `history::Palette { bold, red, green, yellow, cyan, dim, reset: String }`, `Palette::plain()`;
  - `history::Rows` (the three parallel arrays: canonical project, where, path) and `history::collect(ctx: &Ctx) -> Rows`;
  - `history::index_token(content: &[u8]) -> Option<String>` (`_index`'s rule);
  - `history::Canon` with `Canon::new(tree: &Tree)` and `canon(&mut self, raw: &str) -> String`;
  - `history::Project { name, done, queued, review, backlog, suggestions: Vec<PathBuf>, wd: Option<PathBuf>, iso: String, base: String, briefs: … }` and `history::project(ctx, rows: &Rows, arg: &str) -> Result<Project, ()>`;
  - `facts::list(ctx, rows: &Rows, pal: &Palette, out) -> u8`;
  - `facts::print_facts(ctx, p: &Project, recent: usize, recent_raw: &str, pal: &Palette, out)`;
  - `history::HistoryArgs<'a> { project: Option<&'a str>, recent_raw: &'a str, facts_only: bool, refresh: bool }` (`recent_raw` defaults to `"15"` in 1c);
  - `history::HistoryDeps<'a> { now: &'a dyn Fn() -> DateTime<FixedOffset>, stderr_tty: bool, palette: &'a Palette }` (`now` is first read in Task 5);
  - `history::run(ctx, args: &HistoryArgs, deps: &HistoryDeps, out, err) -> u8` — in this task it handles the list, the refusals and `--facts`; Task 5 adds the paragraph.
- [ ] **Step 1: Write the failing tests**
  - `tests/history.rs`, the facts groups of `test_history.sh`, same fixtures (including the git worktree project): `listing_orders_by_last_done`, `project_view_counts_and_lists`, `alias_and_brief_rules`, `worktree_brief_base_is_merge_target`, `refusals`, `canon_agrees_with_canonical_project` (the test's tokens plus `a/b/demo`, an alias declared by two projects, an alias with uppercase), `facts_write_nothing_no_call`, `empty_tree_prints_nothing`.
  - `history_diff::history_facts_match_bash` (Linux), plain palette: the list; `--facts` for each fixture project; `-n 1`, `-n 007`, `-n 00`, `-n 0`, `-n x`; an unknown project; a `## Projects` heading; a whitespace-only line under `## Project`; a symlinked file in `done/` (`-type f` skips it); suggestions over 5 with equal mtimes; a summary line over 107 bytes ending inside `é`; a report whose Suggested Commit Message is fenced; queued and review lists in directory order. Compares stdout, stderr, status, and the tree.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement.** `collect` reads `done/`, `inbox/`, `run/`, `review/`, `backlog-for-review/` (regular files named `20*.md`, `read_dir` order) then `suggestions/` (`*.md`); the `where` mapping and the `done/*.task.md`-only rule are bash's. The list and `print_facts` take the `Palette` and emit bash's exact `printf` layouts (byte padding).
- [ ] **Step 4: Run them to verify they pass.**
- [ ] **Step 5: Commit** — `feat(core): ai-history facts`.

### Task 5: WHERE THINGS STAND (`history/stand.rs`)

**Files:**
- Create: `crates/core/src/history/stand.rs`
- Modify: `crates/core/src/history/mod.rs` (`run` shows the paragraph unless `facts_only`), `crates/core/Cargo.toml` (`sha2 = "0.10"`)
- Test: `crates/core/tests/history.rs` (the remaining groups), `crates/core/tests/history_diff.rs`

**Interfaces:**
- Consumes: Task 4's `Project`, `print_facts`, `Palette`; `oneshot::call`.
- Produces:
  - Task 4's `HistoryDeps` (`now` is read here);
  - `stand::fingerprint(p: &Project, facts_plain: &str) -> String` (the `sha256sum` hex);
  - `stand::show(ctx, p: &Project, facts_plain: &str, refresh: bool, deps, out, err)`.
- [ ] **Step 1: Write the failing tests**
  - `tests/history.rs`, the remaining groups of `test_history.sh`: `first_view_calls_once_and_caches`, `unchanged_project_reuses_cache`, `refresh_calls_again`, `new_task_rewrites`, `failed_refresh_keeps_cache_marked_stale`, `auth_failure_no_cooldown_marker`, `cooldown_runner_not_called`, `no_cache_no_answer_says_so`.
  - `fingerprint_matches_sha256sum`: the empty project (bash's `printf '%s\n'` with no arguments prints one newline) and a populated one, against a literal hex from `sha256sum`.
  - `history_diff::history_stand_matches_bash` (Linux): first view, cached view, `--refresh`, stale after a new task, failed call (`why` is the last stderr line of the generator: no runner, cooldown, unusable provider, auth, `timed out after 5m`, `empty answer (exit N)`), a paragraph that folds at 78 inside a long word, a multi-line answer with blank lines and runs of spaces. Compares stdout, stderr, status, calls (prompt, model, timeout), and the cache bytes.
  - `cache_shared_with_bash` (Linux, Review Focus): bash writes the paragraph, Rust shows it with zero calls and no `STALE`; then the reverse.
  - `prompt_derives_from_reference`.
- [ ] **Step 2: Run them to verify they fail.**
- [ ] **Step 3: Implement** in bash's order: render the plain facts (`Palette::plain()`), fingerprint (sorted task paths of `done`, `queued`, `review`, `backlog`, then the plain facts' lines starting `  branch `), compare with the cache's `fingerprint:` (`sed -n 's/^fingerprint: //p; /^$/q' | head -n 1`), generate when stale or `refresh` (the `stderr_tty` line, the call, the cache via `.history/.<project>.XXXXXX` then rename, header lines `fingerprint`, `written` (deps.now), `tasks`, `runner`, `model` (`default` when unset), blank line, paragraph), then the section, the note (with `STALE` and `could not refresh: <why>` when stale), and the paragraph through `fold -s -w 78` and a two-space indent. The facts are printed after, with the caller's palette.
- [ ] **Step 4: Run them to verify they pass.**
- [ ] **Step 5: Commit** — `feat(core): ai-history paragraph`.

### Task 6: Interop, G0 scenario, docs

**Files:**
- Create: `crates/core/tests/interop_propose.rs`, `crates/core/tests/g0_propose.rs`
- Modify: `crates/core/tests/support/g0.rs` (a test `ProposalLauncher` that calls `propose::draft` in-process), `docs/parity-tests.md`, `docs/superpowers/plans/2026-12-05-roadmap.md`, `scripts/test-linux` (any non-root case)
- Test: as created

**Interfaces:**
- Consumes: `propose::{run, draft}`, `history::run`, `ask::run`, the G0 harness, `run::ProposalLauncher`.
- [ ] **Step 1: Write the failing tests**
  - `interop_propose::bash_draft_rust_apply` and `rust_draft_bash_apply` (Linux): the proposal and JSON written by one engine are applied by the other; the task files end identical to applying with the same engine; the `_Applied` line and JSON removal hold.
  - `interop_propose::history_cache_both_ways` if not already covered by Task 5's `cache_shared_with_bash` (then reference it instead).
  - `g0_propose::review_to_done_through_a_proposal`: a task FAILs into `review/` with an unsatisfiable criterion; the run's test `ProposalLauncher` drafts; `propose::run(Apply)` fixes the criterion; `unblock::unblock` requeues; the next sweep runs it to PASS and `done/`. Asserts the proposal text, the edited criterion, the retries reset and the final `DONE.md` line.
- [ ] **Step 2: Run them to verify they fail** (substitute RED if the engines are already right: break `engine::apply`'s re-check and show the interop test fails, then restore).
- [ ] **Step 3: Docs.**
  - `docs/parity-tests.md`: each assertion group of the three scripts names its Rust test; the vendor-provider path of `test_ask.sh`/`test_history.sh` is owned by 1b-7; `-h`, unknown options and the terminal checks by 1c.
  - Roadmap: row 1b-6 `done (<date>)` with its exit evidence; sections "Phase 1b-6: bash quirks reproduced", "deliberate departures" (every ruled departure, final form) and "carried forward" (1c commands, palette, stdin, launcher; phase 2 queued jobs; phase 4 Ask).
- [ ] **Step 4: Run the full gates** — `cargo test -p ai-core` (macOS), `scripts/test-linux` (all passed, non-root pass all ok, `--nocapture` shows no `AIU_BASHREF unset`), `cargo fmt --check`, `cargo clippy -p ai-core --all-targets -- -D warnings`.
- [ ] **Step 5: Commit** — `feat(core): propose interop and G0; roadmap 1b-6`.
