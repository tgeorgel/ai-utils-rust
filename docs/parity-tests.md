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
| `test_operator_routes.py` | black-box | `ai-scheduled --force`, operator routes | 1b-5 (done; per-test owners below); the file itself runs against the shims in 1c |
| `test_agents_view.sh` | mixed | white-box: sources `lib.sh` for `schedule_period_sec`, `agent_memory_summary`; black-box: `dtask` AGENTS section | `schedule_period_sec`: done in 1a (`job_diff::schedule_period_matches_bash`); 1c (`agent_memory_summary` and the `dtask` output, with `ai status`) |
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

## `test_operator_routes.py`, test by test

Each test of `reference/ai-utils/tests/test_operator_routes.py` and the Rust
tests that own it. `operator_routes.rs` ports each one under the same name,
asserting what the Python test asserts, on `scheduled::jobs_run` with the
Python test's `fake` provider and recording mailer (macOS and Linux). The
differential tests run the same situations through bash's `ai-scheduled`
and compare everything (`AIU_BASHREF=1`).

| Test | Subject | Rust tests |
|---|---|---|
| `test_routes_offered_only_to_agent_routines_above_read` | the OPERATOR ROUTES item is in the prompt only for an agent routine at `propose`/`act` | `operator_routes::test_routes_offered_only_to_agent_routines_above_read`; also `scheduled_monitor_diff::monitor_prompt_matches_bash` |
| `test_routes_are_opt_in_per_routine` | no `## Routes`: no route offered, blocks refused with a log line | `operator_routes::test_routes_are_opt_in_per_routine`; also `scheduled_routes_diff::routes_match_bash` |
| `test_single_route_grants_only_itself` | `## Routes: brief` offers and delivers the brief route only | `operator_routes::test_single_route_grants_only_itself`; also `scheduled_routes_diff::routes_match_bash` |
| `test_routes_header_not_fed_back_as_instructions` | `## Routes` is stripped from the job body in the prompt | `operator_routes::test_routes_header_not_fed_back_as_instructions`; also `scheduled_monitor_diff::monitor_prompt_matches_bash` |
| `test_message_route_withdrawn_when_unconfigured` | no `agent_mail_to`: the message route is not offered | `operator_routes::test_message_route_withdrawn_when_unconfigured`; also `scheduled_agent_diff::agent_texts_match_bash` |
| `test_messages_and_brief_delivered` | one mail (subject, reply-to, recipient, body), one brief, the memory line, the stamp | `operator_routes::test_messages_and_brief_delivered`; also `scheduled_monitor_diff::monitor_matches_bash` (case `routes delivered`) |
| `test_brief_name_cannot_escape_briefs` | a hostile brief slug lands directly in `briefs/` | `operator_routes::test_brief_name_cannot_escape_briefs`; also `scheduled_routes_diff::routes_match_bash`, `scheduled_routes::brief_names_reduced` |
| `test_existing_brief_never_overwritten` | an existing brief (in `briefs/` or `briefs/done/`) is refused | `operator_routes::test_existing_brief_never_overwritten`; also `scheduled_routes_diff::routes_match_bash` |
| `test_caps_are_enforced` | `agent_messages_max`, `agent_briefs_max` | `operator_routes::test_caps_are_enforced`; also `scheduled_routes_diff::routes_match_bash` |
| `test_failed_send_makes_run_inconclusive` | a failed send: no snapshot, no memory, no stamp, no brief | `operator_routes::test_failed_send_makes_run_inconclusive`; also `scheduled_monitor_diff::monitor_matches_bash` (cases `send fails`, `second send fails`), `scheduled_monitor::failed_send_stamps_nothing` |
| `test_read_permission_refuses_routes` | a `read` routine's blocks are refused | `operator_routes::test_read_permission_refuses_routes`; also `scheduled_routes_diff::routes_match_bash` |
| `test_plain_job_output_is_never_scanned` | a plain job's `===MESSAGE===`/`===BRIEF===` are ignored | `operator_routes::test_plain_job_output_is_never_scanned`; also `scheduled_monitor_diff::monitor_matches_bash` (case `plain job not scanned`) |
| `test_unconfigured_mail_refuses_message_but_writes_brief` | no `agent_mail_to`: the message is refused, the brief written | `operator_routes::test_unconfigured_mail_refuses_message_but_writes_brief`; also `scheduled_monitor_diff::monitor_matches_bash` (case `routes unconfigured mail`) |

## `CLAUDE.md`: the recurring-job engine and the agent layer

The numbered items of the bash repo's `CLAUDE.md` sections "The
recurring-job engine (`ai-scheduled`)" and "The agent layer", and the Rust
tests that pin each one.

| Item | Rule | Rust tests |
|---|---|---|
| engine 1 | `is_due`'s three statuses; a not-due job never stops the sweep | `job::is_due_thresholds`, `job::invalid_checked_before_state`, `job_diff::is_due_matches_bash`, `scheduled_diff::sweep_matches_bash` |
| engine 2 | a run that did not happen stamps nothing (auth, 124, empty, cooldown, failed send, dry run) | `scheduled_monitor_diff::monitor_matches_bash`, `scheduled_planner_diff::planner_matches_bash`, `scheduled_monitor::failed_send_stamps_nothing`, `scheduled_monitor::memory_only_on_conclusive_run`, `g0_scheduled::g0_auth_pauses_one_runner` |
| engine 3 | the cooldown is per runner; `template` ignores it | `scheduled_monitor_diff::monitor_matches_bash` (case `two runners one paused`), `scheduled_monitor::cooldown_window_on_injected_clock`, `scheduled_monitor::cooldown_untouched_by_good_call`, `g0_scheduled::g0_auth_pauses_one_runner` |
| engine 4 | each agentic job loads its own runner's provider (bash: a subshell per job) | `scheduled_monitor_diff::monitor_matches_bash` (case `two runners one paused`: each call's provider is compared), `g0_scheduled::g0_auth_pauses_one_runner` |
| engine 5 | `## Automation: auto` is the only write into `inbox/` | `scheduled::automation_auto_goes_to_inbox`, `scheduled::scheduled_module_names_inbox_only_in_template`, `g0_scheduled::g0_template_automation_auto`; `inbox/` absent in every `support::sched::compare` |
| engine 6 | `field_from_task` reads both header forms; the task readers are untouched | `job_diff::job_readers_match_bash`, `job::runner_from_job_inline_and_default`, `scheduled::job_body_strips_header_run_only` |
| engine 7 | `ai_preamble_extra` is not appended | `scheduled_monitor_diff::monitor_prompt_matches_bash`, `scheduled_planner_diff::planner_prompt_matches_bash` (the stub provider's extra text never appears) |
| engine 8 | the snapshot refreshes on every conclusive run | `scheduled_monitor_diff::monitor_matches_bash`, `g0_scheduled::g0_monitor_silence_then_signal` |
| engine 9 | a job needs `.md`; a stray file with `## Kind`/`## Schedule` is warned about | `scheduled_diff::sweep_matches_bash`, `scheduled_monitor_diff::monitor_matches_bash` (case `odd files`) |
| agent 1 | every agent-layer behaviour is gated on `## Agent`; a plain job's prompt is byte-identical | `scheduled_agent::plain_job_gets_no_bytes`, `scheduled_monitor_diff::monitor_prompt_matches_bash`, `operator_routes::test_plain_job_output_is_never_scanned` |
| agent 2 | an unrecognised `## Permission` is a hard skip; `propose` only when absent | `job::permission_absent_is_propose`, `job::permission_unknown_is_error`, `job_diff::job_readers_match_bash`, `scheduled_diff::sweep_matches_bash` |
| agent 3 | `read` enforced in code (no stub template, the planner skipped before the call) | `scheduled_monitor::read_monitor_never_sees_stub_template`, `scheduled_planner::read_planner_skips_before_call`, `scheduled_planner_diff::planner_matches_bash` |
| agent 4 | the memory ledger: conclusive runs only, tail-fed, trimmed, junk or zero gives 40 | `scheduled_agent::memory_trimmed_to_bound`, `scheduled_agent::memory_lines_zero_or_junk_is_40`, `scheduled_agent_diff::memory_ledger_matches_bash`, `scheduled_monitor::memory_only_on_conclusive_run`, `interop_scheduled::interop_engines_share_state` |
| agent 5 | `ai-agent` writes nothing | `agents::views_write_nothing`, `agents_diff::agents_match_bash` |
| agent 6 | the agents root is resolved, an explicit one has no fallback; the engine never reads it | `agents::explicit_root_has_no_fallback`, `agents::contract_example_validates`, `agents_diff::agents_match_bash` |
| agent 7 | operator routes: opt-in, engine-delivered, fixed recipient, before the snapshot | the `test_operator_routes.py` table above, `scheduled_routes_diff::routes_match_bash`, `g0_scheduled::g0_routine_brief_to_review` |

Beyond the bash suite, `ai-scheduled` and `ai-agent` are covered by the
differential tests of the sweep (`scheduled_diff`), the agent texts and
ledger (`scheduled_agent_diff`), the routes (`scheduled_routes_diff`), each
kind (`scheduled_monitor_diff`, `scheduled_planner_diff`: prompts, files,
mails, journal) and the views (`agents_diff`); by the G0 scenarios in
`g0_scheduled`; and by the interop tests in `interop_scheduled` (Linux,
`AIU_BASHREF=1`).

## Corrections to the starting tags

- `test_history.sh` is **mixed**, not black-box: its alias-table case sources
  `lib.sh` and extracts a function from `ai-history`.
- `test_codex.py` and `test_agents_view.sh` are mixed as expected;
  `test_codex.py` runs `ai-eval` for its evaluator case.

All other starting tags held.
