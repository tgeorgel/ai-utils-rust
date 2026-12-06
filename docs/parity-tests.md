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
| `test_brief_criteria.py` | mixed | white-box: cuts `brief_criteria_issues` from `ai-brief`; black-box: `ai-brief --run` | 1b-4 |
| `test_criteria_lint.sh` | white-box | cuts `lint_task_criteria` from `ai-brief` | 1b-4 |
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

## Corrections to the starting tags

- `test_history.sh` is **mixed**, not black-box: its alias-table case sources
  `lib.sh` and extracts a function from `ai-history`.
- `test_codex.py` and `test_agents_view.sh` are mixed as expected;
  `test_codex.py` runs `ai-eval` for its evaluator case.

All other starting tags held.
