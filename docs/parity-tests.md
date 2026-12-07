# Parity test inventory

Every file in `reference/ai-utils/tests/`, how it is exercised, and which
slice owns it. Tags:

- **black-box**: runs a script. Runs unchanged against the 1c shims.
- **white-box**: sources `lib.sh` (or a provider) or cuts a function out of a
  script. Ported as Rust tests.
- **mixed**: both; each test case is tagged.
- **not ported**: dropped, with the reason.

The launcher harness (`crates/core/tests/support/launcher.rs`) runs the real
bash `ai-task` against a throwaway task tree, as `test_task_picker.py` does,
so the Rust port can be run on a cloned tree and compared. Differential tests
run only with `AIU_BASHREF=1` (`scripts/test-linux` sets it).

| File | Tag | Subject | Owner |
|---|---|---|---|
| `test_task_picker.py` | black-box | `ai-task` picker, claim, cooldowns, preconditions, dry run | 1b-1 |
| `test_dependency_locations.py` | white-box | sources `lib.sh`, calls `blocked_inbox_tasks` | 1b-1 |
| `test_propose_launch.sh` | black-box | `ai-task` launching a detached `ai-propose` after grading | 1c (black-box against the shims; its `9>&-` property is the close-on-exec guarantee of the production `ProposalLauncher`, pinned by a 1c test) |
| `test_propose.sh` | black-box | `ai-propose` | 1b-6 |
| `test_codex.py` | mixed | white-box: codex provider functions through `lib.sh`; black-box: `ai-eval` | covered by the shell provider, which sources the real provider files; run as-is in 1c |
| `test_claude_auth.sh` | white-box | sources `providers/claude.sh`, calls `ai_is_auth_failure` | covered by the shell provider, which sources the real provider files; run as-is in 1c |
| `test_worktree.sh` | white-box | sources `lib.sh`, worktree helpers | 1b-3 (done; per-case owners below) |
| `test_brief_criteria.py` | mixed | white-box: cuts `brief_criteria_issues` from `ai-brief`; black-box: `ai-brief --run` | 1b-4 (done; per-test owners below); the file itself runs against the shims in 1c |
| `test_criteria_lint.sh` | white-box | cuts `lint_task_criteria` from `ai-brief` | 1b-4 (done; per-block owners below) |
| `test_operator_routes.py` | black-box | `ai-scheduled --force`, operator routes | 1b-5 |
| `test_agents_view.sh` | mixed | white-box: sources `lib.sh` for `schedule_period_sec`, `agent_memory_summary`; black-box: `dtask` AGENTS section | 1b-5 (helpers), 1c (`dtask` output) |
| `test_review_views.sh` | black-box | `dtask` rows and SUGGESTIONS | 1c (`ai status`) |
| `test_ask.sh` | black-box | `ai-ask` | 1b-6 |
| `test_history.sh` | mixed | black-box: `ai-history`; one white-box case sources `lib.sh` and cuts `_canon` from `ai-history` to compare it with `canonical_project` | 1b-6 |
| `test_dashboard.py` | black-box | `dashboard_view.py`, the curses viewer `dtask -w` execs | 1c (`ai status --watch`) |

## `test_worktree.sh`, case by case

Each case of `reference/ai-utils/tests/test_worktree.sh` and the Rust tests
that own it, in `crates/core/tests/`. A `_diff` file compares against bash's
own functions (`AIU_BASHREF=1`); the others run on macOS and Linux.

| Case | Subject | Rust tests |
|---|---|---|
| 1 | `project_isolation` (and an alias resolved first) | `project::isolation_values`, `project::isolation_unknown_is_error`, `project_diff::project_readers_match_bash`, `run_worktree_diff::alias_project_is_isolated` |
| 2 | `worktree_slug` | `worktree_query::slug_rules`, `worktree_query_diff::slug_matches_bash` |
| 3 | `worktree_ensure`: create, reuse | `worktree_life::case_3_ensure`, `worktree_life_diff::case_3_ensure`, `worktree_life_diff::ensure_exclude_without_newline` |
| 4 | `worktree_setup` | `worktree_life::case_4_setup`, `worktree_life_diff::case_4_setup` |
| 5 | `worktree_dirty` / `worktree_commit` | `worktree_life::case_5_dirty_commit`, `worktree_life_diff::case_5_dirty_commit` |
| 6 | `worktree_remove`, re-checkout | `worktree_life::case_6_remove_recheckout`, `worktree_life_diff::case_6_remove_recheckout` |
| 7 | `worktree_base_ref` | `worktree_refs::case_7_base_ref`, `worktree_refs_diff::case_7_base_ref` |
| 7b | merged by patch (`branch_unmerged`) | `worktree_refs::case_7b_merged_by_patch`, `worktree_refs_diff::case_7b_merged_by_patch` |
| 8 | `worktree_prune` | `worktree_life::case_8_prune`, `worktree_life_diff::case_8_prune`, `worktree_life_diff::prune_guards_match_bash` |
| 9 | `rewrite_workdir_paths` | `worktree_rewrite::case_9_rewrite`, `worktree_rewrite_diff::rewrite_matches_bash_cases` |
| 10 | a working directory below the repository top | `worktree_life::case_10_subdirectory_ensure`, `worktree_life_diff::case_10_subdirectory_ensure`, `worktree_rewrite::case_10_subdirectory_container` |
| 11 | `worktree_key` | `worktree_query::key_from_brief_basename`, `worktree_query_diff::key_and_blocker_match_bash` |
| 12 | `worktree_claim` / `worktree_owner` | `worktree_life::case_12_claim_owner`, `worktree_life_diff::case_12_claim_owner` |
| 13 | a brief's worktree survives while a task is in flight (`active_task_keys`) | `worktree_refs::case_13_active_task_keys`, `worktree_refs_diff::case_13_active_task_keys` |
| 14 | `worktree_blocker` | `worktree_life::case_14_blocker`, `worktree_life_diff::case_14_blocker`, `worktree_query::blocker_cases` |
| `task_base_branch` | task, then brief, then project | `worktree_refs::case_task_base_branch`, `worktree_refs_diff::case_task_base_branch` |
| `worktree_action` | one next step per branch | `worktree_refs::case_worktree_action`, `worktree_refs_diff::case_worktree_action` |
| `branch_base` | the merge target recorded per branch | `worktree_refs::case_branch_base`, `worktree_refs_diff::case_branch_base` |
| 10a | teardown env and cwd, container path only from the top | `worktree_life::case_10_teardown_a`, `worktree_life_diff::case_10_teardown_a` |
| 10b | a failing teardown warns, removal goes on | `worktree_life::case_10_teardown_b`, `worktree_life_diff::case_10_teardown_b` |
| 10c | a leftover is cleared by prune after its teardown | `worktree_life::case_10_teardown_c`, `worktree_life_diff::case_10_teardown_c` |
| 10d | kept: a `.git` entry, an active key | `worktree_life::case_10_teardown_d`, `worktree_life_diff::case_10_teardown_d` |
| 10e | a removal git refuses (non-root only) | `worktree_life::case_10_teardown_e`, `worktree_life_diff::case_10_teardown_e` (run by the non-root pass of `scripts/test-linux`) |

The sweep's prune and `ai-task --prune-worktrees` are covered beyond the
bash suite by `worktree_life_diff::prune_isolated_worktrees_output`,
`worktree_life_diff::prune_command_matches_bash`, the G0 scenarios in
`g0_worktree` and the interop tests in `interop_worktree`.

## `test_criteria_lint.sh`, block by block

Each numbered block of `reference/ai-utils/tests/test_criteria_lint.sh` and
the Rust tests that own it, in `crates/core/tests/`. `criteria_lint.rs` ports
each block as written (macOS and Linux); `criteria_lint_diff::lint_matches_bash`
runs the six fixtures and a wider corpus (fences, the five shapes,
multi-byte text) through bash's own
`lint_task_criteria` and compares the rewritten file byte for byte
(`AIU_BASHREF=1`).

| Block | Subject | Rust tests |
|---|---|---|
| 1 | the raw, unjoined phrase grep warns (one shape-5 hit) | `criteria_lint::lint_1_raw_phrase_grep_warns`, `criteria_lint_diff::lint_matches_bash` |
| 2 | the same criterion joined with `tr` is silent | `criteria_lint::lint_2_tr_join_is_silent`, `criteria_lint_diff::lint_matches_bash` |
| 3 | a single-token pattern is silent | `criteria_lint::lint_3_single_token_is_silent`, `criteria_lint_diff::lint_matches_bash` |
| 4 | no `## Acceptance Criteria`: status 0, file untouched | `criteria_lint::lint_4_no_criteria_untouched`, `criteria_lint::lint_4b_missing_file_is_ok`, `criteria_lint_diff::lint_matches_bash` |
| 5 | both forms in one file: exactly one hit | `criteria_lint::lint_5_both_forms_one_hit`, `criteria_lint_diff::lint_matches_bash` |
| 6 | shape 4 (git working-tree state) still fires, shape 5 does not | `criteria_lint::lint_6_git_state_still_fires`, `criteria_lint_diff::lint_matches_bash` |

## `test_brief_criteria.py`, test by test

Each test of `reference/ai-utils/tests/test_brief_criteria.py` and the Rust
tests that own it. The four white-box tests call `brief_criteria_issues`:
`brief_criteria.rs` ports them (macOS and Linux) and
`brief_criteria_diff::issues_match_bash` runs their drafts and a wider corpus
through bash's own function. The eight black-box tests run
`ai-brief --run`: `brief_run.rs` ports them on the Rust `decompose`, and
`brief_run_diff::run_matches_bash` runs each case (same name, without the
`test_` prefix) on twin fixtures, bash against Rust: stdout, stderr, status,
notifications, every call and every file under `tasks/`.

| Test | Subject | Rust tests |
|---|---|---|
| `test_git_variants_and_multiline` | five git working-tree shapes, a multi-line numbered item | `brief_criteria::test_git_variants_and_multiline`, `brief_criteria_diff::issues_match_bash` |
| `test_valid_counts_reporting_and_content_checks` | seven criteria that must pass | `brief_criteria::test_valid_counts_reporting_and_content_checks`, `brief_criteria_diff::issues_match_bash` |
| `test_wrapping_and_incomplete_checks` | phrase search, ellipsis, empty checklist, malformed delimiters | `brief_criteria::test_wrapping_and_incomplete_checks`, `brief_criteria_diff::issues_match_bash` |
| `test_validator_never_executes_commands` | a `touch` in a criterion is never run | `brief_criteria::test_validator_never_executes_commands`, `brief_criteria_diff::issues_match_bash` |
| `test_valid_draft_uses_one_call` | a valid draft: one call, brief archived | `brief_run::test_valid_draft_uses_one_call`, `brief_run_diff::run_matches_bash` |
| `test_repair_publishes_only_corrected_tasks` | one repair call; only the repaired draft is published, stamped | `brief_run::test_repair_publishes_only_corrected_tasks`, `brief_run_diff::run_matches_bash` |
| `test_failed_validation_restores_brief_and_retains_diagnostics` | a repair that still fails: brief restored, `.raw` holds both validations | `brief_run::test_failed_validation_restores_brief_and_retains_diagnostics`, `brief_run_diff::run_matches_bash` |
| `test_empty_repair_is_rejected` | an empty repair | `brief_run::test_empty_repair_is_rejected`, `brief_run_diff::run_matches_bash` |
| `test_renamed_repair_is_rejected` | a repair that renames a task | `brief_run::test_renamed_repair_is_rejected`, `brief_run_diff::run_matches_bash` |
| `test_repair_timeout_does_not_publish_partial_output` | the repair times out (124) | `brief_run::test_repair_timeout_does_not_publish_partial_output`, `brief_run_diff::run_matches_bash` |
| `test_exhausted_budget_does_not_start_repair` | `brief_timeout_min=0`: no repair call | `brief_run::test_exhausted_budget_does_not_start_repair`, `brief_run::repair_budget_spent_by_first_call`, `brief_run_diff::run_matches_bash` |
| `test_repair_auth_sets_cooldown` | an auth failure in the repair sets the decomposing runner's cooldown | `brief_run::test_repair_auth_sets_cooldown`, `brief_run_diff::run_matches_bash`, `brief_run_diff::run_runner_and_call_match_bash` |

Beyond the two bash files, `ai-brief` and `ai-briefs` are covered by the
differential tests of each helper (`brief_files_diff`: stamp, extraction,
dependency graph; `brief_prompt_diff`: the decomposition and repair prompts,
model and timeout), of the whole run (`brief_run_diff`) and of the launcher
and fan-out (`brief_launch_diff::launch_matches_bash`); by the G0 scenarios in
`g0_brief`; and by the interop tests in `interop_brief` (Linux,
`AIU_BASHREF=1`).

## Corrections to the starting tags

- `test_history.sh` is **mixed**, not black-box: its alias-table case sources
  `lib.sh` and extracts a function from `ai-history`.
- `test_codex.py` and `test_agents_view.sh` are mixed as expected;
  `test_codex.py` runs `ai-eval` for its evaluator case.

All other starting tags held.
