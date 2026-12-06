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
| `test_worktree.sh` | white-box | sources `lib.sh`, worktree helpers | 1b-3 |
| `test_brief_criteria.py` | mixed | white-box: cuts `brief_criteria_issues` from `ai-brief`; black-box: `ai-brief --run` | 1b-4 |
| `test_criteria_lint.sh` | white-box | cuts `lint_task_criteria` from `ai-brief` | 1b-4 |
| `test_operator_routes.py` | black-box | `ai-scheduled --force`, operator routes | 1b-5 |
| `test_agents_view.sh` | mixed | white-box: sources `lib.sh` for `schedule_period_sec`, `agent_memory_summary`; black-box: `dtask` AGENTS section | 1b-5 (helpers), 1c (`dtask` output) |
| `test_review_views.sh` | black-box | `dtask` rows and SUGGESTIONS | 1c (`ai status`) |
| `test_ask.sh` | black-box | `ai-ask` | 1b-6 |
| `test_history.sh` | mixed | black-box: `ai-history`; one white-box case sources `lib.sh` and cuts `_canon` from `ai-history` to compare it with `canonical_project` | 1b-6 |
| `test_dashboard.py` | black-box | `dashboard_view.py`, the curses viewer `dtask -w` execs | 1c (`ai status --watch`) |

## Corrections to the starting tags

- `test_history.sh` is **mixed**, not black-box: its alias-table case sources
  `lib.sh` and extracts a function from `ai-history`.
- `test_codex.py` and `test_agents_view.sh` are mixed as expected;
  `test_codex.py` runs `ai-eval` for its evaluator case.

All other starting tags held.
