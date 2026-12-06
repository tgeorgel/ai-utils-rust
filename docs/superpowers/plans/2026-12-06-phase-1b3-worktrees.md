# Phase 1b-3 — Worktree isolation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port `## Isolation: worktree` into `core`, proven equal to the bash tool. That covers the `lib.sh` worktree helpers, the run's isolation gate, grading inside the worktree, landing a passed task on its branch, and pruning finished worktrees. It is proven by `tests/test_worktree.sh` ported case by case, by differential tests of every helper and run path, and by the G0 worktree scenarios run end to end.

**Architecture:**
- `worktree.rs` grows from the 1b-1 read-only queries into the full helper set. Every git call shells out to `git -C <dir>`, as bash does and as `worktree.rs` already does.
- `run` replaces its 1b-2 refusal stub with bash's isolation block.
- `eval` replaces its "not ported" stub with the rewritten task copy and the worktree working directory.
- `run/outcome.rs` gains the landing step.
- The sweep's `prune` hook gets its real function.

Nothing here touches a shared project: the 1b-2 suite must pass with no golden edits.

**Tech Stack:** Rust ≥ 1.99, `ai-core` (1a, 1b-1, 1b-2). At runtime: `git` ≥ 2.48 (for `worktree add --relative-paths`, as in bash), `bash`, GNU `timeout`. Differential tests run on Linux with GNU tools and `AIU_BASHREF=1`.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md` (§3 gotcha 11, §5 `worktree.rs`, §5.4, §7). Bash reference:
- `reference/ai-utils/lib.sh` l.861–1520: `WORKTREE_DIRNAME` through `rewrite_workdir_paths`.
- `ai-task`:
  - l.215–227: `commit_message_from_report`;
  - l.229–273: `prune_isolated_worktrees`;
  - l.505–515: `--prune-worktrees`;
  - l.606–733: the isolation block;
  - l.815–840: the rewritten prompt;
  - l.1197–1250: landing;
  - l.1554–1556: prune in the sweep.
- `ai-eval` l.160–192, 207–260, 380–405.
- `tests/test_worktree.sh`.
- `CLAUDE.md` section "Worktree isolation" (ten rules).

**Roadmap context:** slice 3 of the 1b split. Row: "`test_worktree.sh` ported; G0 worktree scenarios green". Its 1b-2 hand-offs are listed in the roadmap's "Phase 1b-2: carried forward": the refusal stub, `NothingToGrade` for `Some(worktree)`, no ISOLATED WORKTREE paragraph, landing skipped. Also the 1b-1 hand-off: re-read the clock after the inbox lock once pruning does real work.

## Global Constraints

- **Same data and same text.**
  - Reproduced byte for byte:
    - every line `ai-task --run`, `ai-task --prune-worktrees`, the sweep's prune and `ai-eval` print;
    - every byte written to the result file, the task file and `DONE.md`;
    - every prompt passed to the provider.
  - Every git-visible effect matches: which worktrees exist and are registered, on which branch, with which commits (tree, message and parent), `info/exclude`, `ai-owner`, `ai-setup-done`, `ai-setup-paths`, and `branch.ai/<key>.aiBase`.
- **Commit hashes are masked, not compared.** The `date` shim does not reach git, so the two sides' commits differ in time.
  - Short and full hashes (`\b[0-9a-f]{7,40}\b` inside a `**Branch:**` line, and in printed `ai-task:` lines) mask to `<SHA>`.
  - A test that lands work compares the commit instead by `git log --format='%T%n%B' -1` and the parent's tree.
- **Git in fixtures.**
  - Each fixture repository gets local config: `user.name=test`, `user.email=test@example.invalid`, `commit.gpgsign=false`.
  - The bash side also runs with `GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1`, as `test_worktree.sh` does.
  - Rust-side git children inherit the test process's environment. That is fine, because the local config overrides what matters.
- **`git` ≥ 2.48 everywhere tests run.** `scripts/test-linux` prints `git --version` and fails, never skips, below 2.48.
- **Exported variables are arguments.** Bash exports `AI_WORKTREE`, `AI_MAIN_WORKDIR` and `AI_CONTAINER_PATH` (`ai-task` l.731), so the agent CLI, the test commands and the suggester's call all see them. `core` reads no environment, so the run passes them explicitly to every child that bash's would have reached. A test command that echoes them pins it.
- **Deferrals burn no retry.** The two new ones are the worktree held by a sibling and a failed `## Worktree Setup`. Both requeue with `## Retries` untouched, and their tests assert it.
- **Removal never loses work.**
  - No `--no-verify`.
  - No `rm -rf` outside the prune leftover rule, with all four of its guards.
  - Branches are never deleted.
- **Locks are unchanged:**
  - the project lock is held across the whole isolation block, the work, grading and landing;
  - prune takes the project lock without waiting (`flock -n`) and silently skips a busy project.
- **Unchanged from 1b-2:**
  - errors stop where `set -e` stops (`RunOutcome::Aborted`, with a test per new abort site);
  - no vendor name outside `providers/`;
  - synthetic fixtures only (public repo);
  - unit tests run on macOS and Linux, differential tests under `AIU_BASHREF=1`;
  - masks are `<TS>` and `<TREE>`, plus `<SHA>`.

## Where Laravel Rust comes in

Not in this slice: every rule lives in `crates/core`, which has no Laravel types. Worktree operations are git subprocesses run inside a task run or a sweep, never queue jobs.
- **1c** exposes `ai-task --prune-worktrees` as a console command (`#[command("task:prune-worktrees")]`) plus the `ai-task` shim flag. `dtask`'s WORKTREES section, built in `ai status`, reads `worktree_action` and `branch_base` from this slice.
- **Phase 2** (§5.4) builds the branch sidebar on the same helpers through Laravel controllers. It adds the Files, Setup/Run/Terminal and PR actions on top.

## Decisions this plan makes

- **Git is a subprocess.** There is no libgit2; error texts are git's own, passed through as bash passes them.
- **`worktree_action`, `branch_base` and `branch_base_record` are ported now,** because `test_worktree.sh` covers them. Their consumer, `dtask` WORKTREES, stays in 1c. `ai-brief`'s worktree wiring stays in 1b-4.
- **`rewrite_workdir_paths` is reimplemented in Rust,** including `realpath -m`: canonicalise the longest existing prefix, then resolve the rest lexically. The awk matching rules are kept exactly:
  - whole path components only;
  - the `.ai-worktrees/` guard;
  - leftmost match wins, and the longest pattern wins on a tie;
  - every output line ends in `\n`, as awk's `print` does.
- **Hooks run as bash runs them:** `timeout <limit> bash -e -c <script>` from inside the directory, output to stderr. The setup limit is `task_timeout_min × 60`.
- **The teardown limit is fixed at 300 s.** Bash's `WORKTREE_TEARDOWN_TIMEOUT_SEC` environment override is not read, because `core` reads no environment. This is a recorded departure.
- **New deferral variants:** `Deferral::WorktreeHeld { owner: String }` and `Deferral::WorktreeSetupFailed`.
  - Isolation refusals keep `Review::IsolationRefused(reason)`, with bash's reasons.
  - The 1b-2 `WORKTREE_NOT_PORTED` stub and its test are deleted.
- **`RunRequest` gains `env: Vec<(String, String)>`,** exported by `ShellProvider` on top of the config keys. It is empty for shared projects.
  - Task 4 first checks whether 1b-2 already passes `AI_RUNNER` to the agent, as bash's export does. If it does not, the same field carries it, with a ruling.
- **Test `10e` (a removal git refuses) runs only as non-root,** like bash. In the Docker suite, which runs as root, both sides skip it. On macOS the Rust test runs it.

## Review Focus

- **The path rewrite on real paths.**
  - Cases:
    - a macOS temp directory behind a symlink (`/var` → `/private/var`), so the real path differs from the working directory;
    - a working directory written with a trailing `/`;
    - a task file with no final newline;
    - a line holding the working directory twice, once as a sibling (`demo-old`);
    - a path already inside `.ai-worktrees/`.
  - Expected: bash's bytes, and an idempotent second pass.
  - Pinned in Task 2 (`rewrite_matches_bash_cases`, `rewrite_realpath_symlinked_tmp`).
- **A brief's worktree shared by its tasks.**
  - Task 2 of a brief waits while task 1's failed attempt is uncommitted in the shared worktree. The picker skips it, and a direct `--run` defers it with no retry burned.
  - When task 1 passes, its commit lands and the worktree stays for task 2. When task 2 passes, its commit stacks on task 1's and the worktree is removed.
  - Pinned in Task 6 (`landing_keeps_worktree_for_siblings`) and Task 7 (`g0_brief_stacks_on_one_branch`).
- **A commit a hook refuses.**
  - The task stays PASSED and is archived. The worktree is kept, dirty, with its owner still set. A critical "Commit Refused" notification goes out, and `**Branch:** ai/<key> NOT COMMITTED (commit refused); …` appears in the result and in `DONE.md`.
  - Pinned in Task 6 (`commit_refused_keeps_pass`).
- **The grader is down for an isolated task, then the grade-only resume.** The resumed grading runs its test commands inside the worktree, against the work the first run left uncommitted. Neither the main tree nor a fresh worktree is used.
  - Pinned in Task 5 (`grade_only_resume_grades_the_worktree`).
- **Prune with the project busy and with odd directories.**
  - With bash holding `.locks/<project>.lock`, the Rust sweep prunes nothing in that project and prints nothing.
  - These are never removed:
    - a dirty registered worktree;
    - a directory with a `.git` file or directory;
    - a symlink;
    - the key of a task in flight.
  - Pinned in Task 3 (`prune_guards_match_bash`) and Task 7 (`interop_prune_skips_busy_project`).

---

### Task 1: Test image, git fixtures, base and branch helpers

**Files:**
- Modify: `scripts/test-linux`, `crates/core/src/worktree.rs`, `crates/core/tests/support/launcher.rs`, `crates/core/tests/support/run.rs`
- Test: `crates/core/tests/worktree_refs.rs`, `crates/core/tests/worktree_refs_diff.rs`

**Interfaces:**
- **Helpers** in `worktree.rs`, each named after its bash function:
  - `task_base_branch(task_path: &Path, content: &str, tree: &Tree, proj: &str, home: &Path) -> String`: empty when unset everywhere. `~/` in `## Brief` expands through `home`.
  - `branch_unmerged(repo: &Path, branch: &str, base: &str) -> bool`: any git error reads as unmerged (true).
  - `worktree_base_ref(workdir: &Path, parent: &str, base: &str) -> Result<String, String>`: the `Err` is bash's message `base branch '<b>' does not resolve in <workdir>`.
  - `branch_base_record(repo: &Path, key: &str, base: &str) -> bool` and `branch_base(repo: &Path, key: &str, fallback: &str) -> String` (fallback default `HEAD` at the call site).
  - `worktree_action(top: &Path, key: &str, base: &str, n_live: usize, n_review: usize) -> &'static str`: one of `fix`, `wait`, `commit`, `prune`, `merge`, `done`.
  - `active_task_keys(tree: &Tree, exclude: Option<&Path>) -> Vec<String>`.
- **Harness:**
  - `Fixture::git_repo(&self, rel: &str) -> PathBuf` creates `home/<rel>` with `main`, one commit of `file.txt` and `sub/inner.txt`, and the local config from Global Constraints.
  - `Fixture::bash_lib(&self, script: &str) -> Output` runs `source lib.sh; <script>` with the fixture's `HOME` and `TASKS_DIR` and the git environment variables.
  - The `<SHA>` mask goes in `support/run.rs`.
- [ ] **Step 1: The test image.** In `scripts/test-linux`, when `git --version` is below 2.48, install a newer git (Debian backports or a source build cached in the `aiu-cargo-home` volume; your choice, but it must be idempotent and offline after the first run). Print the version, and exit non-zero if it is still below 2.48. Expected: `git version 2.48` or later in the output.
- [ ] **Step 2: Failing tests** in `worktree_refs.rs`. Each is a `test_worktree.sh` case, named after it:
  - `case_7_base_ref`: unmerged parent branch; base branch; `HEAD`; a missing base is an `Err` with bash's text; an ff-merged parent falls back to the base.
  - `case_7b_merged_by_patch`: rebased copy counts as merged, altered patch does not, a missing branch reads as unmerged.
  - `case_task_base_branch`: own, then brief, then `~/` brief, then project; a brief with no base, a gone brief and no brief all fall to the project; unset everywhere is empty.
  - `case_worktree_action`: the nine assertions of the bash block, in order.
  - `case_branch_base`: the eight assertions, including first-record-wins and the record dropped with `git branch -D`.
  - `case_13_active_task_keys`: inbox, run and review; `exclude` hides only that file.
- [ ] **Step 3: Failing differential tests** in `worktree_refs_diff.rs`. Each helper runs through `bash_lib` and through Rust on twin fixtures, comparing stdout, exit status and the resulting `git config --get-regexp '^branch\.'`. Same cases as Step 2, plus:
  - a `## Base Branch` value in backticks;
  - a `## Brief` path with backticks;
  - a parent name that is not a usable slug (`@@@`).
- [ ] **Step 4:** Run `cargo test -p ai-core --test worktree_refs` and `scripts/test-linux --test worktree_refs_diff`. Expected: FAIL (missing items).
- [ ] **Step 5:** Implement the helpers and the harness.
- [ ] **Step 6:** Run both again. Expected: PASS; on macOS the differential tests print `skipped: AIU_BASHREF unset`.
- [ ] **Step 7:** Commit `feat(core): worktree base and branch helpers; git >= 2.48 in the Linux image`.

### Task 2: Path rewrite and commit message

**Files:**
- Modify: `crates/core/src/worktree.rs`
- Test: `crates/core/tests/worktree_rewrite.rs`, `crates/core/tests/worktree_rewrite_diff.rs`

**Interfaces:**
- `rewrite_workdir_paths(input: &[u8], workdir: &Path, wt: &Path, container: &str, home: &Path, err: &mut dyn Write) -> Vec<u8>`. Bash's `## Container Path ignored: …` line goes to `err`; the run and eval call sites discard it, as bash's `2>/dev/null` does.
- `realpath_m(p: &Path) -> PathBuf`: `realpath -m`.
- `commit_message_from_report(report: &[u8]) -> Vec<u8>`.
- [ ] **Step 1: Failing tests** in `worktree_rewrite.rs`:
  - `case_9_rewrite`: the eleven bash assertions.
  - `case_10_subdirectory_container`: no container rewrite when the working directory is below the top.
  - `rewrite_realpath_symlinked_tmp`: a workdir reached through a symlink rewrites both spellings.
  - `rewrite_idempotent`: a second pass changes nothing.
  - `rewrite_adds_final_newline`: input without a final `\n` gains one; empty input gives empty output.
  - `commit_message_cases`: the section up to the next `## ` or `---`; code fences dropped; leading and trailing blank lines dropped; no section gives empty output.
- [ ] **Step 2: Failing differential test** `rewrite_matches_bash_cases`: one table of at least 25 inputs run through bash's function and Rust's, bytes and stderr equal. It covers every Review Focus line-one case, plus:
  - `$HOME/`, `${HOME}/` and `~/`;
  - two pairs matching at one position, where the longest wins;
  - a backticked path, a quoted path, a path followed by `:`, `.`, `)` and `-`;
  - CRLF lines;
  - a workdir outside `$HOME`;
  - a container path given for a top-level and for a subdirectory workdir.
  - Also `commit_message_matches_bash` over the same report fixtures.
- [ ] **Step 3:** Run `cargo test -p ai-core --test worktree_rewrite` and `scripts/test-linux --test worktree_rewrite_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run both again. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): rewrite_workdir_paths and commit_message_from_report`.

### Task 3: Worktree lifecycle and prune

**Files:**
- Modify: `crates/core/src/worktree.rs`
- Create: `crates/core/src/worktree/prune.rs` if `worktree.rs` passes ~600 lines (then `worktree.rs` becomes `worktree/mod.rs`).
- Test: `crates/core/tests/worktree_life.rs`, `crates/core/tests/worktree_life_diff.rs`

**Interfaces:**
- **Creating and claiming:**
  - `worktree_ensure(workdir: &Path, name: &str, base: &str, err: &mut dyn Write) -> Result<PathBuf, EnsureError>`, where `EnsureError { code: u8, message: String }` and `code` is 1 (not a repository, or bad slug) or 3 (git refused). `message` is the last stderr line, which the run's refusal reason uses. Git's own output goes to `err`.
  - `worktree_claim(wt: &Path, slug: &str) -> Result<(), ClaimError>`, where `ClaimError::Held(owner)` matches bash's exit 1 and `ClaimError::NoGitDir` its exit 2.
- **Hooks:**
  - `worktree_hook_script(section: &str) -> Option<String>`.
  - `worktree_setup(wt: &Path, main: &Path, script: &str, limit_sec: u64, err: &mut dyn Write) -> bool`: false is bash's 2.
  - `worktree_teardown(dir: &Path, main: &Path, script: &str, container: &str, label: &str, err: &mut dyn Write)`.
  - `worktree_container_path(workdir: &Path, container: &str) -> String`.
- **Landing and removal:**
  - `worktree_commit(wt: &Path, msg: &Path) -> bool`.
  - `worktree_remove(workdir: &Path, name: &str, teardown: &str, container: &str, proj: &str, err: &mut dyn Write) -> bool`.
  - `worktree_prune(tree: &Tree, workdir: &Path, teardown: &str, container: &str, proj: &str, err: &mut dyn Write) -> Vec<String>`: the pruned slugs.
  - `prune_isolated_worktrees(ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write)`: per project, `flock -n` on the project lock, prefixes on `err`, the `ai-task: pruned worktree <proj>/<slug> (branch ai/<slug> kept)` lines on `out`.
- [ ] **Step 1: Failing tests** in `worktree_life.rs`, one per bash case, named after it:
  - `case_3_ensure`: create, reuse keeps changes, a single exclude line, a relative `.git` link, squatter refused with 3 and kept, non-repository is 1.
  - `case_4_setup`: runs once, records the symlink in `ai-setup-paths`, a failure returns false and leaves no marker.
  - `case_5_dirty_commit`: setup artefacts are neither dirty nor committed; nothing to commit is success.
  - `case_6_remove_recheckout`: a dirty worktree is refused and keeps its file; a clean one is removed and keeps its branch; re-ensure checks the branch out again.
  - `case_8_prune`, `case_10_subdirectory_ensure`, `case_12_claim_owner`.
  - `case_14_blocker`: re-run against the 1b-1 `worktree_blocker`, now with real worktrees.
  - `case_10_teardown_a` through `case_10_teardown_d`: env and cwd seen by the hook, the container worktree only from the top, no teardown on a dirty worktree, a failing teardown warns with bash's text and still removes, the leftover rules.
  - `case_10_teardown_e`: skipped as root.
- [ ] **Step 2: Failing differential tests** in `worktree_life_diff.rs`. Every Step 1 case runs as a script against bash's functions and as the Rust calls on twin fixtures. Compare:
  - stdout, stderr and exit status;
  - `git worktree list --porcelain` (masked);
  - the files under `.ai-worktrees/` and `git log --format=%T%n%B ai/<key>`;
  - the git-dir bookkeeping files.
  - Plus `prune_guards_match_bash`: one tree holding a dirty registered worktree, a `.git` file, a `.git` directory, a symlink, an active key, a clean finished worktree and a leftover. Plus `prune_isolated_worktrees_output`: two isolated projects and one shared, `out` and `err` bytes equal.
- [ ] **Step 3:** Run `cargo test -p ai-core --test worktree_life` and `scripts/test-linux --test worktree_life_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement. Hooks run as `timeout <limit> bash -e -c <script>` with the directory as cwd and `AI_MAIN_WORKDIR`, `AI_WORKTREE` and (when set) `AI_CONTAINER_WORKTREE` in its environment; stdout and stderr go to `err`.
- [ ] **Step 5:** Run both again. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): worktree lifecycle, teardown and prune`.

### Task 4: The run's isolation gate and prompt

**Files:**
- Modify: `crates/core/src/run/mod.rs`, `crates/core/src/prompt.rs`, `crates/core/src/providers/mod.rs`, `crates/core/src/providers/shell.rs`, `crates/core/src/suggest.rs`
- Test: `crates/core/tests/run_worktree_diff.rs`, `crates/core/tests/run_worktree.rs`

**Interfaces:**
- **Isolation state:** `run::Isolated { worktree: PathBuf, branch: String, key: String, main_workdir: PathBuf, container_path: String, project: String }`. It is held by the run from the isolation block onward. `Isolated::env(&self) -> Vec<(String, String)>` gives the three exported variables.
- **New deferrals:** `Deferral::WorktreeHeld { owner: String }` and `Deferral::WorktreeSetupFailed`.
- **Prompt:** `prompt::work_prompt(ctx, task_file, project, provider, isolated: Option<&Isolated>, err)`. When `isolated` is set:
  - the task text is the rewritten text;
  - the workdir is the worktree;
  - the ISOLATED WORKTREE paragraph, including its container note, is appended where bash appends it: after the PROJECT CONTEXT paragraph, before the project instructions and the provider extra (`ai-task` l.836–845).
- **Environment:** `RunRequest.env: Vec<(String, String)>`. The suggester's provider call and the test commands receive the same list.
- [ ] **Step 1:** Check whether 1b-2 passes `AI_RUNNER` to the agent CLI, as bash's export does. Record what you find in the report. If it does not, carry it in `RunRequest.env` too, and add `AI_RUNNER` to the env-echo assertions below.
- [ ] **Step 2: Failing differential tests** in `run_worktree_diff.rs`. Each compares, as in 1b-2, the tree, the recorded calls (prompt, args, runner), stdout, notifications and `DONE.md`, plus the git state:
  - `refuse_no_working_directory`, `refuse_working_directory_missing`, `refuse_no_usable_key`, `refuse_base_unresolvable`, `refuse_ensure_failed` (a squatter directory), `refuse_unknown_isolation`. Each goes to `review/` with bash's reason, no provider call, retries untouched.
  - `held_by_sibling_defers`: a sibling owns the dirty shared worktree. Expected: DEFERRED line, stdout line, requeue, no notification, retries untouched.
  - `setup_failure_defers`: critical notification, requeue, no marker, retries untouched.
  - `first_run_creates_worktree_and_prompt`: the prompt carries the rewritten task text and the ISOLATED WORKTREE paragraph, the workdir argument is the worktree, the `ai-task: worktree … on branch … (from …)` line is printed, and `aiBase` is recorded.
  - `container_note_in_prompt`: with `## Container Path` at the top level.
  - `base_from_unmerged_parent`: a `## Depends-on` parent archived in `done/` with its own brief key branches from `ai/<parent-key>`.
  - `base_from_parent_slug`: a parent without `## Brief` branches from `ai/<parent-slug>`.
  - `retry_reuses_worktree`: the second attempt sees the first attempt's uncommitted file.
  - `alias_project_is_isolated`: a task naming a declared alias of an isolated project.
  - `env_reaches_agent_and_tests`: the stub's `ai_run` and a `## Test Command` both echo `AI_WORKTREE`, `AI_MAIN_WORKDIR` and `AI_CONTAINER_PATH` into files; the bytes are equal.
- [ ] **Step 3: Failing Rust-only tests** in `run_worktree.rs`:
  - `shared_project_prompt_unchanged`: the 1b-2 prompt goldens, unedited.
  - One `Aborted` test per new `set -e` stop. At least: the `requeue_task` move failing on each of the two new deferrals, and the review move failing in `isolation_refuse`. Prove each against bash in the differential file where it can be set up identically.
- [ ] **Step 4:** Run `cargo test -p ai-core --test run_worktree` and `scripts/test-linux --test run_worktree_diff`. Expected: FAIL.
- [ ] **Step 5:** Implement. Delete `WORKTREE_NOT_PORTED` and `run_work_diff::worktree_isolation_refused_not_ported`. The isolation block runs after the project lock and before the grade-only check, as bash's does (gotcha 5 of split grading).
- [ ] **Step 6:** Run the two commands, then the whole suite (`cargo test --workspace`; `scripts/test-linux`). Expected: PASS, with no 1b-2 golden or test edited except the deleted stub test.
- [ ] **Step 7:** Commit `feat(core): worktree isolation gate, rewritten prompt, exported env`.

### Task 5: Grading inside the worktree

**Files:**
- Modify: `crates/core/src/eval/mod.rs`, `crates/core/src/eval/tests_cmd.rs`, `crates/core/src/eval/prompt.rs`, `crates/core/src/run/outcome.rs`
- Test: `crates/core/tests/eval_worktree_diff.rs`

**Interfaces:**
- `EvalArgs.worktree: Option<&WorktreeInputs>` (from 1b-2) is now honoured:
  - the task is read from a rewritten copy, held in its own temporary file and dropped on every return;
  - test commands run with the worktree as cwd (`( cd "$WORKTREE" && … )`);
  - the grader prompt carries bash's ISOLATED WORKTREE note after the task text;
  - the grader's workdir is the worktree;
  - the 1b-2 "not a directory" exit 2 stays.
- `run/outcome.rs` passes the `Isolated` triple to `evaluate` on both the normal path and the grade-only path.
- [ ] **Step 1: Failing differential tests** in `eval_worktree_diff.rs`. They run `ai-eval` with `AI_WORKTREE` set on the bash side and `evaluate` with `WorktreeInputs` on the Rust side:
  - `test_commands_run_in_worktree` (`pwd` into the capture);
  - `test_command_paths_rewritten`;
  - `grader_prompt_note_and_workdir`;
  - `worktree_missing_exits_2`;
  - `main_workdir_unset_exits_2`;
  - `criteria_read_from_rewritten_copy`;
  - `rewritten_copy_removed` (no temp file left on PASS, FAIL or a timeout).
- [ ] **Step 2: Failing run-level differential test** `grade_only_resume_grades_the_worktree`, in `run_worktree_diff.rs`:
  - run 1: the grader runner hits an auth failure, so the task gets `## Awaiting-Eval`;
  - run 2: a grade-only resume, whose `## Test Command` checks the file run 1 left uncommitted in the worktree;
  - expected: PASS, one work call in total, the work landed (after Task 6; until then, assert the grading only).
- [ ] **Step 3:** Run `scripts/test-linux --test eval_worktree_diff --test run_worktree_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement. Remove the `NothingToGrade` "not ported" branch.
- [ ] **Step 5:** Run again, then the whole suite on both platforms. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): ai-eval grades inside the worktree`.

### Task 6: Landing a passed task

**Files:**
- Modify: `crates/core/src/run/outcome.rs`
- Test: `crates/core/tests/run_landing_diff.rs`

**Interfaces:**
- **The note:** `run::outcome::land(iso: &Isolated, ctx: &Ctx, result_file: &Path, task_file: &Path, deps: &RunDeps, err: &mut dyn Write) -> io::Result<String>` returns bash's `WORKTREE_NOTE`. The note is appended to the result file as `\n**Branch:** <note>\n`, and printed on the `DONE.md` entry's `**Branch:**` line, at bash's positions in both.
- **The commit message:** `commit_message_from_report`, with the fallback `ai-task: <name>` and then `\nAI-Task: <name>\n`.
- **The sibling count:** `active_task_keys(tree, Some(task_file))` matching the key.
- **Removal:** `worktree_remove` gets the project's `## Worktree Teardown`, and its stderr is printed prefixed `ai-task: `.
- [ ] **Step 1: Failing differential tests** in `run_landing_diff.rs`. Compare everything Task 4 compares, plus `git log --format=%T%n%B` of `ai/<key>` and the worktree's existence and dirtiness:
  - `landing_removes_worktree`: the commit message comes from the report's `## Suggested Commit Message`, with the trailer; the note reads `… at <SHA> (worktree removed)`.
  - `landing_fallback_message`: a report with no suggested message.
  - `landing_keeps_worktree_for_siblings`: another task of the brief is in `inbox/`; the note reads `(worktree kept for 1 more task(s) of the brief)`.
  - `landing_teardown_warning`: a failing teardown; the warning reaches stderr with the `ai-task: ` prefix, and the worktree is removed.
  - `landing_remove_refused`: a file git cannot delete, as non-root only; the note reads `(worktree kept: <path>)`.
  - `commit_refused_keeps_pass`: a `pre-commit` hook exits 1, so the task is archived as PASS, the note is `NOT COMMITTED`, and the critical notification goes out.
  - `setup_artefact_not_committed`.
  - `owner_cleared_after_landing`.
  - Ordering against bash: landing runs after grading and before the `DONE.md` entry, the suggester and the archive. Check the order in bash l.1197–1272 and assert it through the recorded stub calls and the file states.
- [ ] **Step 2:** Run `scripts/test-linux --test run_landing_diff`. Expected: FAIL.
- [ ] **Step 3:** Implement. A failed `git rev-parse --short HEAD` after a successful commit is a `set -e` stop in bash (a plain assignment). Return `Aborted` at the same point and test it if it can be reached without root; otherwise ledger it as unreachable.
- [ ] **Step 4:** Run again, then the whole suite on both platforms. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): land a passed worktree task on its branch`.

### Task 7: Sweep prune, G0 worktree scenarios, interop, roadmap

**Files:**
- Modify: `crates/core/src/sweep/mod.rs`, `crates/core/tests/g0_shared.rs` (rename its harness module to `support/g0.rs` if shared), `docs/parity-tests.md`, `docs/superpowers/plans/2026-12-05-roadmap.md`
- Create: `crates/core/tests/g0_worktree.rs`, `crates/core/tests/interop_worktree.rs`

**Interfaces:**
- **The sweep's prune:** the sweep calls `prune_isolated_worktrees` where bash l.1554 does.
  - The production `SweepDeps::prune` is that function. The test harness keeps the injectable hook.
- **The clock:** read again after the inbox lock is taken (1b-1 hand-off). The `started=` field and the pick-time cooldown checks use the re-read value. A test advances the fake clock inside `prune` and asserts that `started=` shows the later time.
- **`ai-task --prune-worktrees`:** `prune_command(ctx, out, err) -> u8` prints the pruned lines, or `No finished worktree to prune.`, and returns 0.
- [ ] **Step 1: Failing G0 scenarios** in `g0_worktree.rs`. Each drives sweeps until idle, with the in-process spawner from 1b-2:
  - `g0_brief_stacks_on_one_branch`: three tasks of one brief chained by `## Depends-on` all pass. `ai/<brief-key>` holds three commits in order, and the worktree is removed after the third.
  - `g0_retry_reuses_worktree`: FAIL, then PASS on the same worktree, with one commit.
  - `g0_sibling_in_review_blocks_only_its_brief`: task 1 of brief A reaches `review/` with uncommitted work, so task 2 of A is skipped by the picker every sweep. Brief B's task and a shared-project task still run.
  - `g0_grader_down_isolated`: an auth failure, a grade-only resume in the same worktree, then landing.
  - `g0_commit_refused`: the PASS is archived, the worktree is kept, and the next sweep's prune keeps it because it is dirty.
  - `g0_setup_failure_defers_then_runs`: setup fails once (the hook reads a counter file) and succeeds on the next claim. No retry is burned.
  - `g0_prune_after_finish`: a finished task's clean worktree, left by a crash before landing, is pruned by the next sweep.
- [ ] **Step 2: Failing interop tests** in `interop_worktree.rs`, Linux only:
  - `interop_prune_skips_busy_project`: bash holds `.locks/<project>.lock`, the Rust sweep prunes nothing there and prints nothing; then the reverse.
  - `interop_bash_then_rust_same_brief`: bash runs task 1 of a brief and Rust runs task 2. The commits stack on one branch, and the claim and blocker rules hold across the two implementations.
- [ ] **Step 3:** Run `cargo test -p ai-core --test g0_worktree` and `scripts/test-linux --test g0_worktree --test interop_worktree`. Expected: FAIL.
- [ ] **Step 4:** Implement the wiring and the command.
- [ ] **Step 5:** Run again, then the whole suite on both platforms. Expected: PASS. Run `g0_worktree` and `interop_worktree` three more times on Linux; all pass.
- [ ] **Step 6: Docs.**
  - `docs/parity-tests.md`: every `test_worktree.sh` case names its Rust test. That covers 1–14, 7b, `task_base_branch`, `worktree_action`, `branch_base` and 10a–e.
  - The roadmap:
    - the 1b-3 row is done, with its exit criterion;
    - "Phase 1b-3" sections for quirks reproduced (with test names), deliberate departures (at least the teardown timeout override, plus every ledger departure) and carried forward;
    - the 1b-2 carried-forward 1b-3 lines are marked done;
    - the git ≥ 2.48 runtime requirement is added to the 1c `ai doctor` line.
- [ ] **Step 7:** Commit `feat(core): sweep prune, G0 worktree scenarios, interop; roadmap 1b-3`.
