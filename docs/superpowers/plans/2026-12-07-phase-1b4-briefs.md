# Phase 1b-4 — Brief decomposition and criteria lint Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port `ai-brief` and `ai-briefs` into `core`, proven equal to the bash tool. That covers the criteria lint, the draft validator and its one repair call, the runner stamp, the extraction into `backlog-for-review/`, the dependency-graph check, the decomposition run, the launcher and the fan-out. It is proven by `tests/test_criteria_lint.sh` and `tests/test_brief_criteria.py` ported case by case, by differential tests of every helper and of the whole run, and by prompt goldens.

**Architecture:** a new module `crates/core/src/brief/`, one file per responsibility:

| File | Bash it ports |
|---|---|
| `lint.rs` | `lint_task_criteria` (ai-brief l.191–297) |
| `criteria.rs` | `brief_criteria_issues` (l.299–352) |
| `stamp.rs` | `runner_section_of`, `resolve_invocation_runner`, `resolve_stamp_runner`, `stamp_runner_section` (l.90–189) |
| `extract.rs` | the extraction awk (l.721–760) |
| `graph.rs` | `strip_depends_on_section`, `repair_brief_task_graph` (lib.sh l.638–730) |
| `prompt.rs` | `PREAMBLE`, its three optional paragraphs, the repair prompt (l.434–562, 655–675) |
| `decompose.rs` | `--run` (l.354–879) |
| `launch.rs` | launcher mode (l.881–967) and `ai-briefs` |

`decompose` and `launch` follow the shape of `run::run` and `sweep::sweep`: `(ctx, args, deps, out, err) -> Outcome`, with an `exit_code(&Outcome) -> u8`.

**Tech Stack:** Rust ≥ 1.99, `ai-core` (1a–1b-3), plus the `regex` crate (new). At runtime: `bash`, GNU `timeout` (shell providers). Differential tests run on Linux with GNU tools and `AIU_BASHREF=1`.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md` (§2 last bullet, §3 items 5, 9, 14, 15, §5 `brief.rs`, §5.1 `brief:decompose`). Bash reference:
- `reference/ai-utils/ai-brief` (all of it) and `ai-briefs`.
- `lib.sh` l.638–730 (`strip_depends_on_section`, `repair_brief_task_graph`).
- `tests/test_criteria_lint.sh`, `tests/test_brief_criteria.py`.
- `CLAUDE.md`: "`ai-brief` has no write path into `inbox/`", the three prompt-string hazards, "MEASURE BEFORE YOU ASSERT", the fourth and fifth lint shapes, "The `ai-brief` repair pass", "`ai-brief` stamps `## Runner` itself", "`ai_preamble_extra` is deliberately NOT appended".

**Roadmap context:** slice 4 of the 1b split. Row: "`test_brief_criteria.py`, `test_criteria_lint.sh` green; decomposition goldens identical". It also takes the 1b-3 hand-off "`ai-brief`'s worktree wiring" (the WORKTREE PROJECT paragraph).

## Global Constraints

- **Same data and same text.** Reproduced byte for byte:
  - every line `ai-brief` (both modes) and `ai-briefs` print, on stdout and on stderr;
  - every byte written to `backlog-for-review/`, `briefs/`, `briefs/done/`, `run/<ts>_<brief>.raw` and the cooldown marker's presence;
  - every prompt passed to the provider (decomposition and repair), its model, working directory and timeout;
  - every notification: urgency, title and body.
- **The review gate.** Nothing in `brief/` creates, names or writes `inbox/`, except the two printed lines that tell the human where to move tasks (`REVIEW GATE: …`, `Result  : …`). Extracted file names lose every path component and are reduced to `[A-Za-z0-9._-]`, on bytes. A test greps `src/brief/` for `inbox` to enforce it.
- **The C locale.** The fixtures run bash with no `LANG`, so `grep`, `awk`, `tr` and `cut` work on bytes. Rust matches with `regex::bytes` and Unicode off (`(?-u)`), and sanitises byte by byte (a multi-byte character becomes several `-`). Matching is per line, as `grep` does.
- **Two rule sets, kept apart.** The lint (`lint_task_criteria`) and the validator (`brief_criteria_issues`) have deliberately different patterns (tool lists, `tr -d`, `git -C`, numbered items). Port each from its own lines; they share no pattern and no helper beyond section reading.
- **The prompt is the bash text.** `prompt.rs` holds the `PREAMBLE` body as a template generated from `ai-brief`'s source (`\$` becomes `$`; the four interpolations are `${TODAY}`, `${BRIEF_ARCHIVE}`, `${STAMP_RUNNER}`, `$PROJECTS_DIR`). Nothing is retyped from this plan. `$(cat FILE)` and every `$(…)` strip all trailing newlines, and the Rust side strips them the same way.
- **One clock.** `deps.now` is read where bash calls `date`: the run's timestamp and day, the repair deadline, the `.raw` header, the cooldown check. Tests use the fixed instant of the `date` shim.
- **Unchanged from earlier slices:**
  - errors stop where `set -e` stops (`Aborted { message, status }`, with a test per reachable site);
  - stdout and stderr of an agent call are separate files;
  - the auth cooldown is per runner, and here it is the decomposing runner's, never the stamp runner's;
  - no vendor name outside `providers/`;
  - synthetic fixtures only (public repo);
  - unit tests run on macOS and Linux, differential tests under `AIU_BASHREF=1`;
  - masks are `<TS>`, `<TREE>` and `<SHA>`.

## Where Laravel Rust comes in

Not in this slice: every rule lives in `crates/core`, which has no Laravel types.
- **1c** adds `#[command("brief:decompose")]` with `--all` and `--runner`, the `ai-brief` and `ai-briefs` shims (their flag parsing and `${2:?}` messages), the production `BriefSpawner` (a detached tmux session running `bash -lc "TASKS_DIR=… <self> --run FILE --runner R"`), and the `SELF_BIN` lookup.
- **Phase 2** runs a decomposition started from the UI as an app job (spec §5, `src/jobs/`: "decompose a brief"). That is where a Laravel queue comes in: the job calls `brief::decompose` and the UI reads the result from `backlog-for-review/`. The cron path stays a console command.

## Decisions this plan makes

- **`regex` is a new dependency** (`regex = "1"`), used through `regex::bytes::Regex` with `(?-u)`. It is the one place `core` matches `grep -E` patterns. Two spots depend on match order rather than a yes/no: the `grep -oE "grep -c[^\`]*'[^']+'"` extraction (lint shape 2) and `sed 's/.*|[[:space:]]*grep/grep/'` (both phrase rules). Each gets its own corpus cases in the differential tests.
- **Reuse, after checking.** These are already ported and match `ai-brief`'s code (checked while writing this plan):
  - `taskfile::runner_raw` is `runner_section_of`'s awk;
  - `picker::runner_available` is the `find -mmin -$AUTH_COOLDOWN_MIN` guard;
  - `queue::inbox_by_age` is the `find -printf '%T@'` listing, generalised to `queue::md_by_age(dir: &Path) -> Vec<PathBuf>` for `briefs/`;
  - `project::{canonical_project, project_isolation, project_working_dir_with_home, project_instructions}`, `taskfile::{model_from_task, project_from_task, depends_on_from_task, task_slug_from_name}`, `providers::load_provider`.
- **Two listings, ported as written.** The launcher's "oldest brief" is `find -type f` (dotfiles in, symlinks out, mtime order). The fan-out's list is the glob `briefs/*.md` (dotfiles out, directories and symlinks in, byte order); a directory named `x.md` then fails its own launch with `Brief file not found`.
- **The session check passes `=<session>`** to the existing `picker::Sessions::is_live`, as bash's `tmux has-session -t "=$SESSION"`. No new trait. The tmux stub's `ACTIVE_SESSION` then carries the `=`.
- **The cycle message names a slug in manifest order.** Bash walks `${!dep_of[@]}`, whose order is bash's hash order and cannot be reproduced. Rust starts walks in manifest order. The line reaches only stdout and the `.raw` file; differential tests mask the quoted slug in `invalid graph: dependency cycle involving '<slug>'`. A recorded departure.
- **Rewritten files keep their mode.** Bash rewrites stamped and stripped files through `mktemp` + `mv` (mode 0600); Rust writes `<file>.tmp` and renames it, as `taskedit` does (1b-2 departure). The same departure line covers it.
- **Flag parsing stays in 1c.** `decompose` and `launch` take parsed arguments. A missing `ai-brief` binary in `ai-briefs` cannot happen in-process and is not ported; the shim owns it.
- **"Green" means ported case by case.** Each case of the two bash test files names its Rust test in `docs/parity-tests.md`. The bash files themselves run against the shims in 1c.

## Review Focus

- **Hostile file names from the model.** `../../inbox/x.md`, `/abs/dir/x.md`, a name with spaces or a multi-byte character, an empty name, `.md`, a name already present in `backlog-for-review/`, and the same name twice in one draft. Expected: every write lands directly in `backlog-for-review/`; an empty or `.md` name is skipped; a repeated name is overwritten and counted twice, as bash does; a pre-existing file of the same name is overwritten and then deleted on rollback, as bash does; `inbox/` never exists. Pinned in Task 3 (`extract_matches_bash`) and Task 5 (`rollback_deletes_overwritten_file`).
- **Odd draft shapes.** CRLF lines, text before and after the blocks, a block with no END, END with trailing text, `===TASK_FILE_BEGIN: x.md===  ` with trailing spaces, a task with `## Runner` already written by the model. Expected: bash's files and counts. Pinned in Task 3 (`extract_matches_bash`, `stamp_matches_bash`) and Task 5 (`crlf_draft_matches_bash`).
- **Brief text that bash would expand, and trailing newlines.** A brief containing `$HOME`, `` `cmd` ``, `"`, `\`, no final newline, and three trailing blank lines. Expected: the brief reaches the prompt verbatim (it is `$(cat …)`, never expanded), with all trailing newlines stripped. Pinned in Task 4 (`prompt_matches_bash`).
- **The repair call going wrong.** Budget exhausted before the call; the call times out (124); the call reports auth; the call renames a task; the call returns nothing. Expected: nothing published, the brief back in `briefs/`, the `.raw` file holding both validations and the repair output, the decomposing runner's cooldown set only on auth. A stepping clock that spends the whole budget in the first call starts no second call and says `exit 124`. Pinned in Task 5 (the `test_brief_criteria.py` cases, `repair_budget_spent_by_first_call`).
- **Two launchers on one queue.** Bash and Rust launchers sweeping the same `briefs/`, a brief whose name has spaces and a multi-byte character, a brief already in `run/`. Expected: each brief is claimed once (moved into `run/`), the session name is sanitised and cut on bytes, a brief already in `run/` is not moved. Pinned in Task 6 (`launch_matches_bash`) and Task 7 (`interop_launchers_share_briefs`).

---

### Task 1: The criteria lint and the brief harness

**Files:**
- Modify: `crates/core/Cargo.toml` (add `regex`), `crates/core/src/lib.rs`, `crates/core/tests/support/launcher.rs`
- Create: `crates/core/src/brief/mod.rs`, `crates/core/src/brief/lint.rs`, `crates/core/tests/support/brief.rs`
- Test: `crates/core/tests/criteria_lint.rs`, `crates/core/tests/criteria_lint_diff.rs`

**Interfaces:**
- **Lint:**
  - `brief::lint::lint_warnings(content: &[u8]) -> Vec<u8>`: the text bash builds in `warns` (after `$(…)` stripped its trailing newlines); empty when nothing fires.
  - `brief::lint::lint_task_criteria(path: &Path) -> io::Result<()>`: appends the `## Criteria Warnings` block exactly as bash does, or leaves the file untouched. A missing file is `Ok(())` (bash returns 0).
  - `brief::lint::has_warnings_section(path: &Path) -> bool`: `grep -q '^## Criteria Warnings'`.
- **Harness:**
  - `launcher::Fixture::new` also copies `ai-brief` and `ai-briefs` into `app/`.
  - `support::brief::bash_fn(fixture: &Fixture, func: &str, script: &str) -> Output` extracts `func` from the fixture's `ai-brief` copy (`awk '/^<func>\(\) \{/{f=1} f{print} f&&/^\}$/{exit}'`, as `test_criteria_lint.sh` does), sources it with `lib.sh`, and runs `script`.
- [ ] **Step 1: Failing tests** in `criteria_lint.rs`, one per `test_criteria_lint.sh` block, named after it:
  - `lint_1_raw_phrase_grep_warns`: one extraction-shape warning (`phrase grep on extracted text`), and a `## Criteria Warnings` section.
  - `lint_2_tr_join_is_silent`.
  - `lint_3_single_token_is_silent`.
  - `lint_4_no_criteria_untouched`: the file is byte-identical afterwards.
  - `lint_5_both_forms_one_hit`.
  - `lint_6_git_state_still_fires`: `git working-tree state` present, no extraction warning.
- [ ] **Step 2: Failing differential test** `lint_matches_bash` in `criteria_lint_diff.rs`: a table of at least 30 task files, each linted by bash's extracted function and by Rust, comparing the resulting file bytes. It covers:
  - each of the five shapes firing and its exemption (`report`/`record`/`observ`, `grep -c` vs `wc -l`, a join in the pipeline);
  - shape 2 with a pattern present only in prose under `## Tasks` (silent) and inside a fence (fires), and with two quoted patterns on one line;
  - lines starting with `-`, `*`, `1.` (not linted) and indented items (not linted);
  - several shapes on one line, in bash's order (1, 3, 4, 5, 2);
  - `## Acceptance Criteria Notes` (prefix match), a whitespace-only section, a file with no final newline, CRLF lines, a multi-byte character inside a pattern, `IS EXACTLY` in capitals.
- [ ] **Step 3:** Run `cargo test -p ai-core --test criteria_lint` and `scripts/test-linux --test criteria_lint_diff`. Expected: FAIL (missing items).
- [ ] **Step 4:** Implement the lint and the harness.
- [ ] **Step 5:** Run both again. Expected: PASS; on macOS the differential test prints `skipped: AIU_BASHREF unset`.
- [ ] **Step 6:** Commit `feat(core): criteria lint; brief test harness`.

### Task 2: The draft validator

**Files:**
- Create: `crates/core/src/brief/criteria.rs`
- Test: `crates/core/tests/brief_criteria.rs`, `crates/core/tests/brief_criteria_diff.rs`

**Interfaces:**
- `brief::criteria::brief_criteria_issues(draft: &[u8]) -> Vec<u8>`: the stdout of bash's function (every printed line, `\n`-terminated). Callers strip trailing newlines where bash's `$(…)` does.
- [ ] **Step 1: Failing tests** in `brief_criteria.rs`, the validator cases of `test_brief_criteria.py`, named after them:
  - `test_git_variants_and_multiline`: the five checks each yield `git working-tree assertion`.
  - `test_valid_counts_reporting_and_content_checks`: the seven checks yield nothing.
  - `test_wrapping_and_incomplete_checks`: `phrase search`, `abbreviated command`, `missing nonempty`, `malformed task delimiters`.
  - `test_validator_never_executes_commands`: a `touch <marker>` criterion leaves no marker.
- [ ] **Step 2: Failing differential test** `issues_match_bash` in `brief_criteria_diff.rs`: at least 25 drafts through both, stdout equal. Beyond the Python cases:
  - two tasks, one bad; a task with no criteria section; nested BEGIN; END with no BEGIN; no blocks at all;
  - continuation lines (indented and not) joined into one item; `+ ` and `2) ` items;
  - an empty task name (`===TASK_FILE_BEGIN: ===`): bash's `read` with `IFS=$'\t'` drops the leading tab, so the item text becomes the name. Reproduce it;
  - `git -C /r diff --quiet` with `exits 0`, and with `succeeds`; `wc -l` with and without `returns`;
  - a phrase rule case that the lint would catch but the validator does not (`pdfinfo`, `tr -d`), and the reverse.
- [ ] **Step 3:** Run `cargo test -p ai-core --test brief_criteria` and `scripts/test-linux --test brief_criteria_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run both again. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): brief draft validator`.

### Task 3: Runner stamp, extraction and the dependency graph

**Files:**
- Create: `crates/core/src/brief/stamp.rs`, `crates/core/src/brief/extract.rs`, `crates/core/src/brief/graph.rs`
- Modify: `crates/core/src/queue.rs` (`md_by_age`; `inbox_by_age` calls it)
- Test: `crates/core/tests/brief_files.rs`, `crates/core/tests/brief_files_diff.rs`

**Interfaces:**
- **Runners:**
  - `brief::stamp::resolve_invocation_runner(ctx: &Ctx, flag: Option<&str>) -> Option<String>`.
  - `brief::stamp::resolve_stamp_runner(ctx: &Ctx, brief: &Path, flag: Option<&str>) -> Option<String>`: the brief's `## Runner` (via `taskfile::runner_raw`, empty when unreadable), else the flag, else `default_runner`, normalised.
  - `brief::stamp::stamp_runner_section(path: &Path, runner: &str) -> io::Result<()>`: an error where bash returns 1 (not a regular file).
- **Extraction:** `brief::extract::extract_task_files(text: &[u8], dir: &Path) -> io::Result<Vec<String>>`: the manifest (file names in write order, repeats kept). An I/O error is the `set -e` stop of the awk.
- **Graph:**
  - `brief::graph::strip_depends_on_section(path: &Path) -> io::Result<()>`.
  - `brief::graph::repair_brief_task_graph(manifest: &[String], dir: &Path) -> GraphResult`, where `GraphResult { notes: Vec<u8>, ok: bool }` is bash's stdout and its 0/1.
- [ ] **Step 1: Failing tests** in `brief_files.rs`:
  - `stamp_after_project_block`, `stamp_project_last_section`, `stamp_no_project_goes_on_top`, `stamp_replaces_model_runner` (any `## Runner` the model wrote is dropped first; `## Runners` is not a `## Runner` heading here, unlike `runner_raw`'s prefix match).
  - `stamp_resolution_order`: brief section, then flag, then `default_runner`; `None` when all three are empty; whitespace and case normalised.
  - `extract_strips_paths`: `../../inbox/a.md` and `/x/a.md` land as `backlog-for-review/a.md`; `a b.md` becomes `a-b.md`; `x` becomes `x.md`; an empty name and `.md` are skipped; nothing outside the directory changes.
  - `graph_dangling_is_stripped`, `graph_no_root_fails`, `graph_cycle_fails`, `graph_full_name_dep_counts` (a `## Depends-on 2026-12-07_a` value matches the emitted full name), `graph_dep_with_md_suffix`.
- [ ] **Step 2: Failing differential tests** in `brief_files_diff.rs`, bash's functions (`stamp_runner_section` from `ai-brief`; the graph functions from `lib.sh`; the extraction awk run on the same text) against Rust, comparing stdout, status and the files:
  - `stamp_matches_bash`: at least 12 files (no final newline, `## Project` with no value, two `## Project` headings, `## Runner` twice, `## Runner` inside the project block).
  - `extract_matches_bash`: at least 15 drafts covering every Review Focus line-one and line-two input.
  - `graph_matches_bash`: at least 10 manifests (chains, forests, dangling plus root, self-dependency, two-node and three-node cycles), with the cycle slug masked as Decisions says.
- [ ] **Step 3:** Run `cargo test -p ai-core --test brief_files` and `scripts/test-linux --test brief_files_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run both again, and the `queue` and `sweep` suites (for `md_by_age`). Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): runner stamp, task extraction, brief graph check`.

### Task 4: The decomposition and repair prompts

**Files:**
- Create: `crates/core/src/brief/prompt.rs`
- Test: `crates/core/tests/brief_prompt.rs`, `crates/core/tests/brief_prompt_diff.rs`

**Interfaces:**
- `brief::prompt::decomposition_prompt(ctx: &Ctx, brief: &Path, brief_text: &[u8], today: &str, stamp_runner: &str, err: &mut dyn Write) -> DecompositionPrompt`, where `DecompositionPrompt { preamble: String, workdir: Option<PathBuf> }`:
  - `preamble` is bash's `PREAMBLE` after its three optional paragraphs (PROJECT CONTEXT when `projects/<project>.md` exists; WORKTREE PROJECT when the canonical project is `worktree`, an unknown value counting as not; the project instructions, joined with `\n\n`);
  - `workdir` is set only when the project file exists and its working directory is a directory;
  - `project_instructions`' warnings go to `err`.
- `brief::prompt::work_prompt(preamble: &str, brief_text: &[u8]) -> String`: `PREAMBLE\n\n<brief, trailing newlines stripped>`.
- `brief::prompt::repair_prompt(preamble: &str, brief_text: &[u8], issues: &str, draft: &str) -> String`.
- [ ] **Step 1: Failing tests** in `brief_prompt.rs`, which read the template out of `reference/ai-utils/ai-brief` (as `tests/prompt.rs` does for `ai-task`), so they run on macOS:
  - `preamble_is_reference_text`: the rendered preamble for a brief with no project equals the source text with the four interpolations and `\$` applied, and contains no `` ` `` or `"`.
  - `project_context_paragraph`, `worktree_paragraph_for_alias` (a brief naming an alias of an isolated project), `unknown_isolation_has_no_paragraph`, `instructions_joined`, `missing_project_file_has_no_context_and_no_workdir`.
  - `repair_prompt_layout`: the fixed REPAIR PASS lines, `VALIDATION FINDINGS:` and `DRAFT:` in order.
- [ ] **Step 2: Failing differential test** `prompt_matches_bash` in `brief_prompt_diff.rs`: bash's `ai-brief --run` with the `script.sh` provider answering empty text (so it stops after the call), and Rust's `decomposition_prompt` + `work_prompt` on a twin tree. Compare the prompt, model, workdir and timeout of the recorded call, and stderr. Cases:
  - every Review Focus line-three brief;
  - a shared project with a working directory; a working directory that does not exist; no `## Project`; a missing project file;
  - an isolated project named directly and through an alias;
  - instructions: readable, unreadable (warning in stderr and in the prompt), `## CLAUDE.md` heading, `## Instructions` winning;
  - model: from the brief's `## Model`, from `default_model`, through the provider alias (`big` → `stub-large`), and empty;
  - `brief_timeout_min` of `1` and `0`.
  - Also `repair_prompt_matches_bash`: a draft failing validation, with a second response recorded, comparing call 2's prompt.
- [ ] **Step 3:** Run `cargo test -p ai-core --test brief_prompt` and `scripts/test-linux --test brief_prompt_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement. Generate the template from the bash lines (for example a test that prints it once), then pin it with the goldens; do not retype it.
- [ ] **Step 5:** Run both again. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): brief decomposition and repair prompts`.

### Task 5: The decomposition run

**Files:**
- Create: `crates/core/src/brief/decompose.rs`
- Test: `crates/core/tests/brief_run.rs`, `crates/core/tests/brief_run_diff.rs`

**Interfaces:**
- `brief::decompose::DecomposeArgs<'a> { brief_file: &'a Path, runner_flag: Option<&'a str> }`.
- `brief::decompose::BriefDeps<'a> { notifier: &'a dyn Notifier, now: &'a dyn Fn() -> (SystemTime, NaiveDateTime) }`.
- `brief::decompose::decompose(ctx: &Ctx, args: &DecomposeArgs, deps: &BriefDeps, out: &mut dyn Write, err: &mut dyn Write) -> DecomposeOutcome`, where:

  ```rust
  pub enum DecomposeOutcome {
      Published { tasks: usize, warned: usize, stripped: bool }, // exit 0
      AuthDeferred,                                              // exit 0
      Failed(BriefFailure),                                      // exit 1
      NotFound, NoRunner, NoStampRunner, StampProviderMissing,   // exit 1
      ProviderLoad(String),                                      // exit 1
      Aborted { message: String, status: u8 },
  }
  pub enum BriefFailure { Interrupted { status: i32 }, Empty, CriteriaRejected, NoTaskFiles, InvalidGraph, StampMissing }
  ```
- `brief::decompose::exit_code(o: &DecomposeOutcome) -> u8`.
- The flow follows bash l.354–879 in order, including:
  - `rm -f` of the cooldown marker right after a call that was not an auth failure;
  - a non-zero status with non-empty text carrying on to validation;
  - `restore_brief` being a no-op when the brief is already `briefs/<name>.md`;
  - the archive `mv` overwriting `briefs/done/<name>.md`;
  - the `.raw` file removed on success.
- [ ] **Step 1: Failing tests** in `brief_run.rs` (Rust only, with the `script.sh` provider and a recording notifier), the run cases of `test_brief_criteria.py`, named after them:
  - `test_valid_draft_uses_one_call`, `test_repair_publishes_only_corrected_tasks`, `test_failed_validation_restores_brief_and_retains_diagnostics`, `test_empty_repair_is_rejected`, `test_renamed_repair_is_rejected`, `test_repair_timeout_does_not_publish_partial_output`, `test_exhausted_budget_does_not_start_repair`, `test_repair_auth_sets_cooldown`.
  - Each rejected case asserts what `assert_rejected` asserts. The fixture removes `tasks/inbox` first, so "inbox does not exist" is not vacuous.
  - `repair_budget_spent_by_first_call`: a clock that steps past the deadline during the first call. No second call; the `.raw` file says `Criteria repair failed (exit 124, auth failure 0).`
  - `brief_module_never_names_inbox`: `src/brief/` mentions `inbox` only in the two printed lines.
- [ ] **Step 2: Failing differential test** `run_matches_bash` in `brief_run_diff.rs`: each case runs bash's `ai-brief --run` and Rust's `decompose` on twin trees, comparing stdout, stderr, exit status, notifications, the recorded calls (prompt, args, env) and a snapshot of `tasks/` (`.raw` included, `<TS>` masked). Cases:
  - the eight Step 1 cases;
  - auth on the first call (exit 0, cooldown set, brief restored); a 124 with no text; a non-zero status with text (published);
  - an empty answer with stdout kept in the `.raw`; an answer with no blocks;
  - an invalid graph (no root; a cycle, slug masked); a dangling dependency stripped (the ` (dangling Depends-on stripped)` note);
  - a model-written `## Runner`; lint warnings on two of three tasks (`Criteria lint: 2 task(s) …`);
  - `crlf_draft_matches_bash`; `rollback_deletes_overwritten_file`;
  - a direct `--run` on a brief still in `briefs/`; an existing archive overwritten;
  - a stamp runner with no provider (refused before any call); a decomposing runner with no provider; no runner at all; a missing brief file;
  - one `set -e` stop: `briefs/done/` not writable when archiving (non-root only; skipped under root, as 1b-3's non-root tests are, and added to `scripts/test-linux`'s non-root pass).
- [ ] **Step 3:** Run `cargo test -p ai-core --test brief_run` and `scripts/test-linux --test brief_run_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement. Every other `set -e` stop (`mkdir -p`, `mktemp`, the `.raw` redirect, the extraction write) returns `Aborted` at the same point; ledger the ones that cannot be reached without root as untested.
- [ ] **Step 5:** Run both again, then the whole suite on both platforms. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): brief decomposition run`.

### Task 6: The launcher and the fan-out

**Files:**
- Create: `crates/core/src/brief/launch.rs`
- Test: `crates/core/tests/brief_launch.rs`, `crates/core/tests/brief_launch_diff.rs`

**Interfaces:**
- `brief::launch::BriefLaunch { brief_file: PathBuf, runner: String, session: String }`: what the spawner starts.
- `brief::launch::BriefSpawner` trait: `fn spawn(&self, l: &BriefLaunch) -> io::Result<()>`. Production is 1c.
- `brief::launch::LaunchDeps<'a> { sessions: &'a dyn Sessions, spawner: &'a dyn BriefSpawner, now: fn() -> (SystemTime, NaiveDateTime) }`.
- `brief::launch::launch(ctx: &Ctx, runner_flag: Option<&str>, brief: Option<&Path>, deps: &LaunchDeps, out: &mut dyn Write, err: &mut dyn Write) -> LaunchOutcome`, where `LaunchOutcome` is `Started(BriefLaunch)` and `CooldownSkip` (exit 0), and `NoRunner`, `ProviderLoad(String)`, `NotFound`, `NoBrief`, `SessionLive` (exit 1), and `Aborted { message, status }` (a failed move or spawn, as `set -e` stops).
- `brief::launch::session_name(runner: &str, brief_name: &str) -> String`: `ai-brief-<runner>-<name>`, `tr -c 'A-Za-z0-9_-' '-'`, cut to 50 bytes.
- `brief::launch::launch_all(ctx: &Ctx, runner_flag: Option<&str>, deps: &LaunchDeps, out: &mut dyn Write, err: &mut dyn Write) -> u8`: `ai-briefs`, always 0 once it reaches the loop, silent on an empty `briefs/`.
- [ ] **Step 1: Failing tests** in `brief_launch.rs`:
  - `oldest_brief_first` (mtime, then path bytes); `dotfile_brief_is_listed_by_launcher`; `symlink_brief_is_not_listed_by_launcher`.
  - `cooldown_skips_without_argument`, `argument_bypasses_cooldown`.
  - `session_name_bytes` (spaces, a multi-byte character, more than 50 bytes); `live_session_refuses` (the `=` prefix reaches `is_live`).
  - `brief_in_run_is_not_moved`; `stamp_falls_back_to_invocation_runner`.
  - `fan_out_empty_is_silent`, `fan_out_counts_failures` (a directory named `x.md` fails its launch and the loop goes on).
- [ ] **Step 2: Failing differential test** `launch_matches_bash` in `brief_launch_diff.rs`: bash's `ai-brief` and `ai-briefs` with the tmux stub against Rust with a recording spawner, comparing stdout, stderr, status, the tmux `new-session` session name and brief path (from the stub's capture) against the `BriefLaunch`, and the tree snapshot. Every Step 1 case, plus a runner with no provider, no runner, a missing brief argument, and no brief at all (usage text).
- [ ] **Step 3:** Run `cargo test -p ai-core --test brief_launch` and `scripts/test-linux --test brief_launch_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement, with `queue::md_by_age` for the launcher and a byte-sorted `*.md` listing for the fan-out.
- [ ] **Step 5:** Run both again. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): brief launcher and fan-out`.

### Task 7: G0 brief scenarios, interop, docs

**Files:**
- Create: `crates/core/tests/g0_brief.rs`, `crates/core/tests/interop_brief.rs`
- Modify: `crates/core/tests/support/g0.rs` (a brief step), `docs/parity-tests.md`, `docs/superpowers/plans/2026-12-05-roadmap.md`

**Interfaces:**
- `G0::brief(&self, name: &str, body: &str, mtime: i64)` writes `briefs/<name>.md`.
- `G0::decompose_once(&self) -> LaunchOutcome`: `launch` with an in-process spawner that calls `decompose` straight away.
- `G0::promote(&self, file: &str)`: the human's move from `backlog-for-review/` to `inbox/`.
- [ ] **Step 1: Failing G0 scenarios** in `g0_brief.rs`, each driving launches and sweeps until idle with the stub responses:
  - `g0_brief_to_done`: a brief decomposes into three chained tasks; nothing runs until they are promoted; after promotion the sweeps run them in chain order and the brief is archived in `briefs/done/`. Each emitted task carries `## Runner` and `## Brief`.
  - `g0_brief_isolated_stacks`: the same against an isolated project. The three tasks share one `ai/<brief-name>` branch with three commits, because `## Brief` names the archive (ties 1b-3's per-brief key to this slice).
  - `g0_brief_auth_then_retry`: an auth failure on the decomposing runner restores the brief and sets that runner's cooldown. The next unattended launch skips; after the cooldown it decomposes.
  - `g0_brief_rejected_draft_stays_out`: a draft whose repair still fails publishes nothing, ever; the human edits the brief and the next launch publishes.
- [ ] **Step 2: Failing interop tests** in `interop_brief.rs`, Linux only:
  - `interop_launchers_share_briefs`: bash's `ai-brief` claims one of three briefs, then Rust's `launch_all` launches only the other two.
  - `interop_bash_runs_rust_batch`: a batch Rust decomposed is claimed and run by bash's `ai-task` in chain order, and the reverse.
- [ ] **Step 3:** Run `cargo test -p ai-core --test g0_brief` and `scripts/test-linux --test g0_brief --test interop_brief`. Expected: FAIL.
- [ ] **Step 4:** Implement the harness steps.
- [ ] **Step 5:** Run again, then the whole suite on both platforms. Expected: PASS. Run `g0_brief` and `interop_brief` three more times on Linux; all pass.
- [ ] **Step 6: Docs.**
  - `docs/parity-tests.md`: a section per bash file. Each of the six `test_criteria_lint.sh` blocks and each of the twelve `test_brief_criteria.py` tests names its Rust test.
  - The roadmap:
    - the 1b-4 row is done, with its exit criterion;
    - "Phase 1b-4" sections for quirks reproduced (with test names), deliberate departures (at least the cycle slug order and the file mode, plus every ledger departure) and carried forward (the 1c items of "Where Laravel Rust comes in" and the Phase 2 decompose job);
    - the 1b-3 carried-forward `1b-4: ai-brief's worktree wiring` line is marked done.
- [ ] **Step 7:** Commit `feat(core): G0 brief scenarios, interop; roadmap 1b-4`.
