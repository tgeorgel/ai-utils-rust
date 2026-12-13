# Phase 1c-2 — Queue and run: `ai-task` and `ai-eval` against their shims Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port the pipeline's engine to the `ai` binary.
- `ai-task` (launcher, `--run`, `--unblock`, `--prune-worktrees`, `--dry-run`) and `ai-eval` become `legacy:ai-task` and `legacy:ai-eval` behind one-line shims.
- The new commands are `task:sweep`, `task:exec`, `task:unblock`, `task:prune-worktrees` and `task:eval`.
- The production `Spawner`, `ProposalLauncher`, grader and SIGHUP/SIGTERM handler are added.

The exit gate: `test_task_picker.py`, `test_propose_launch.sh` and `test_codex.py` pass against the shims on Linux, as root and as `nobody`, and the other 12 bash files stay green on the mixed tree.

**Architecture:**

| File | What it holds |
|---|---|
| `crates/core/src/run/grader.rs` | the `Grader` trait the run grades through; `InProcess` (today's `evaluate` call); `EvalCode::from_status` (bash's exit-status table) |
| `crates/core/src/sweep/mod.rs` | `Spawner::announce`, a default method holding bash's three "started" lines, so a spawner that is not tmux can say something else |
| `app/src/legacy/env.rs` | gains the lookups bash does by path: `self_bin`, `eval_bin`, `propose_bin`, and `tasks_dir_as_typed` |
| `app/src/run/` | production impls: `TmuxSpawner`, `SetsidSpawner`, `ExecGrader`, `ExecProposalLauncher`, `NoProposals`, `signals.rs` |
| `app/src/console/task.rs` | `legacy:ai-task` (bash's argument loop, by hand) and the `task:*` clap commands |
| `app/src/console/eval.rs` | `legacy:ai-eval` and `task:eval` |
| `shims/ai-task`, `shims/ai-eval` | the 1c-1 shim line |

**Tech Stack:** Rust 1.99; `laravel-rust` 0.3 (console only); `ai-core`; `rustix` (process groups, signals; already a core dependency), `signal-hook` only if `rustix` cannot install a handler (record the choice). The bash tests need `tmux` absent or stubbed (they stub it), `python3`, GNU tools, git ≥ 2.48 and `LC_ALL=C.UTF-8` on Linux.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md`:
- §5.1: the command table (`task:sweep`, `task:exec FILE` internal, `task:unblock`, `task:eval` exit 0–5), the shim line, and `legacy:*` taking raw args;
- §5.2: a run is a detached `setsid` child (`ai task:exec`), `task:sweep` is the only claimer, the bash lock files, and "tmux is not a dependency of the new binary";
- §7: the bash tests run against the shims.

Bash reference: `reference/ai-utils/`:
- `ai-task`: the argument loop l.38–95, `launch_proposal` l.135–150, run mode l.518 onwards, the grader call l.1003–1024, the launcher l.1274–1691, and the tmux line l.1676–1678;
- `ai-eval`: the argument loop l.70–135;
- the three test files.

**Roadmap context:** 1c is five slices; this is 1c-2. Its carried-forward items are in the roadmap under 1b-1, 1b-2, 1b-3, 1b-7 and 1c-1; those this plan takes are listed under "Carried items taken" below.

## Decisions the user made (2026-12-13)

- **U1. tmux for the shim.** `legacy:ai-task` launches a run in a detached tmux session with bash's exact line, so `test_task_picker.py` passes unchanged and bash `dtask` still sees the run. `task:sweep` uses the spec's detached `setsid` child. tmux is a dependency of the shim path only.
- **U2. The shim runs `ai-eval`.** In `legacy:ai-task --run`, a run grades by executing the `ai-eval` executable that bash would use: `$HOME/bin/ai-eval`, else `$AI_SCRIPT_DIR/ai-eval`. If neither is executable, the run appends bash's "No evaluator available" line and stands, with status 2. `task:exec` grades in-process. Through the executable, a grader usage limit reads as a plain exit 3, an auth cooldown, as in bash.

## Measured before writing (2026-12-13)

- **`test_task_picker.py`** copies `ai-task` and `lib.sh` into a temp root that also holds `config` and `providers/{alpha,beta}.sh`. A stub `tmux` goes first on `PATH`. It writes its argv, one per line, to `$TMUX_CAPTURE`, and answers `has-session` true only for `$ACTIVE_SESSION`. The tests assert:
  - `ai-beta-first` and `--runner beta` in the captured launch;
  - `runner=beta` in `run/first.state`;
  - the `--dry-run` lines (`would claim: <path>`, `runner: beta`);
  - exit statuses;
  - the precondition files.
- **`test_propose_launch.sh`** copies `ai-task` and `lib.sh` to `$APP`. It adds a stub provider `stub.sh`, a stub `$APP/ai-eval` (exit 5, UNSATISFIABLE), and a stub `$APP/ai-propose` that records its argument and whether `flock -n .locks/demo.lock` succeeds. It then runs `ai-task --run FILE --runner stub` with `HOME` set to an empty directory. Pass condition:
  - the task is in `review/`;
  - the proposal ran within 5 s with the task name;
  - the lock was free;
  - with `review_proposals=0`, there is no proposal.
- **`test_codex.py`'s black-box test** runs `ROOT/ai-eval --runner codex TASK REPORT VERDICT` with a fake CLI on `PATH`. It expects exit 0 with `VERDICT: PASS` written to `VERDICT`, then exit 3 on a 401 event.
- **The core seams exist:**
  - `sweep::sweep(ctx, &SweepArgs, &SweepDeps, out, err) -> SweepOutcome`, with `exit_code(&SweepOutcome)`. `SweepDeps` holds `sessions`, `notifier`, `spawner`, `prune`, `now` and `lock_wait`;
  - `run::run(ctx, &RunArgs, &RunDeps, out, err) -> RunOutcome`, where `RunDeps` holds `notifier`, `proposals`, `now`, `local_time` and `project_lock_wait`;
  - `unblock::unblock(tree, slug, lock_wait, out, err)`;
  - `worktree::prune_command(ctx, out, err) -> u8`;
  - `eval::evaluate(ctx, &EvalArgs, err) -> Evaluation`, plus `eval::USAGE`;
  - `notify::NotifySend` and `picker::TmuxSessions`.
- **The grading call is hard-wired in core:** `run/outcome.rs` calls `evaluate` directly (l.63). U2 needs a seam there.
- **Bash's signal behaviour** (`run_work::bash_state_file_on_sighup_and_sigterm`): the EXIT trap removes `run/<task>.state`, the task stays in `run/`, nothing is logged, and the process dies by the signal. A signal to the pid alone leaves the agent child running (orphaned).

## Global Constraints

- **Never touch the live setup:** `~/tasks`, the crontab and the `~/bin` symlinks. Every test and manual run sets `HOME` and `TASKS_DIR` to scratch directories. No test may start a real tmux server: tests put a stub `tmux` first on `PATH`.
- **The repo is public:** no private data. Synthetic fixtures only.
- **`reference/ai-utils/` is a read-only submodule.**
- **`core` reads no environment variables and never the cwd.** In `app`, only `app/src/legacy/env.rs` reads the process environment. The framework boots on `Env::default()` (1c-1). `app` names no vendor outside tests.
- **The shim line**, exactly as `shims/ai-ask`: `AI_SCRIPT_DIR="$(dirname "$(realpath "$0")")" exec ai legacy:<script> -- "$@"`.
- **The legacy layout** is the shim's directory: config, providers, `ai-eval`, `ai-propose` and `ai-task` itself (bash's `SCRIPT_DIR`). `HOME/bin/ai-task` and `HOME/bin/ai-eval` are looked up first, as bash does.
- **Output is bytes:** `core` writes to locked `stdout()`/`stderr()`. A `legacy:*` command never returns `Err` and never panics on input, and returns `core`'s status verbatim.
- **Locks:** the inbox and project locks are bash's files (`.locks/inbox.lock`, `.locks/<project>.lock`). Rust lock fds are close-on-exec, so no child (agent, grader, proposal, spawned run) inherits one.
- **Tests:** `cargo test --workspace` green on macOS and Linux. `scripts/test-linux` (no arguments) is green, with parity 15/15 as root and as `nobody`. Linux is the binding parity gate; macOS parity is advisory (1c-1).

## Where Laravel Rust comes in

Console only, as in 1c-1: `#[command]` for `legacy:ai-task`, `legacy:ai-eval` and the `task:*` commands, with `u8` statuses. A run is a detached OS process, not a Laravel queue job (spec §5.2), so queues stay unused. The scheduler replacing the cron lines (`task:sweep` every `sweep_interval_min`), HTTP, the DB and Reverb come in phase 2.

## Decisions this plan makes

- **D1. `task:exec`, not `task:run`.** The spec's command table names the internal mode `ai task:exec FILE`. The roadmap row's `task:run` is corrected in Task 7.
- **D2. The grader seam.** `RunDeps` gains `grader: &dyn Grader`:
  - `trait Grader { fn grade(&self, ctx: &Ctx, args: &EvalArgs, err: &mut dyn Write) -> Evaluation; }`;
  - `core::run::InProcess` calls `evaluate`;
  - `EvalCode::from_status(i32) -> EvalCode` maps 0–5, and any other status to `Pass` (bash: "the tail of that chain treats any unrecognised status as a PASS"). It lives in core because it is bash's rule.
- **D3. `Spawner::announce`.**
  - `fn announce(&self, claimed: &Claimed, done_dir: &Path, out: &mut dyn Write)`, a default method printing bash's three lines (`Task '…' started in tmux session '…' (runner: …).` / `Monitor : tmux attach -t …` / `Result  : …/*_<task>.md`). `sweep` calls it in place of its three `writeln!`.
  - Test spawners keep the default, so every sweep differential is unchanged.
  - `SetsidSpawner` overrides it with `Task '<task>' started (pid <pid>, runner: <runner>).` and the same `Result  :` line.
- **D4. The tmux line.** `TmuxSpawner` runs `tmux new-session -d -s <session> bash -lc "TASKS_DIR=<q> <self> --run <q> --runner <q>"`, where:
  - `<q>` leaves a word of safe characters (`[A-Za-z0-9_./:=@%+,-]`, non-empty) bare, as `printf %q` does, and otherwise single-quotes it (`'…'`, with `'` written as `'\''`). So `--runner beta` appears literally, which `test_task_picker.py` asserts. An unsafe word's bytes differ from `printf %q`'s; same effect, a departure.
  - `TASKS_DIR` is the value as typed (`tasks_dir_as_typed`: the `TASKS_DIR` variable verbatim when set, else the resolved tree).
  - `<self>` is `self_bin`: `$HOME/bin/ai-task` if executable, else `$AI_SCRIPT_DIR/ai-task`.
- **D5. The native run.** `SetsidSpawner` starts `<current_exe> task:exec <file> --runner <runner>` with:
  - `setsid` in `pre_exec`;
  - `TASKS_DIR=<tree>` in the child's environment;
  - stdin `/dev/null`, and stdout and stderr appended to `<tree>/cron.log` when it exists, else `/dev/null` (as `launch_proposal`).
  
  No socket, no events file, no `pid=`/`host=` in the state file: those come with takeover (phase 3) and the mixed run (1c-5). `task:sweep`'s `Sessions` is `TmuxSessions` when `tmux` is on `PATH`, else a `NoSessions` that is never live.
- **D6. Proposals.**
  - `ExecProposalLauncher` (legacy) mirrors `launch_proposal`. It runs `$AI_SCRIPT_DIR/ai-propose <task>` only when that file is executable, with:
    - `setsid` and `TASKS_DIR`;
    - the worktree variables when the run is isolated;
    - stdin `/dev/null`, and output appended to `cron.log` when it exists, else `/dev/null`;
    - no inherited lock fd.
  - `task:exec` uses `NoProposals` until `review:propose` exists (1c-4). The 1c-4 plan wires it.
- **D7. The signal handler**, for `legacy:ai-task --run` and `task:exec`, in `app` with no core change. A run spawns children at several sites (the work call, the strategy pass, the suggester, test commands, and in `task:exec` the grader's call), and GNU `timeout`, which wraps the CLI calls, moves itself into its own process group. So the handler kills the run's **descendant tree**, not one group. Mechanism:
  - handler installation by `signal-hook` (its iterator thread), not inside a raw handler;
  - on SIGHUP or SIGTERM, the thread:
    1. removes `run/<task>.state`;
    2. lists every descendant of the `ai` process (Linux: `/proc/*/stat` ppid walk; macOS: `libc::proc_listchildpids`, recursively) and sends each the same signal (`timeout` forwards it to its own group);
    3. restores the default disposition and raises the signal on itself, so the status is 128+n.
  
  The task stays in `run/`, nothing else is written, and the main thread never reaches a requeue path, because the process dies at step 3 before the killed agent's exit is read. This departs from bash, whose pid-only signal orphans the agent. The project lock is released by process death.
- **D9. `ai` must be on the tmux login shell's `PATH`.** The tmux child runs `bash -lc`, so the shims it reaches (`ai-task --run`, then `ai-eval`) find `ai` through the login profile's `PATH`, as bash finds its scripts through `~/bin`. No test can exercise a login profile; `ai doctor` (1c-5) checks it.
- **D8. Bash's `${2:?msg}` refusals** (`--run`, `--runner`, `--unblock` given no value) print `<script path>: line <n>: 2: <msg>` and exit 1. The shim prints `ai-task: 2: <msg>` with status 1: the status is the same, the text differs (a departure). No bash test checks that text.

## Carried items taken (roadmap)

- 1b-1:
  - pass the task argument as typed in `SweepArgs::task_display`;
  - `Invocation::runner` via `resolve_runner`;
  - `TmuxSessions` keeps the bare session name.
- 1b-2:
  - the SIGHUP/SIGTERM handler (D7);
  - the production `ProposalLauncher` (D6: `[ -x ai-propose ]`, detached, no lock fd);
  - the `ai-eval` shim owns flag parsing and maps `EvalCode::code()`;
  - the `Spawner` sets `TASKS_DIR` on the command line.
- 1b-3:
  - the `ProposalLauncher` passes the worktree variables;
  - `task:prune-worktrees` and `--prune-worktrees` call `worktree::prune_command`;
  - the production sweep passes `worktree::prune_isolated_worktrees` as `SweepDeps::prune`.
- 1b-7: the console commands set `Ctx::cli_path` (1c-1 `LegacyEnv::ctx` does) and `local_time` from the system zone.
- 1c-1: the tmux question (U1).

- 1c-1 deferred minors:
  - `NativeEnv` moves out of `legacy/` into `app/src/env/native.rs` and shares `LegacyEnv`'s `HOME` and `Ctx` code (Task 5);
  - the `test_claude_auth.sh` row of `docs/parity-tests.md` (Task 6);
  - the harness clears `AI_*` variables other than the ones it sets, plus `NO_COLOR`, before each file (Task 6), because `legacy:ai-eval` now reads `AI_RUNNER` and `AI_WORKTREE`;
  - the harness kills each test file's process group after it ends or times out (Task 6);
  - the `gates.txt` last line (Task 6).

Left for later, with the roadmap noting each:
- the `Notifier` getting the worktree variables, and the four "paused by a usage limit" messages (1c-5);
- `load_provider`'s `None` branch;
- `eval`'s detached feeder thread.

## Review Focus

1. **A signal during a run.** SIGTERM to the `ai` pid alone, or to its group, while the agent runs. Expected: `run/<task>.state` gone, task still in `run/`, no `DONE.md` line, no agent process left, status 128+n. Pinned by Task 3's `guard_removes_state_and_dies_by_signal` and Task 4's `run_signal_kills_agent`.
2. **A grader executable that exits outside 0–5, or is not executable.** Expected: an unknown status reads as PASS (bash), and a missing grader gives the "No evaluator available" line and status 2. Pinned by Task 2's `exec_grader_status_table` and `exec_grader_missing`.
3. **A proposal child holding the project lock.** Expected: never; `ai-propose` sees `.locks/<project>.lock` free. Pinned by Task 2's `proposal_does_not_inherit_lock` and by `test_propose_launch.sh`.
4. **`TASKS_DIR` with spaces or a quote, through the tmux line.** Expected: the child `--run` sees the same tree. Pinned by Task 2's `tmux_line_round_trips_through_bash`, which runs the captured line through `bash -lc` with a fake `ai-task` that prints its argv and `TASKS_DIR`.
5. **An agent behind GNU `timeout`.** A provider whose `ai_run` is `timeout 30 sleep 20`. Expected: a signal to the run leaves no `sleep`. Pinned by Task 4's `run_signal_kills_timeout_child`.
6. **A launcher run with no `AI_SCRIPT_DIR`, or a native sweep with no `tmux`.** Expected: the D5 message of 1c-1 (exit 1); for the native sweep, no session check and no crash. Pinned by Task 4's `legacy_task_requires_script_dir` and Task 5's `native_sweep_without_tmux`.

---

### Task 1: Core seams — `Grader`, `EvalCode::from_status`, `Spawner::announce`

**Files:**
- Create: `crates/core/src/run/grader.rs`
- Modify:
  - `crates/core/src/run/mod.rs` (`RunDeps.grader`);
  - `crates/core/src/run/outcome.rs:63` (call `deps.grader.grade`);
  - `crates/core/src/eval/mod.rs` (`EvalCode::from_status`);
  - `crates/core/src/sweep/mod.rs:517-534` (`announce`);
  - every test constructing `RunDeps`.
- Test: `crates/core/tests/grader.rs`

**Interfaces:**
- Produces:
  - `pub trait Grader { fn grade(&self, ctx: &Ctx, args: &EvalArgs, err: &mut dyn Write) -> Evaluation; }`;
  - `pub struct InProcess;`;
  - `impl EvalCode { pub fn from_status(status: i32) -> EvalCode }`;
  - `pub trait Spawner { fn spawn(&self, c: &Claimed) -> io::Result<()>; fn announce(&self, c: &Claimed, done_dir: &Path, out: &mut dyn Write) { /* bash's 3 lines */ } }`;
  - `RunDeps { …, pub grader: &'a dyn Grader }`;
  - `Evaluation`'s fields made `pub` constructible (`code`, `report`, `limit`), so `app` can build one.

- [ ] **Step 1: Failing tests** in `crates/core/tests/grader.rs`:
  - `from_status_table`: 0→Pass, 1→Fail, 2→NothingToGrade, 3→Inconclusive, 4→TestTimeout, 5→Unsatisfiable, and 6, 7, 127, −1 → Pass.
  - `run_grades_through_the_injected_grader`: a run with the stub provider and a fake `Grader` returning `Evaluation { code: Unsatisfiable, report: Some("## Unsatisfiable Criteria\n- x\n\nVERDICT: UNSATISFIABLE\n"), limit: None }`. Expect the task in `review/` and the fake `ProposalLauncher` called once with the task name. Repeat with `review_proposals=0`: not called.
  - `announce_default_is_bash`: the default `announce` prints exactly the three bash lines for a `Claimed { session: "ai-beta-first", runner: "beta", task_file: <tree>/run/first.md }`.
- [ ] **Step 2:** `cargo test -p ai-core --test grader` fails (no `Grader`).
- [ ] **Step 3:** Implement. `InProcess::grade` is today's `evaluate` call, unchanged. Existing tests pass `&InProcess`.
- [ ] **Step 4:** `cargo test -p ai-core` green; `scripts/test-linux -p ai-core` green (every run and sweep differential unchanged); clippy, fmt.
- [ ] **Step 5:** Commit `feat(core): grader seam, EvalCode::from_status, Spawner::announce`.

### Task 2: Production impls — spawners, exec grader, proposal launcher, path lookups

**Files:**
- Create: `app/src/run/{mod,spawn,grade,propose}.rs`
- Modify: `app/src/legacy/env.rs`, `app/src/lib.rs`
- Test: `app/tests/run_impls.rs`

**Interfaces:**
- Consumes: Task 1's `Grader`, `Spawner::announce`, `EvalCode::from_status`; `core::run::ProposalLauncher`.
- Produces:
  - in `env.rs`, `impl LegacyEnv`:
    - `pub fn self_bin(&self, script: &str) -> PathBuf` (`$HOME/bin/<script>` if executable, else `script_dir/<script>`);
    - `pub fn eval_bin(&self) -> PathBuf` (same rule, `ai-eval`);
    - `pub fn propose_bin(&self) -> PathBuf` (`script_dir/ai-propose` only, as bash);
    - `pub fn tasks_dir_as_typed(&self) -> OsString`;
  - `pub struct TmuxSpawner { pub self_bin: PathBuf, pub tasks_dir: OsString }`;
  - `pub struct SetsidSpawner { pub exe: PathBuf, pub tree: PathBuf }`;
  - `pub struct NoSessions;`;
  - `pub struct ExecGrader { pub bin: PathBuf }`. It runs `AI_RUNNER=<ai_runner> <bin> --runner <runner_flag> <task> <result> <tmp-output>`, with `args.env` and the worktree variables set. The report is the temp file's content; the code is `from_status`; `limit` is `None`;
  - `pub struct ExecProposalLauncher { pub bin: PathBuf, pub tree: PathBuf, pub worktree_env: Vec<(String, String)> }`;
  - `pub struct NoProposals;`.

- [ ] **Step 1: Failing tests** (each with a scratch `HOME`/`TASKS_DIR`, and a stub `tmux` writing argv to a capture file):
  - `tmux_line_is_bashs`: capture argv. Expect `new-session`, `-d`, `-s`, `ai-beta-first`, `bash`, `-lc`, then one string containing `TASKS_DIR=`, `--run`, the literal `--runner beta`, and the self bin. A second case with runner `a b` expects it quoted.
  - `tmux_line_round_trips_through_bash`: `TASKS_DIR` = a scratch path with a space and a `'`. Run the captured last argument with `bash -lc` and a fake `<self>` script printing `$TASKS_DIR` and `$@`. Expect the exact tree path and `--run <file> --runner beta`.
  - `self_bin_prefers_home_bin`: an executable `$HOME/bin/ai-task` wins over `script_dir/ai-task`; non-executable is skipped.
  - `exec_grader_status_table`: a fake grader script exiting 0…5 and 9, writing `V` to its third argument. Expect codes per `from_status` and the report `V`. Its env has `AI_RUNNER` = the executor.
  - `exec_grader_missing`: no executable. Expect `NothingToGrade` and the result file ending with `_No evaluator available (<bin>); result not graded._\n`.
  - `proposal_does_not_inherit_lock` (Linux only: `flock` and `/proc`): open and lock `.locks/demo.lock` in the test process with `core::locks::lock_exclusive`, then launch a stub `ai-propose` that records `ls -l /proc/self/fd` and `ps -o pgid= -p $$`. Expect no fd naming the lock file, and a process group ≠ the test's (`setsid`).
  - `proposal_skipped_when_not_executable`: a non-executable `ai-propose` is not run (no record file after 1 s).
  - `setsid_spawner_detaches`: `SetsidSpawner` with `exe` = a stub script recording `$TASKS_DIR`, its args and `ps -o pgid= -p $$` (`pgid` exists on macOS and Linux). Expect `task:exec <file> --runner beta`, the tree, and a process group ≠ the test's.
- [ ] **Step 2:** `cargo test -p ai-app --test run_impls` fails.
- [ ] **Step 3:** Implement. Use `std::os::unix::process::CommandExt::pre_exec` with `rustix::process::setsid`. Detached children are not waited for: the launcher and the run exit right after, so init reaps them; record that in a comment. `SetsidSpawner::spawn` stores the child's pid in a `Cell<Option<u32>>` so `announce` can print it.
- [ ] **Step 4:** `cargo test -p ai-app` green; clippy, fmt.
- [ ] **Step 5:** Commit `feat(app): tmux and setsid spawners, exec grader, proposal launcher`.

### Task 3: The SIGHUP/SIGTERM handler

**Files:**
- Create: `app/src/run/signals.rs`
- Modify: `app/Cargo.toml` (`signal-hook`; `libc` on macOS for `proc_listchildpids`)
- Test: `app/tests/run_signals.rs`

**Interfaces:**
- Produces:
  - `pub fn install_run_guard(state_file: PathBuf) -> RunGuard`, implementing D7. Dropping the guard unregisters the handler;
  - `pub fn descendants(pid: u32) -> Vec<u32>`: every live descendant, children first (Linux `/proc`, macOS `proc_listchildpids`).

- [ ] **Step 1: Failing tests**, driven by a test-only example binary `app/examples/run_guard.rs`. It installs the guard on the state file given as its argument, spawns `sh -c 'sleep 30 & timeout 30 sleep 31'`, prints `ready`, and sleeps:
  - `descendants_finds_grandchildren` (macOS and Linux): from the example's pid, expect both `sleep` pids and the `timeout` pid;
  - `guard_removes_state_and_dies_by_signal` (macOS and Linux): for HUP and TERM, to the pid only and to its group. Expect:
    - the status is the signal;
    - the state file is gone;
    - neither `sleep` is alive (checked by pid with `kill(pid, 0)`), **including on a pid-only signal** (the departure: bash orphans the agent);
    - the whole check takes under 5 s.
  
  The end-to-end twins through `shims/ai-task --run` are Task 4's `run_signal_kills_agent` and `run_signal_kills_timeout_child`.
- [ ] **Step 2:** Fails (no guard).
- [ ] **Step 3:** Implement D7 with `signal-hook::iterator::Signals` on a thread. Tasks 4 and 5 wire it into `legacy:ai-task --run` and `task:exec`.
- [ ] **Step 4:** `cargo test -p ai-app` green on macOS; `scripts/test-linux -p ai-app` green; clippy, fmt.
- [ ] **Step 5:** Commit `feat(app): run guard removes the state and kills the agent on SIGHUP/SIGTERM`.

### Task 4: `legacy:ai-task`

**Files:**
- Create: `app/src/console/task.rs`; `shims/ai-task` (mode 0755, `shims/ai-ask`'s text with the script name; the tests run through it)
- Modify: `app/src/console/mod.rs`
- Test: `app/tests/legacy_task.rs`

**Interfaces:**
- Consumes: Tasks 1–3; `core::{sweep, run, unblock, worktree::prune_command}`; `LegacyEnv`; `io::finish`.
- Produces:
  - `pub fn parse_legacy_task(args: &[String]) -> Result<LegacyTask, (u8, String)>`, where `pub struct LegacyTask { pub mode: Mode, pub runner: Option<String>, pub task: Option<String>, pub dry_run: bool }` and `pub enum Mode { Launch, Run, Unblock(String), Prune, Help }`. The `Err` carries status and stderr text;
  - `pub const TASK_USAGE: &str`: bash's `sed -n '3,19p' | sed 's/^# \{0,1\}//'` of `ai-task`, verified by a differential;
  - `#[command("legacy:ai-task")]` with only the raw trailing `args`.

  Wiring per mode:
  - **Launch / dry run:** `sweep`, with:
    - `TmuxSessions`, `NotifySend`, and `TmuxSpawner { self_bin("ai-task"), tasks_dir_as_typed() }`;
    - `prune` = `worktree::prune_isolated_worktrees`, `now` = the wall clock, `lock_wait` = 30 s;
    - `task_display` = the argument as typed;
    - status = `exit_code`.
  - **Run:** install the run guard for `run/<task>.state`, then `run` with:
    - `NotifySend`;
    - `ExecProposalLauncher { propose_bin(), tree, worktree env }`;
    - `ExecGrader { eval_bin() }` (U2);
    - `now`, `local_time`, and `project_lock_wait: None`.
    
    Status: `core::run::exit_code(&RunOutcome)` (exists, `run/mod.rs:162`).
  - **Unblock:** `unblock(tree, slug, 30 s)`, status `core::unblock::exit_code` (`unblock.rs:37`).
  - **Prune:** `prune_command`.
  - **Help:** `TASK_USAGE` to stdout, exit 0.

- [ ] **Step 1: Failing tests:**
  - `legacy_task_args`: a table over `parse_legacy_task`, each row's expected value read from bash's loop:
    - `[]`;
    - `["--dry-run"]`;
    - `["--runner","beta"]` and `["--runner=beta"]`;
    - `["--run","f.md","--runner","b"]` and `["--runner","b","--run","f.md"]`;
    - `["--unblock","s"]` and `["--unblock=s"]`;
    - `["--prune-worktrees"]`;
    - `["-h"]` and `["--help"]`;
    - `["--bogus"]` → `(1, "Unknown option: --bogus\n" + usage)`;
    - `["a.md","b.md"]` → `(1, "Unexpected extra argument: b.md\n")`;
    - `["--run"]` → `(1, "ai-task: 2: --run requires a task file\n")` (D8);
    - `["--runner",""]` → `(1, "ai-task: 2: --runner requires a runner name\n")`, while `["--runner="]` means no runner;
    - `["--unblock="]` → mode `Unblock("")` (core then prints `--unblock requires a task slug.`);
    - `["-x"]` → a task argument `-x` (only `--*` is an option);
    - `["--bogus","-h"]` → the unknown-option refusal, and `["-h","--bogus"]` → help, exit 0 (the loop stops at the first).
  - `legacy_task_usage_matches_bash` (`AIU_BASHREF=1`): `-h` stdout equals bash's.
  - `legacy_task_requires_script_dir`: no `AI_SCRIPT_DIR` gives exit 1 and the 1c-1 D5 message with `legacy:ai-task`.
  - `legacy_task_dry_run_through_shim`: a picker-style app dir (`config` `default_runner=alpha`, `providers/{alpha,beta}.sh` with no-op functions), one inbox task `first` with runner `beta`. `--dry-run` through the shim prints `runner: beta` and exits 0; the task stays.
  - `legacy_task_launch_through_shim`: same tree, stub `tmux`. The launch exits 0; the capture holds `ai-beta-first` and `--runner beta`; `run/first.state` holds `runner=beta`; stdout ends with bash's three lines.
  - `legacy_task_run_twin_of_propose_launch` (Linux: `flock`): the Rust twin of `test_propose_launch.sh`, through `shims/ai-task --run FILE --runner stub` with a stub provider, a stub `$APP/ai-eval` and a stub `$APP/ai-propose` (recording its argument and `flock -n` on the project lock). Cases:
    - `ai-eval` exits 5: the task is in `review/`, the proposal ran with the task name, and the lock was free;
    - `ai-eval` exits 0: the task is in `done/`, no proposal;
    - no `ai-eval` anywhere: the result file ends with the "No evaluator available" line, and the task is in `done/`;
    - `review_proposals=0` with exit 5: no proposal.
  - `run_signal_kills_agent` (Linux, `/proc`): the Rust twin of `run_work::bash_state_file_on_sighup_and_sigterm`, through `shims/ai-task --run <task>` in its own process group, with a stub provider whose `ai_run` touches `started` then runs `sleep 20`. For HUP and TERM, to the pid and to the group, expect:
    - the status is the signal;
    - `run/<task>.state` is gone;
    - the task is still in `run/`;
    - there is no `DONE.md`;
    - no live member of the agent's group remains, **in both cases**;
    - the wait is under 15 s.
  - `run_signal_kills_timeout_child` (Linux): the same with `ai_run() { : > "$stub_dir/started"; timeout 30 sleep 20; }`. Expect no `sleep 20` process alive afterwards (scan `/proc/*/cmdline`).
  - `legacy_task_unblock_and_prune_through_shim`: `--unblock` of a `review/` task moves it to `inbox/` with `## Retries` 0; `--prune-worktrees` on an empty tree prints `No finished worktree to prune.`; both exit 0.
- [ ] **Step 2:** `cargo test -p ai-app --test legacy_task` fails.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p ai-app` green; `scripts/test-linux -p ai-app` green; clippy, fmt.
- [ ] **Step 5:** Commit `feat(app): legacy:ai-task`.

### Task 5: `legacy:ai-eval`, `task:eval` and the native `task:*` commands

**Files:**
- Create: `app/src/console/eval.rs`; `shims/ai-eval` (as `shims/ai-task`)
- Create: `app/src/env/{mod,native}.rs` (`NativeEnv` moves here from `legacy/env.rs`, sharing the `HOME` and `Ctx` helpers; `env/` and `legacy/env.rs` are then the only environment readers, and the constraint grep is widened to match)
- Modify: `app/src/console/task.rs`, `app/src/console/ask.rs` (import path), `app/src/legacy/env.rs`
- Test: `app/tests/legacy_eval.rs`, `app/tests/native_task.rs`

**Interfaces:**
- Consumes: `core::eval::{evaluate, EvalArgs, USAGE, WorktreeInputs}`; Tasks 1–3.
- Produces:
  - `pub fn parse_legacy_eval(args: &[String]) -> Result<LegacyEval, (u8, String)>`, mirroring bash's loop: `--runner`/`--runner=`, `--model`/`--model=`, `-h`, `--` then positionals, an unknown `--*` → 2 with `ai-eval: unknown option: X` + usage, more than 3 positionals → 2, fewer than 2 → usage, 2;
  - `#[command("legacy:ai-eval")]`. It reads `AI_RUNNER`, `AI_WORKTREE`, `AI_MAIN_WORKDIR` and `AI_CONTAINER_PATH` through new `env.rs` accessors, calls `evaluate`, writes the report to `OUTPUT_FILE`, else stdout (as `core::eval`'s module doc says), and exits `code()`;
  - `#[command("task:eval")]` (clap: `task`, `result`, `output?`, `--runner`, `--model`), on `NativeEnv`;
  - `#[command("task:sweep")]` (`--runner`, `--dry-run`, `task?`), with `SetsidSpawner { current_exe, tree }` and `TmuxSessions` when `tmux` is on `PATH`, else `NoSessions`;
  - `#[command("task:exec")]` (`file`, `--runner`), with the run guard, `InProcess`, `NoProposals` and `NotifySend`;
  - `#[command("task:unblock")]` (`slug`);
  - `#[command("task:prune-worktrees")]`.

- [ ] **Step 1: Failing tests:**
  - `legacy_eval_args`: a table from bash's loop, including the three statuses-2 refusals and `--` passing `--x` as a positional.
  - `legacy_eval_matches_bash` (`AIU_BASHREF=1`): over the stub provider, five cases (pass, fail, nothing to grade, missing task file, unknown option). Bash `ai-eval` and the shim give equal status, stdout, stderr and output file.
  - `native_sweep_spawns_task_exec`: a scratch `HOME` with `~/.config/ai-utils/config` (`default_runner=stub`) and `providers/stub.sh` whose `ai_run` writes a report and the grader text `VERDICT: PASS`; one inbox task; `PATH` without `tmux`. `ai task:sweep` exits 0 and the announce line says `started (pid`. Then wait (up to 20 s) for the real detached `task:exec` to finish: the task is in `done/`.
  - `native_sweep_without_tmux`: covered by the case above (no `tmux` on `PATH`, no crash, no session check).
  - `native_exec_grades_in_process`: `ai task:exec <run/task.md> --runner stub` with a stub provider whose `ai_run` returns a report and the grader text `VERDICT: PASS`. Expect the task in `done/`.
  - `native_unblock_and_prune`: as Task 4's, through `task:unblock` and `task:prune-worktrees`.
- [ ] **Step 2:** Fails.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p ai-app` green; `scripts/test-linux -p ai-app` green; clippy, fmt.
- [ ] **Step 5:** Commit `feat(app): legacy:ai-eval and the task:* commands`.

### Task 6: The parity gate

**Files:**
- Modify:
  - `tests/parity/ported.txt` (+ `ai-task`, `ai-eval`);
  - `tests/parity/gates.txt` (+ `test_task_picker.py`, `test_propose_launch.sh`, `test_codex.py`);
  - `tests/parity/run`:
    - read the last line of `gates.txt` even without a trailing newline (`|| [ -n "$gate" ]`);
    - unset every `AI_*` variable and `NO_COLOR` before each file, then set its own;
    - run each file in its own process group and kill that group when the file ends or times out;
  - `docs/parity-tests.md` (the three rows: "1c-2: green against the shims"; the `test_claude_auth.sh` row says bash-only, as the roadmap does).
- Test: the harness itself; `app/tests/shims.rs`.

- [ ] **Step 1:** `shims_are_one_line`, in `app/tests/shims.rs`: every file in `shims/` is executable, and is exactly `#!/bin/sh\n` + the shim line with its own name.
- [ ] **Step 2:** Make the list and harness changes.
- [ ] **Step 3:** Run `scripts/test-linux` (no arguments). Expect cargo green, the non-root lines ok, and parity 15/15 as root and as `nobody`, with the three new gates `ok`. A failing bash test is fixed in `app/` or `core`, never in the test. Record any fix in the report.
- [ ] **Step 4:** Run `scripts/parity` on macOS and record the lines (advisory).
- [ ] **Step 5:** Commit `feat: ai-task and ai-eval on the shim tree; three more bash files gate`.

### Task 7: Roadmap

**Files:** `docs/superpowers/plans/2026-12-05-roadmap.md`

- [ ] **Step 1:** Mark the 1c-2 row done, with the Linux evidence (cargo counts, the non-root lines, parity per user) and the macOS parity lines. Replace `task:run` with `task:exec` (D1).
- [ ] **Step 2:** Add "Phase 1c-2: deliberate departures from bash":
  - D4: the tmux line's quoting;
  - D7: a pid-only signal also kills the agent;
  - D8: the `${2:?}` text;
  - U2: through the executable, a grader usage limit is an auth cooldown, as in bash;
  - D5: native runs announce `started (pid …)` and are not tmux sessions.
- [ ] **Step 3:** Add "Phase 1c-2: carried forward":
  - D5's socket, events file and `pid=`/`host=` (phase 3, 1c-5);
  - D6's native proposals (1c-4);
  - the `Notifier`'s worktree variables;
  - and Laravel's scheduler for `task:sweep` (phase 2).
  
  Also add the Laravel line.
- [ ] **Step 4:** Commit `docs: roadmap 1c-2 done`.
