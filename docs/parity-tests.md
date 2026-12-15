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
| `test_task_picker.py` | black-box | `ai-task` picker, claim, cooldowns, preconditions, dry run | 1b-1; 1c-2: green against the shims on Linux (`shims/ai-task`, a parity gate in `tests/parity/gates.txt`) |
| `test_dependency_locations.py` | white-box | sources `lib.sh`, calls `blocked_inbox_tasks` | 1b-1 |
| `test_propose_launch.sh` | black-box | `ai-task` launching a detached `ai-propose` after grading | 1c (black-box against the shims; its `9>&-` property is the close-on-exec guarantee of the production `ProposalLauncher`, pinned by a 1c test); 1c-2: green against the shims on Linux (`shims/ai-task`, `shims/ai-eval`, a parity gate) |
| `test_propose.sh` | black-box | `ai-propose` | 1b-6 (done; per-group owners below); the file itself runs against the shims in 1c |
| `test_codex.py` | mixed | white-box: codex provider functions through `lib.sh`; black-box: `ai-eval` | 1b-7 (done; per-method owners below), on the compiled `codex`; 1c-2: green against the shims on Linux (its `ai-eval` half through `shims/ai-eval`; a parity gate) |
| `test_claude_auth.sh` | white-box | sources `providers/claude.sh`, calls `ai_is_auth_failure` | 1b-7 (done): its four checks on the compiled `claude`, `providers::test_claude_auth_ported`; the auth corpus against `claude.sh` in `provider_claude_diff`. The file stays bash-only, as the roadmap says: it sources `providers/claude.sh`, which no shim replaces, so it runs on the bash provider in the parity tree and is not a parity gate |
| `test_worktree.sh` | white-box | sources `lib.sh`, worktree helpers | 1b-3 (done; per-case owners below) |
| `test_brief_criteria.py` | mixed | white-box: cuts `brief_criteria_issues` from `ai-brief`; black-box: `ai-brief --run` | 1b-4 (done; per-test owners below); runs on pure bash in 1c-3 (U1, `bash-only.txt`); its black-box case is re-created by `shim_run_rejects_draft_like_brief_criteria` |
| `test_criteria_lint.sh` | white-box | cuts `lint_task_criteria` from `ai-brief` | 1b-4 (done; per-block owners below); runs on pure bash in 1c-3 (U1, `bash-only.txt`) |
| `test_operator_routes.py` | black-box | `ai-scheduled --force`, operator routes | 1b-5 (done; per-test owners below); a gate since 1c-3, runs against the shims |
| `test_agents_view.sh` | mixed | white-box: sources `lib.sh` for `schedule_period_sec`, `agent_memory_summary`; black-box: `dtask` AGENTS section | `schedule_period_sec`: done in 1a (`job_diff::schedule_period_matches_bash`); 1c (`agent_memory_summary` and the `dtask` output, with `ai status`) |
| `test_review_views.sh` | black-box | `dtask` rows and SUGGESTIONS | 1c (`ai status`) |
| `test_ask.sh` | black-box | `ai-ask` | 1b-6 (done; per-group owners below); the vendor-provider path 1b-7 (done: `ask_diff::ask_vendor_codex_matches_bash`); 1c-1: green against the shim (`shims/ai-ask`, `tests/parity/run`) on Linux, as root and as nobody (`scripts/test-linux`). On macOS (`scripts/parity`) it fails, as before the port: the bash tests and `lib.sh` need GNU tools (`date -d`, `find -printf`, GNU `sed`), and a pure-bash copy fails on the same GNU-tool grounds as the shim tree. `scripts/parity` puts the Homebrew GNU tool directories that exist first on `PATH`; Linux is the binding parity gate |
| `test_history.sh` | mixed | black-box: `ai-history`; one white-box case sources `lib.sh` and cuts `_canon` from `ai-history` to compare it with `canonical_project` | 1b-6 (done; per-group owners below); the vendor-provider path 1b-7 (done: `history_diff::history_vendor_codex_matches_bash`); the file itself runs against the shims in 1c |
| `fixtures/` | data | the five provider captures (`claude-result.json`, `grok-result.json`, `grok-result-nocost.json`, `auth-401.txt`, `third-party-401-result.json`) | 1b-7 (done): parsed by the compiled providers on macOS (`provider_claude::claude_fixtures_parse_identically`, `provider_grok_codex::grok_fixtures_parse_identically`; the real-looking `third-party-401-result.json` text pinned as length and sha256), and byte-compared against the bash provider files in every corpus differential on Linux (`provider_claude_diff::claude_matches_bash`, `provider_grok_codex_diff::grok_matches_bash`, `codex_matches_bash`) |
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

## `test_propose.sh`, group by group

Each `# ──` group of `reference/ai-utils/tests/test_propose.sh` and the Rust
tests that own it, in `crates/core/tests/`. `propose.rs` ports each group on
`propose::run` (macOS and Linux); the script's own stub provider is
reproduced on `tests/fixtures/providers/script.sh`, so no vendor path is
left over. The `_diff` files run the same situations through bash's
`ai-propose` (and the Python engine cut from it) on twin trees
(`AIU_BASHREF=1`); `interop_propose` applies each engine's proposal with
the other.

| Group | Subject | Rust tests |
|---|---|---|
| draft | 3 edits kept, 3 rejected (duplicate old text, other brief, evaluator history); the `../../etc` edit reduced to its basename; drafting edits no task | `propose::draft_keeps_three_rejects_three`, `propose_engine::check_refusals`, `propose_engine::parse_reads_blocks`, `propose_diff::propose_matches_bash`, `propose_diff::duplicate_basenames_match_bash`, `propose_engine_diff::engine_matches_python` |
| apply | task and sibling edited, history and the other brief's task untouched, JSON removed, `_Applied` line | `propose::apply_edits_task_and_sibling_only`, `propose_diff::propose_matches_bash`, `interop_propose::bash_draft_rust_apply`, `interop_propose::rust_draft_bash_apply`, `g0_propose::review_to_done_through_a_proposal` |
| apply refuses stale edits, all or nothing | a redraft after apply keeps nothing; a hand edit between draft and apply refuses and changes no byte | `propose::apply_refuses_stale_all_or_nothing`, `propose::apply_refuses_changed_files`, `propose_engine::apply_all_or_nothing`, `propose_diff::apply_refuses_changed_files_like_bash`, the stale legs of `interop_propose::*` |
| failures write nothing and pause nothing | empty answer, auth failure, 124: exit 1, no proposal, no cooldown marker | `propose::failures_write_nothing_pause_nothing`, `propose_diff::failures_match_bash`, `propose_diff::timeout_and_model_match_bash`, `propose_diff::invalid_octal_timeout_matches_bash` |
| orphan proposals are cleared | an orphan pair removed; a no-edit answer says `(none)` and leaves no JSON | `propose::orphans_cleared_and_none_proposal`, `propose_diff::orphans_match_bash`, `propose_engine::build_writes_no_json_when_nothing_is_kept` |
| slug resolution | an unknown slug; a path cannot reach outside `review/` | `propose::slug_resolution_refuses`, `propose_diff::failures_match_bash` (no task, ambiguous), `propose_diff::glob_slugs_match_bash` |

`-h`, an unknown option and the missing-argument usage are the
`review:propose` command's (1c). Beyond the bash file: `propose::lock_busy_refuses`,
`propose::usage_and_instructions_derive_from_reference`,
`propose_diff::siblings_and_report_match_bash`, `caps_match_bash`,
`nul_and_byte_briefs_match_bash`, `propose_nonroot_matches_bash` (non-root
pass of `scripts/test-linux`), and the difflib and JSON ports
(`propose_engine::difflib_matches_python`, `pyjson_matches_python`,
`propose_engine_diff::difflib_bulk_matches_python`).

## `test_codex.py`, method by method

Each method of `reference/ai-utils/tests/test_codex.py` and the Rust tests
that own it, on the compiled `codex` (`crates/core/tests/provider_grok_codex.rs`,
macOS and Linux; the fake CLI is `tests/support/fakecli.rs`). The function
outputs are also compared with `providers/codex.sh` over a corpus in
`provider_grok_codex_diff` (`AIU_BASHREF=1`).

| Method | Rust tests |
|---|---|
| `test_final_message_and_usage` | `codex_final_message_and_usage` |
| `test_incomplete_failed_and_malformed_are_empty` | `codex_incomplete_failed_and_malformed_are_empty` |
| `test_new_turn_does_not_reuse_old_answer` | `codex_new_turn_does_not_reuse_old_answer` |
| `test_auth_errors_only_not_agent_or_tool_output` | `codex_auth_errors_only_not_agent_or_tool_output`, `codex_auth_pattern_is_verbatim`, `codex_auth_scans_after_command_substitution` |
| `test_invocation_quoting_streams_status_and_shell_options` | `codex_invocation_quoting_streams_status`, `codex_timeout_is_124` (the shell-option checks have no Rust counterpart: nothing is sourced) |
| `test_missing_usage_and_model_passthrough` | `codex_missing_usage_and_model_passthrough` |
| `test_evaluator_accepts_provider_result_and_defers_auth` | `codex_evaluator_accepts_provider_result_and_defers_auth` (`eval::evaluate` with `--runner codex`, resolved compiled-first) |
| `test_project_instruction_resolution` | `codex_project_instruction_resolution` (checked on the grading prompt the fake reads, which embeds `project_instructions`) |

## `test_ask.sh`, group by group

Each group of `reference/ai-utils/tests/test_ask.sh` and the Rust tests that
own it. The bash file answers through a fake vendor CLI behind the real
vendor provider; `ask.rs` ports each group on `ask::run` with the stub
provider (`script.sh`: auth failure via its `stderr=` line), and
`ask_diff` runs bash's `ai-ask` against Rust on the same stub
(`AIU_BASHREF=1`). The vendor-provider path (the fake CLI, its JSONL
events, its auth wording) is `ask_diff::ask_vendor_codex_matches_bash`
(1b-7): the file's own setup, `providers/codex.sh` for bash and the
compiled `codex` for Rust, one fake `codex` binary for both (an answer,
`FAKE_EMPTY` with `Please run codex login`, a cooldown marker). `-h`, an
unknown option, `--` and the terminal checks (`[ -t 0 ]` before reading the
question from stdin, `[ -t 2 ]` for the `asking …` line) are the
`agent:ask` command's (1c); `core` receives them as `stdin: Option<reader>`
and `stderr_tty`.

| Group | Subject | Rust tests |
|---|---|---|
| listing | one line per agent (routines, published, domain); no call | `ask::listing_counts_routines`, `ask_diff::listing_matches_bash` |
| refusals | unknown agent, a path as agent name, no question: exit 2, no call | `ask::refusals_exit_2_no_call`, `ask_diff::refusals_match_bash` |
| `--context` | charter, published copy over the draft, never-published routine, ledger line, report, capped snapshot; no call | `ask::context_shows_published_copy`, `ask_diff::context_matches_bash`, `ask_diff::errexit_routine_matches_bash` |
| a question, by argument and by stdin | one call, the answer printed, question, context and grounding rule in the prompt | `ask::question_by_argument_and_stdin`, `ask::stdin_read_only_where_bash_reads_it`, `ask::usage_and_prompt_derive_from_reference`, `ask_diff::questions_match_bash`, `ask_diff::tty_line_matches_bash` |
| failures | auth failure and empty answer exit 1, no cooldown marker, nothing written | `ask::failures_exit_1_write_nothing`, `ask_diff::call_failures_match_bash`, `ask_diff::ask_nonroot_matches_bash` (non-root pass), `ask_diff::ask_vendor_codex_matches_bash` (vendor path) |
| cooldown | a runner in cooldown is not called | `ask::cooldown_runner_not_called`, `ask_diff::call_failures_match_bash`, `ask_diff::ask_vendor_codex_matches_bash` (vendor path) |

## `test_history.sh`, group by group

Each group of `reference/ai-utils/tests/test_history.sh` and the Rust tests
that own it. As for `test_ask.sh`, the bash file's paragraph comes from a
fake vendor CLI: `history.rs` ports each group with the stub provider and
`history_diff` compares bash's `ai-history` against Rust on it
(`AIU_BASHREF=1`, bash under `LC_ALL=C`); the vendor-provider path is
`history_diff::history_vendor_codex_matches_bash` (1b-7), set up as for
`test_ask.sh` (an answer, a refresh hitting `Please run codex login`, a
cooldown marker). `-h`, an unknown option (`--bogus`), the colour palette
(`NO_COLOR`, `[ -t 1 ]`, `tput`) and `[ -t 2 ]` are the `project:history`
command's (1c); `core` receives a `Palette` and `stderr_tty`.

| Group | Subject | Rust tests |
|---|---|---|
| every project | most recently active first, last done and open counts, `never` | `history::listing_orders_by_last_done`, `history_diff::history_facts_match_bash` |
| one project | NOW counts, review and suggestion lists, commit subject or first sentence, failed attempts left out, brief progress, `-n`, an alias argument, a brief's own base branch as merge target | `history::project_view_counts_and_lists`, `history::alias_and_brief_rules`, `history::worktree_brief_base_is_merge_target`, `history_diff::history_facts_match_bash` |
| refusals | unknown project, `-n 0` (`--bogus`: 1c) | `history::refusals`, `history_diff::history_facts_match_bash` |
| the alias table agrees with `canonical_project` | `_canon` against `canonical_project` over the file's tokens | `history::canon_agrees_with_canonical_project` |
| read-only without the paragraph | `--facts` and the listing write nothing and call nothing | `history::facts_write_nothing_no_call`, every `history_diff` comparison (tree snapshot), `history_diff::history_worktree_reads_take_no_lock` |
| WHERE THINGS STAND | first view calls once and caches; unchanged reuses; `--refresh` calls; a new task rewrites; a failed refresh keeps the cache, marked STALE; auth failure writes no marker; a runner in cooldown is not called; no cache and no answer says so (exit 0) | `history::first_view_calls_once_and_caches`, `unchanged_project_reuses_cache`, `refresh_calls_again`, `new_task_rewrites`, `failed_refresh_keeps_cache_marked_stale`, `auth_failure_no_cooldown_marker`, `cooldown_runner_not_called`, `no_cache_no_answer_says_so`, `fingerprint_matches_sha256sum`, `prompt_derives_from_reference`; `history_diff::history_stand_matches_bash`, `history_diff::cache_shared_with_bash`, `history_diff::history_nonroot_cache` (non-root pass), `history_diff::history_vendor_codex_matches_bash` (vendor path) |
| empty tree | prints nothing, exit 0 | `history::empty_tree_prints_nothing`, `history_diff::history_facts_match_bash` (case `empty tree`) |

## `CLAUDE.md`: views for the human and fix proposals

The numbered items of the bash repo's `CLAUDE.md` sections "Views for the
human" (items 1–4; items 5 and 6 are `dtask`'s, 1c) and "Fix proposals
(`ai-propose`)", and the Rust tests that pin each one.

| Item | Rule | Rust tests |
|---|---|---|
| views 1 | `.history/` written only by `ai-history`; the fingerprint leaves suggestions out | `history::first_view_calls_once_and_caches`, `history::fingerprint_matches_sha256sum`, `history_diff::history_stand_matches_bash`, `history_diff::cache_shared_with_bash` |
| views 2 | no cooldown marker from `ai-history` or `ai-ask`; a runner in cooldown is skipped; the call runs in an empty directory with separate captures | `history::auth_failure_no_cooldown_marker`, `history::cooldown_runner_not_called`, `ask::failures_exit_1_write_nothing`, `ask::cooldown_runner_not_called`, `ask_diff::call_failures_match_bash` and `history_diff::history_stand_matches_bash` (the working directory's listing at call time is compared) |
| views 3 | only `done/*.task.md` counts as finished; a branch's base is its brief's | `history::project_view_counts_and_lists`, `history::worktree_brief_base_is_merge_target`, `history_diff::history_facts_match_bash` |
| views 4 | `ai-ask` writes nothing, shows the published copy, caps each part, refuses names outside `[a-z0-9-]` | `ask::failures_exit_1_write_nothing`, `ask::context_shows_published_copy`, `ask::refusals_exit_2_no_call`, `ask_diff::context_matches_bash`, `ask_diff::refusals_match_bash` |
| propose 1 | nothing applied automatically, nothing unblocked | `propose::draft_keeps_three_rejects_three` (a draft writes only the two proposal files), `g0_propose::review_to_done_through_a_proposal` (apply and unblock are two separate steps) |
| propose 2 | edits checked in code; basenames looked up in the allowed set; `--apply` re-checks, all or nothing | `propose_engine::check_refusals`, `propose_engine::build_duplicate_basename_later_wins`, `propose_engine_diff::engine_matches_python`, `propose_diff::duplicate_basenames_match_bash`, `propose::apply_refuses_changed_files`, `interop_propose::*` |
| propose 3 | launched detached with fds 7, 8 and 9 closed | 1c: the production `ProposalLauncher` and `test_propose_launch.sh` against the shims; `run_outcome_diff::slow_detached_proposal_is_waited_for` (1b-2) |
| propose 4 | only UNSATISFIABLE and retries spent launch it | `run_outcome_diff::fail_with_retries_spent_to_review_and_launches_proposal`, `unsatisfiable_to_review_no_retry_change_launches_proposal`, `proposals_off_launches_nothing` (1b-2) |
| propose 5 | proposal files carry no `.md`; orphans cleared on the next draft | `propose::orphans_cleared_and_none_proposal`, `propose_diff::orphans_match_bash` |

## Corrections to the starting tags

- `test_history.sh` is **mixed**, not black-box: its alias-table case sources
  `lib.sh` and extracts a function from `ai-history`.
- `test_codex.py` and `test_agents_view.sh` are mixed as expected;
  `test_codex.py` runs `ai-eval` for its evaluator case.

All other starting tags held.
