# Phase 1c-3 — Briefs, jobs and agents: `ai-brief`, `ai-briefs`, `ai-scheduled`, `ai-agent` against their shims Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port four more scripts to the `ai` binary.
- `ai-brief`, `ai-briefs`, `ai-scheduled` and `ai-agent` become `legacy:ai-brief`, `legacy:ai-briefs`, `legacy:ai-scheduled` and `legacy:ai-agent` behind one-line shims.
- The new commands are `brief:decompose`, `jobs:run`, `agent:list`, `agent:show`, `agent:validate` and `agent:publish-plan`.
- The production `BriefSpawner`s are added.

The exit gate:
- `test_operator_routes.py` passes against the shims on Linux, as root and as `nobody`.
- The other 14 bash files stay green. Twelve run on the mixed tree and two run on pure bash (U1).
- No bash test runs the `ai-brief`, `ai-briefs` or `ai-agent` shims, so the app tests below drive all three through the shim line, compared against bash on Linux.

**Architecture:**

| File | What it holds |
|---|---|
| `crates/core/src/brief/launch.rs` | `BriefSpawner` gains three default methods: `ready`, `announce` and `list_hint`. `BriefArg` carries a brief as typed. `launch_all` gains bash's empty `--runner=` |
| `crates/core/src/brief/decompose.rs` | `DecomposeArgs::brief_display`: the `Brief file not found:` text as typed |
| `app/src/run/spawn.rs` | the tmux line builder shared by `TmuxSpawner` and the new `TmuxBriefSpawner`; `SetsidBriefSpawner` |
| `app/src/console/brief.rs` | `legacy:ai-brief`, `legacy:ai-briefs`, `brief:decompose` |
| `app/src/console/jobs.rs` | `legacy:ai-scheduled`, `jobs:run` |
| `app/src/console/agent.rs` | `legacy:ai-agent`, `agent:list`, `agent:show`, `agent:validate`, `agent:publish-plan` |
| `shims/ai-brief`, `shims/ai-briefs`, `shims/ai-scheduled`, `shims/ai-agent` | the 1c-1 shim line |
| `tests/parity/bash-only.txt`, `tests/parity/run` | the two files that run on pure bash (U1) |

**Tech Stack:** Rust 1.99; `laravel-rust` 0.3 (console only); `ai-core`; `rustix`. The bash tests need `python3`, GNU tools, git ≥ 2.48 and `LC_ALL=C.UTF-8` on Linux. No test starts a real tmux.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md`:
- §5.1: the command table (`ai brief:decompose [--all]`, `ai jobs:run`, `ai agent:list|show|validate|publish-plan`), the shim line, `legacy:*` taking raw args, and "does not depend on its working directory";
- §5.2: a run is a detached `setsid` child, and "tmux is not a dependency of the new binary";
- §7: the bash tests run against the shims.

Bash reference: `reference/ai-utils/`:
- `ai-brief`: the argument loop l.40–80 and the launcher l.881–967;
- `ai-briefs`: l.25–93;
- `ai-scheduled`: PATH l.64, the argument loop l.88–108;
- `ai-agent`: the argument loop l.44–79.

None of the four sets a signal trap.

**Roadmap context:** 1c is five slices; this is 1c-3. It takes the 1b-4 and 1b-5 carried items listed under "Carried items taken". The 1c-2 plan (`2026-12-13-phase-1c2-queue-and-run.md`) is the model for every pattern here: its D4 quoting, D5 detached child and D8 refusals.

## Decisions the user made (2026-12-14)

- **U1. The two brief white-box files run on pure bash.**
  - `test_criteria_lint.sh` and `test_brief_criteria.py` cut functions out of `ai-brief`'s source, which a shim does not have.
  - The harness runs the files named in `tests/parity/bash-only.txt` against an untouched copy of the bash tree. It runs every other file on the mixed tree.
  - The two files' subjects were ported in 1b-4 (`criteria_lint_diff`, `brief_criteria_diff`, `brief_run_diff`).
  - `test_brief_criteria.py`'s one black-box case (`ai-brief --run`, rejected and repaired drafts) is re-created through the shim in Task 3 (`shim_run_rejects_draft_like_brief_criteria`).

## Measured before writing (2026-12-14)

- **`test_operator_routes.py`** copies `ai-scheduled` and `lib.sh` into a temp root and adds `providers/fake.sh`, a stub provider that writes `$FAKE_RESPONSE` to the JSON file. It also adds a `fakemail` script that records its argv and stdin under `$MAIL_LOG/<n>/`, and a `config` naming them. It sets `HOME=<tmp>` and `TASKS_DIR=<tmp>/tasks`, then runs:
  - `ai-scheduled --force [...]`;
  - `--dry-run --show-prompt` for the prompt tests.

  It needs no tmux and no PATH stub. Its 13 tests assert on stdout lines, mail argv and body, `briefs/` and `scheduled/.state/`.
- **No other bash test runs the four scripts.** `test_brief_criteria.py` runs `bash <copy>/ai-brief --run`, and `test_criteria_lint.sh` only cuts a function. `dtask` names `ai-scheduled` and `ai-agent` in text only. No unported script (`dtask`, `lib.sh`, `ai-propose`, `ai-history`, `ai-ask`, `init`) executes them.
- **The `ai-brief` launcher** checks the runner, the provider, the cooldown (only with no brief named), the brief file and the session (`tmux has-session -t =<session>`). It then moves the brief into `run/` and runs:
  - `tmux new-session -d -s <session> bash -lc "TASKS_DIR=%q SELF_BIN --run %q --runner %q"`;
  - then it prints four lines. Two name tmux: `… in tmux session '…'` and `Monitor : tmux attach -t …`.
- **`ai-briefs`:**
  - It runs `mkdir -p briefs/` and returns status 0 when the glob is empty.
  - Then: `BRIEF_BIN` (`$HOME/bin/ai-brief`, else `$SCRIPT_DIR/ai-brief`) must be executable, else `ai-brief not found or not executable: <path>` and status 1.
  - Then it runs one `"$BRIEF_BIN" [--runner R] <file>` per brief and prints `Failed to launch: <file>` for each failure.
  - It ends with four summary lines, one of them `List sessions : tmux ls`, and status 0.
  - `--runner=` with an empty value passes `--runner ""`, so every child dies on `${2:?--runner requires a runner name}`.
- **Core seams that exist:**
  - `brief::launch::{launch, launch_all, exit_code, BriefSpawner, LaunchDeps}`;
  - `brief::decompose::{decompose, DecomposeArgs, BriefDeps, exit_code}`;
  - `scheduled::{jobs_run, JobsArgs, JobsDeps, exit_code}`;
  - `agents::{agents_dir, list, show, validate, publish_plan}`.

  Core prints all four launch lines and the `tmux ls` hint itself (`launch.rs` l.299–310, l.362–375).
- **The `ai-scheduled` PATH.** `export PATH="$HOME/.local/bin:$PATH"` reaches every later lookup: the provider CLI, `notify-send` and the mail command. Core already prefixes the call env and the mail command (`scheduled::call_path`, `JobsDeps::path`). The provider CLI is found through `Ctx::cli_path`, and `notify-send` through `NotifySend`.
- **App seams that exist:**
  - `LegacyEnv::{self_bin, tasks_dir_as_typed, default_agents_root, ctx}` and `NativeEnv::{ctx, exe, on_path, default_agents_root}`;
  - in `run/`: `TmuxSpawner`, `shell_word`, `detached`, `SetsidSpawner` and `NoSessions`;
  - `legacy::io::finish`, and the `legacy_task.rs` test `Scratch`.

## Global Constraints

- **Never touch the live setup:** `~/tasks`, the crontab and the `~/bin` symlinks. Every test and manual run sets `HOME` and `TASKS_DIR` to scratch directories. No test may start a real tmux server: tests put a stub `tmux` first on `PATH`.
- **The repo is public:** no private data. Synthetic fixtures only.
- **`reference/ai-utils/` is a read-only submodule.**
- **Environment and vendor names:**
  - `core` reads no environment variables and never the cwd.
  - In `app`, only `app/src/legacy/env.rs` and `app/src/env/` read the process environment (`app/tests/env_readers.rs` enforces it).
  - `app` names no vendor outside tests.
- **The shim line**, exactly as `shims/ai-ask`: `AI_SCRIPT_DIR="$(dirname "$(realpath "$0")")" exec ai legacy:<script> -- "$@"`.
- **Output is bytes:** `core` writes to locked `stdout()` and `stderr()`. A `legacy:*` command never returns `Err` and never panics on input, and returns `core`'s status verbatim.
- **Locks:** Rust lock fds are close-on-exec.
- **Tests:**
  - `cargo test --workspace` is green on macOS and Linux.
  - `scripts/test-linux` (no arguments) is green: clippy `-D warnings`, the non-root lines, and parity 15/15 as root and as `nobody`.
  - Linux is the binding parity gate.

## Where Laravel Rust comes in

Console only, as in 1c-1 and 1c-2:
- `#[command]` for the four `legacy:*` commands and the six native ones, with `u8` statuses.
- A native brief decomposition is a detached OS process (the 1c-2 D5 pattern), not a queue job.
- `jobs:run` runs its agent calls in-process, as bash does.

The Laravel scheduler replacing the cron lines (`jobs:run` every minute, `brief:decompose --all`) comes in phase 2. So does the UI's "decompose a brief" app job, which is where a Laravel queue comes in (roadmap, 1b-4 carried). HTTP, the DB and Reverb are also phase 2.

## Decisions this plan makes

- **D1. tmux for the `ai-brief` shim, `setsid` for `brief:decompose`.** This is 1c-2's U1, extended to briefs (roadmap 1b-4 carried).
  - `TmuxBriefSpawner` runs bash's exact line, through the builder 1c-2's `TmuxSpawner` uses (D4 quoting, `TASKS_DIR` as typed, `SELF_BIN` = `LegacyEnv::self_bin("ai-brief")`).
  - `SetsidBriefSpawner` starts `<exe> brief:decompose --run <file> --runner <runner>` through `run::detached`.
  - Sessions:
    - the shim uses `TmuxSessions`;
    - `brief:decompose` uses `TmuxSessions` when `tmux` is on `PATH`, else `NoSessions`, as `task:sweep` does.
- **D2. `BriefSpawner` gains three default methods** (the 1c-2 D3 pattern). The test spawners keep the defaults, so every brief differential is unchanged:
  - `fn ready(&self, err: &mut dyn Write) -> Result<(), u8> { Ok(()) }`.
    - `launch_all` calls it after the empty-glob return and before the loop.
    - `TmuxBriefSpawner` checks that its `self_bin` is executable. If it is not, it prints `ai-brief not found or not executable: <path>` and returns `Err(1)`. This is bash's `BRIEF_BIN` check.
  - `fn announce(&self, l: &BriefLaunch, name: &str, stamp: &str, tree: &Tree, out: &mut dyn Write)`.
    - The default prints bash's four lines, moved out of `launch`.
    - `SetsidBriefSpawner` prints these lines instead:
      - `Decomposing '<name>' (pid <pid>, runner: <runner>).`
      - the `Tasks will be stamped:` line;
      - the `Result  :` line.
  - `fn list_hint(&self, out: &mut dyn Write)`. The default prints `List sessions : tmux ls`, and `SetsidBriefSpawner` prints nothing.
- **D3. A brief as typed.**
  - `launch` takes `brief: Option<BriefArg<'_>>`, where `pub struct BriefArg<'a> { pub path: &'a Path, pub as_typed: &'a OsStr }`.
  - `DecomposeArgs` gains `brief_display: Option<&'a OsStr>`, where `None` means `path.display()`.
  - `Brief file not found:` prints `as_typed` at the point bash prints it, after the runner, provider and cooldown checks.
  - The shims pass `legacy::absolute(arg)` as the path and the argument verbatim as the text.
  - `launch_all` passes the glob path as both.
- **D4. `ai-briefs --runner=` with an empty value.**
  - `launch_all` with `runner_flag == Some("")` reproduces bash's fan-out: for each brief it prints `ai-brief: 2: --runner requires a runner name` (the 1c-2 D8 text) and `Failed to launch: <file>`, then the summary, with status 0.
  - `ready` is called first, as bash checks `BRIEF_BIN` before the loop.
  - `None` still means absent.
- **D5. `legacy:ai-briefs` fans out in-process** (`launch_all`). Bash runs one `ai-brief` process per brief; each in-process launch reads the same config and tree, so the result is the same. The missing-binary check stays, through `ready` (D2), because the tmux line still needs `ai-brief` executable.
- **D6. The `ai-scheduled` PATH.**
  - `legacy:ai-scheduled` and `jobs:run` build their `Ctx` with `cli_path` set to `<home>/.local/bin:<PATH>`, which is bash's export.
  - They pass the inherited `PATH` as `JobsDeps::path`, which core prefixes itself.
  - `NotifySend` is looked up on the same prefixed `PATH`.
  - The reads live in `legacy/env.rs` and `env/native.rs` (new `jobs_path()` on each).
  - Pinned by `jobs_cli_found_in_local_bin`.
  - Cron runs the shim with cron's own `PATH`, where no login shell helps, so `ai` must be on it. `ai doctor` (1c-5) checks it, as for 1c-2's D9.
- **D7. A relative `agents_root` on the native commands is refused.**
  - Applies to `agent:*` and `agent:ask`. Spec §5.1: the binary does not depend on its working directory.
  - The message is `agents_root must be an absolute path: <value>`, with status 1.
  - `NativeEnv::agents_root_error() -> Option<String>` makes the check before core is called.
  - The legacy commands keep bash's reading: relative to the cwd, through the OS.
  - The default root is `LegacyEnv::default_agents_root` (`<script_dir>/agents`, which is bash's `$AI_LIB_DIR/agents` in a normal install) or `NativeEnv::default_agents_root`, as `agent:ask` does.
- **D8. No signal handler for briefs or jobs.**
  - None of the four bash scripts traps a signal.
  - A killed brief run leaves the brief in `run/`, as in bash. A killed `jobs:run` stamps nothing.
  - Do not add a guard: bash has none, and the roadmap records the gap for phase 3.
- **D9. Native brief liveness.**
  - With `NoSessions`, a brief already in `run/` named explicitly to `brief:decompose` twice starts two decompositions.
  - It is the same gap as 1c-2's I2. It is recorded with the same owner (1c-5, `pid=` in a state file), not fixed here.
- **D10. `${2:?}` refusals** (`--run`, `--runner`, `--job`, `--show` given no value) print `<script>: 2: <msg>` with status 1. This is the 1c-2 D8 departure.

## Carried items taken (roadmap)

- 1b-4:
  - `#[command("brief:decompose")]` with `--all`, `--runner` and the internal `--run FILE`;
  - the shims' flag parsing and messages: `${2:?}`, the empty `--runner=` (D4), and `Brief file not found:` as typed (D3);
  - the production `BriefSpawner` (D1);
  - `ai-briefs`' missing-binary check (D2, D5).
- 1b-5:
  - `#[command("jobs:run")]` and the `ai-scheduled` shim's flags, including the `--show-prompt` refusal;
  - the `agent:*` commands and the `ai-agent` shim: the default root, a relative `agents_root` (D7), and `providers_dir` from `ctx`;
  - `PATH` for `JobsDeps::path` (D6) and the wall clock as `JobsDeps::now`.

Left for later, with the roadmap noting each:
- `agent_memory_summary` and `dtask`'s AGENTS section (1c-5, `ai status`);
- D9 (1c-5);
- the phase 2 scheduler and the UI decomposition job.

## Review Focus

1. **A brief path typed relative, or with a space or a quote, through the tmux line.**
   - The tmux child must see the same brief and tree.
   - `Brief file not found:` must print the argument as typed.
   - Pinned by `brief_tmux_line_round_trips_through_bash` (Task 2) and `shim_brief_not_found_as_typed` (Task 3).
2. **`ai-briefs` with no executable `ai-brief`, and with `--runner=`.**
   - The first must give bash's line and status 1, after the empty-queue exit 0.
   - The second must give one refusal plus `Failed to launch:` per brief, and status 0.
   - Pinned by `fan_out_ready_refusal`, `fan_out_empty_runner_flag` (Task 1) and `briefs_shim_matches_bash` (Task 3).
3. **A provider CLI installed only in `~/.local/bin`, under cron's bare `PATH`.** `ai-scheduled` must find it, as bash's export does. Pinned by `jobs_cli_found_in_local_bin` (Task 4).
4. **`ai-agent --publish-plan --validate`.** The flag must not be swallowed as a slug, so the mode is `validate`. Also `--show=` with an empty slug. Pinned by `parse_legacy_agent_cases` and `agent_shim_matches_bash` (Task 5).
5. **The two bash-only files.** They must still run (15 files counted), on a tree whose `ai-brief` is bash's. A missing or misspelt name in `bash-only.txt` must fail the harness. Pinned by `bash_only_pinned` (Task 6) and the harness's own count.

---

### Task 1: Core seams — `BriefSpawner` defaults, `BriefArg`, the empty `--runner=`

**Files:**
- Modify: `crates/core/src/brief/launch.rs`, `crates/core/src/brief/decompose.rs`
- Modify (callers): `crates/core/tests/brief_launch.rs`, `brief_launch_diff.rs`, `interop_brief.rs`, `support/g0.rs`, and any `DecomposeArgs` literal (`rtk proxy grep -rn "DecomposeArgs {" crates`)
- Test: `crates/core/tests/brief_launch.rs`

**Interfaces:**
- Produces: `BriefSpawner::{ready, announce, list_hint}` (D2); `pub struct BriefArg<'a> { pub path: &'a Path, pub as_typed: &'a OsStr }`; `launch(ctx, runner_flag, brief: Option<BriefArg>, deps, out, err)`; `DecomposeArgs::brief_display: Option<&'a OsStr>`; `launch_all`'s `Some("")` (D4).

- [ ] **Step 1: Write the failing tests** in `brief_launch.rs`:
  - `announce_default_is_bash_text`: a launch with the default spawner prints exactly today's four lines (copy them from the existing assertions).
  - `custom_announce_replaces_lines`: a spawner overriding `announce` and `list_hint`. Neither the default four lines nor `List sessions : tmux ls` appear.
  - `fan_out_ready_refusal`:
    - two briefs and a spawner whose `ready` prints `X` and returns `Err(1)`: status 1, err `X\n`, no spawn, both briefs still in `briefs/`;
    - an empty `briefs/`: status 0, `ready` never called.
  - `fan_out_empty_runner_flag`: two briefs and `Some("")`.
    - err holds, per brief in glob order, `ai-brief: 2: --runner requires a runner name\nFailed to launch: <file>\n`;
    - out is `\n0 brief(s) launched in parallel, 2 failed to launch.\n` plus the three hint lines;
    - status 0, no spawn.
  - `not_found_prints_as_typed`:
    - `BriefArg { path: "/abs/x/b.md", as_typed: "x/b.md" }` gives err `Brief file not found: x/b.md\n`, status 1;
    - `DecomposeArgs { brief_display: Some("x/b.md"), .. }` on a missing file gives the same line.
- [ ] **Step 2: Run** `cargo test -p ai-core --test brief_launch`. Expected: compile errors, as the new names are missing.
- [ ] **Step 3: Implement** D2, D3 and D4 in `launch.rs` and `decompose.rs`.
  - Move the four lines and the `tmux ls` line into the default methods.
  - Update every caller and literal.
- [ ] **Step 4: Run** `cargo test -p ai-core`. Expected: all pass. Then run `scripts/test-linux -p ai-core --test brief_launch_diff --test brief_run_diff --test interop_brief`. Expected: all pass, since the default text is unchanged.
- [ ] **Step 5: Commit** `feat(core): BriefSpawner ready/announce/list_hint, brief as typed, empty --runner= fan-out`.

### Task 2: Brief spawners

**Files:**
- Modify: `app/src/run/spawn.rs`, `app/src/run/mod.rs`
- Test: `app/tests/run_impls.rs`

**Interfaces:**
- Consumes: Task 1's `BriefSpawner`, `BriefLaunch`.
- Produces:
  - `pub struct TmuxBriefSpawner { pub self_bin: PathBuf, pub tasks_dir: OsString }`;
  - `pub struct SetsidBriefSpawner`, with `SetsidBriefSpawner::new(exe: PathBuf, tree: PathBuf)`;
  - both re-exported from `run`.

  The tmux line builder is private, shared with `TmuxSpawner`: `fn tmux_line(tasks_dir: &OsStr, self_bin: &Path, file: &Path, runner: &str) -> Vec<u8>` and `fn tmux_new_session(session: &str, line: &[u8]) -> io::Result<()>`.

- [ ] **Step 1: Write the failing tests** in `run_impls.rs`, following the existing `TmuxSpawner` tests there (stub `tmux` capturing argv):
  - `brief_tmux_spawn_argv`: the argv is `new-session -d -s ai-brief-beta-x bash -lc "TASKS_DIR=<t> <self> --run <file> --runner beta"`, byte for byte.
  - `brief_tmux_line_round_trips_through_bash`:
    - `TASKS_DIR`, `self_bin` and the brief path hold a space and a `'`;
    - run the captured line with `bash -lc`, where `self_bin` is a script printing `$TASKS_DIR` and its argv;
    - the same tree, the same `--run <file> --runner beta`.
  - `brief_tmux_ready`:
    - `self_bin` not executable: `Err(1)` and err `ai-brief not found or not executable: <path>\n`;
    - `self_bin` executable: `Ok`.
  - `setsid_brief_spawn`:
    - the child (a fake `exe` script recording its argv, `TASKS_DIR`, its session id and its stdin) gets `brief:decompose --run <file> --runner beta`, `TASKS_DIR=<tree>`, a new session and `/dev/null` stdin;
    - `announce` prints `Decomposing 'x' (pid <n>, runner: beta).`, the stamp line and the `Result  :` line;
    - `list_hint` prints nothing.
- [ ] **Step 2: Run** `cargo test -p ai-app --test run_impls`. Expected: compile errors.
- [ ] **Step 3: Implement.**
  - Extract `tmux_line` and `tmux_new_session` from `TmuxSpawner`, which keeps its tests green.
  - Add the two spawners, `SetsidBriefSpawner` through `detached`.
- [ ] **Step 4: Run** `cargo test -p ai-app --test run_impls`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(app): tmux and setsid brief spawners`.

### Task 3: `legacy:ai-brief`, `legacy:ai-briefs`, `brief:decompose`

**Files:**
- Create: `app/src/console/brief.rs`, `shims/ai-brief`, `shims/ai-briefs`
- Create: `app/tests/legacy_brief.rs`, and `app/tests/support/scratch.rs` (the `legacy_task.rs` `Scratch`, generalised by script name, plus `output` with its ETXTBSY retry; `legacy_task.rs` may keep its own copy)
- Modify: `app/src/console/mod.rs`
- Test: `app/tests/legacy_brief.rs`, `app/tests/shims.rs` (its shim-line check covers the new files)

**Interfaces:**
- Consumes: Task 1 and Task 2; `LegacyEnv::{from_process, ctx, self_bin, tasks_dir_as_typed}`; `legacy::{absolute, local_time}`; `NotifySend`; `TmuxSessions`.
- Produces:
  - `pub fn parse_legacy_brief(args: &[String]) -> Result<LegacyBrief, (u8, String)>`, where `pub struct LegacyBrief { pub run: bool, pub runner: Option<String>, pub brief: Option<String>, pub help: bool }`;
  - `pub fn parse_legacy_briefs(args: &[String]) -> Result<LegacyBriefs, (u8, String)>`, where `pub struct LegacyBriefs { pub runner: Option<String>, pub help: bool }`;
  - `pub const BRIEF_USAGE: &str` and `pub const BRIEFS_USAGE: &str`, which are bash's `usage` text byte for byte.

- [ ] **Step 1: Write the failing tests** in `legacy_brief.rs`:
  - `parse_legacy_brief_cases`, one assertion per branch of bash l.46–80:
    - `--run F`;
    - `--runner R` and `--runner=R` in any order around `--run`/the brief;
    - `--runner=` gives `Some("")`;
    - `--run` alone and `--runner` alone give `(1, "ai-brief: 2: --run requires a brief file")` and `(1, "ai-brief: 2: --runner requires a runner name")`;
    - `--bogus` gives `(1, "Unknown option: --bogus\n" + BRIEF_USAGE)`;
    - `-x` is a positional brief;
    - a second positional gives `(1, "Unexpected extra argument: <arg>")`;
    - `-h` and `--help` give help.
  - `parse_legacy_briefs_cases`, for l.25–48: `--runner R`, `--runner=R`, `--runner=` (`Some("")`), `--runner` alone, `-h`, and an unknown argument (`Unknown argument: x` plus the one usage line).
  - `shim_launch_tmux_line`:
    - through the shim with the 1c-2 stub `tmux`, `ai-brief --runner beta` with one brief in `briefs/` gives status 0;
    - the brief moved to `run/`;
    - the captured argv holds `ai-brief-beta-<name>`, `--runner beta` and `TASKS_DIR=`;
    - stdout is bash's four lines.
  - `shim_session_check_exact`: the stub tmux records `has-session`'s `-t` argument. It is `=ai-brief-beta-<name>`.
  - `shim_brief_not_found_as_typed`: run from the scratch home, `ai-brief --runner beta nope/b.md` gives stderr `Brief file not found: nope/b.md` and status 1. Likewise `ai-brief --run nope/b.md --runner beta`.
  - `shim_run_rejects_draft_like_brief_criteria`: `test_brief_criteria.py`'s `run_brief` and `assert_rejected` through the shim.
    - Use the same fake provider and a draft holding `- \`git diff -- src/ | wc -l\` returns 0`, with a repair draft that still trips it.
    - Expected: non-zero status, `briefs/example.md` restored, no `backlog-for-review/*.md`, a `run/*.raw`, no `inbox/`.
    - Then the accepted case: a valid draft gives status 0 and one stamped file in `backlog-for-review/`.
  - `briefs_shim_matches_bash`, under `AIU_BASHREF=1` (Linux). The bash `ai-briefs` and `ai-brief` run in a scratch copy and the shims in another, with the stub tmux. Compare stdout, stderr, status, the tree and the tmux captures for:
    - an empty queue;
    - two briefs;
    - `--runner=` with two briefs;
    - no executable `ai-brief` (a copy where `ai-brief` is mode 0644);
    - `-h`;
    - an unknown argument.

    Mask only the D10 `${2:?}` line, whose text is a departure.
  - `brief_shim_matches_bash`, under `AIU_BASHREF=1`, the same way for `ai-brief`:
    - no runner;
    - an unknown runner;
    - a cooldown with and without a brief named;
    - no brief;
    - a live session;
    - a launch;
    - `--bogus`;
    - an extra argument;
    - `-h`.
  - `native_decompose_all_setsid`:
    - `ai brief:decompose --all --runner beta`, with no `tmux` on `PATH` and a fake `ai` (`NativeEnv::exe` cannot be faked, so assert on the brief moved into `run/` and on stdout);
    - stdout has `Decomposing '<name>' (pid ` and no `tmux`;
    - status 0.
  - `native_decompose_run`: `ai brief:decompose --run <file> --runner fake` with a fake provider gives the same tree as `shim_run_rejects_draft_like_brief_criteria`'s accepted case.
- [ ] **Step 2: Run** `cargo test -p ai-app --test legacy_brief`. Expected: compile errors.
- [ ] **Step 3: Implement** `console/brief.rs`.
  - **`legacy:ai-brief`:**
    - `--run` calls `decompose` with `BriefDeps { notifier: &NotifySend, now, local_time }` and returns `exit_code`;
    - otherwise it calls `launch` with `TmuxSessions`, `TmuxBriefSpawner { self_bin: env.self_bin("ai-brief"), tasks_dir: env.tasks_dir_as_typed() }` and the wall clock.
  - **`legacy:ai-briefs`:** `launch_all` with the same deps.
  - **`brief:decompose`:**
    - its clap arguments: an optional `BRIEF`, `--all`, `--runner` and a hidden `--run FILE`;
    - it uses `NativeEnv`, `SetsidBriefSpawner::new(env.exe()?, tree)`, and `TmuxSessions` or `NoSessions` by `env.on_path("tmux")`;
    - an `exe()` error prints one line, status 1.

  Every path is `finish(status)`. The shims are the 1c-1 line.
- [ ] **Step 4: Run** `cargo test -p ai-app`. Expected: all pass. Then run `scripts/test-linux -p ai-app --test legacy_brief`. Expected: all pass with `AIU_BASHREF=1`.
- [ ] **Step 5: Commit** `feat(app): legacy:ai-brief, legacy:ai-briefs, brief:decompose and their shims`.

### Task 4: `legacy:ai-scheduled` and `jobs:run`

**Files:**
- Create: `app/src/console/jobs.rs`, `shims/ai-scheduled`
- Modify: `app/src/console/mod.rs`, `app/src/legacy/env.rs`, `app/src/env/native.rs`
- Test: `app/tests/legacy_jobs.rs`

**Interfaces:**
- Consumes: `scheduled::{jobs_run, JobsArgs, JobsDeps, exit_code}`; `NotifySend`.
- Produces:
  - `pub fn parse_legacy_scheduled(args: &[String]) -> Result<LegacyScheduled, (u8, String)>`, where `pub struct LegacyScheduled { pub runner: Option<String>, pub job: Option<String>, pub force: bool, pub dry_run: bool, pub show_prompt: bool, pub help: bool }`;
  - `pub const SCHEDULED_USAGE: &str`;
  - `LegacyEnv::jobs_path() -> OsString` and `NativeEnv::jobs_path() -> OsString` (D6);
  - each env's `ctx()` variant for jobs: `ctx_for_jobs()`, which sets `cli_path` to `jobs_path()`.

- [ ] **Step 1: Write the failing tests** in `legacy_jobs.rs`:
  - `parse_legacy_scheduled_cases`, one per branch of l.88–108:
    - `--runner`, `--runner=`, `--job`, `--job=`, `--dry-run`, `--force`, `-h`;
    - `--runner` and `--job` alone give the D10 lines;
    - `--bogus` gives `Unknown option: --bogus` plus usage;
    - `--show-prompt` without `--dry-run` gives `(1, "--show-prompt is only usable together with --dry-run\n" + SCHEDULED_USAGE)`;
    - `--show-prompt --dry-run` is accepted.
  - `jobs_cli_found_in_local_bin`:
    - a scratch `HOME` whose `.local/bin` holds a fake vendor CLI. Use 1b-7's compiled `codex` fake from `crates/core/tests` (the test may name a vendor);
    - `PATH` excludes `.local/bin`;
    - a monitor job forced through the shim calls it (its recorded argv file exists), with status 0.
  - `jobs_shim_matches_bash`, under `AIU_BASHREF=1`: the bash and shim copies run with the same fixture as `test_operator_routes.py`. Compare stdout, stderr, status, mails and the tree for:
    - `--force` on a monitor with routes;
    - `--dry-run --show-prompt`;
    - `--show-prompt` alone;
    - `--job` on a missing slug;
    - `scheduled_enabled=0`;
    - an empty tree;
    - `-h`;
    - `--bogus`.
  - `native_jobs_run_force`: `ai jobs:run --force` on the same monitor fixture gives the same tree and mail as the shim run.
- [ ] **Step 2: Run** `cargo test -p ai-app --test legacy_jobs`. Expected: compile errors.
- [ ] **Step 3: Implement.**
  - `legacy:ai-scheduled` and `jobs:run` (clap: `--runner`, `--job`, `--force`, `--dry-run`, `--show-prompt`, with the same refusal) call `jobs_run`.
  - The deps are `JobsDeps { notifier: &NotifySend, now: &now, local_time: &local_time, path: Some(inherited PATH) }` and `ctx_for_jobs()`.
  - If `NotifySend` resolves `notify-send` itself, give it the prefixed `PATH` (D6). Read how it does before changing it, and say in the report what you found.
- [ ] **Step 4: Run** `cargo test -p ai-app`, then `scripts/test-linux -p ai-app --test legacy_jobs`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(app): legacy:ai-scheduled and jobs:run`.

### Task 5: `legacy:ai-agent` and `agent:*`

**Files:**
- Create: `app/src/console/agent.rs`, `shims/ai-agent`
- Modify: `app/src/console/mod.rs`, `app/src/console/ask.rs` (D7), `app/src/env/native.rs`
- Test: `app/tests/legacy_agent.rs`

**Interfaces:**
- Consumes: `agents::{agents_dir, list, show, validate, publish_plan}`; `legacy::now`.
- Produces:
  - `pub fn parse_legacy_agent(args: &[String]) -> Result<LegacyAgent, (u8, String)>`, where `pub enum AgentMode { List, Show(String), Validate, PublishPlan(Option<String>) }` and `pub struct LegacyAgent { pub mode: AgentMode, pub help: bool }`;
  - `pub const AGENT_USAGE: &str`;
  - `NativeEnv::agents_root_error() -> Option<String>` (D7).

- [ ] **Step 1: Write the failing tests** in `legacy_agent.rs`:
  - `parse_legacy_agent_cases`, for l.48–62:
    - no argument gives `List`, and so does `--list`;
    - `--show s` and `--show=s` give `Show("s")`, and `--show=` gives `Show("")`;
    - `--show` alone gives the D10 line;
    - `--publish-plan` gives `PublishPlan(None)`, `--publish-plan s` gives `PublishPlan(Some("s"))`, and `--publish-plan=s` gives the same;
    - `--publish-plan --validate` gives `Validate`, with the last mode winning and the flag not swallowed;
    - `--show a --list` gives `List`;
    - `--bogus` gives `Unknown option` plus usage;
    - `-h` gives help.
  - `agent_shim_matches_bash`, under `AIU_BASHREF=1`, comparing stdout, stderr and status. Fixture: a scratch agents root with two agents, one routine published in `scheduled/`, one routine over its ceiling and one with an invalid schedule. Run each mode:
    - `--list`;
    - `--show` (known, unknown, empty);
    - `--validate`;
    - `--publish-plan` (all, one slug, unknown slug);
    - `--publish-plan --validate`;
    - `-h`;
    - `--bogus`.

    Then repeat with `agents_root` unset (the default `<script_dir>/agents`), with an explicit `agents_root` that is missing, and with a relative `agents_root` run from a cwd where it resolves.
  - `native_agent_commands`: `ai agent:list`, `agent:show <slug>`, `agent:validate` and `agent:publish-plan [<slug>]` print the same bytes as the shim on the same fixture (`agents_root` absolute).
  - `native_relative_agents_root_refused`: `agent:list` and `agent:ask --context x` with `agents_root=rel/agents` give stderr `agents_root must be an absolute path: rel/agents` and status 1.
  - `legacy_writes_nothing`: after every legacy mode, the tasks tree and the agents root are unchanged (a recursive listing with mtimes compared).
- [ ] **Step 2: Run** `cargo test -p ai-app --test legacy_agent`. Expected: compile errors.
- [ ] **Step 3: Implement.**
  - The view is `agents_dir(&ctx.cfg, &env.default_agents_root(), &mut err)`, then dispatch on the mode with `validate`'s `now` from `legacy::now()`.
  - Native commands run `agents_root_error()` first, and so does `agent:ask`.
- [ ] **Step 4: Run** `cargo test -p ai-app`, then `scripts/test-linux -p ai-app --test legacy_agent`. Expected: all pass.
- [ ] **Step 5: Commit** `feat(app): legacy:ai-agent and agent:list|show|validate|publish-plan`.

### Task 6: The parity gate

**Files:**
- Modify: `tests/parity/ported.txt` (adds `ai-brief`, `ai-briefs`, `ai-scheduled`, `ai-agent`), `tests/parity/gates.txt` (adds `test_operator_routes.py`, keeping the last line without a newline), `tests/parity/run`, `docs/parity-tests.md`
- Create: `tests/parity/bash-only.txt`, holding `test_criteria_lint.sh` and `test_brief_criteria.py`, one per line, each followed by `  # <reason>`
- Test: `app/tests/shims.rs`

- [ ] **Step 1: Write the failing test** `bash_only_pinned` in `shims.rs`:
  - `bash-only.txt` names exactly those two files, each with a non-empty reason;
  - each exists in `reference/ai-utils/tests/`;
  - neither is in `gates.txt`.

  Extend the existing `ported.txt` pin to the four new shims.
- [ ] **Step 2: Run** `cargo test -p ai-app --test shims`. Expected: FAIL (no file).
- [ ] **Step 3: Implement the harness change.**
  - The untouched copy is a second `cp -R` into `$scratch/ai-utils-bash` before the swap.
  - Each file of `bash-only.txt` runs from that copy's `tests/` with the same per-file isolation.
  - The line printed is `<file> ok (bash)` or `<file> FAIL (bash)`.
  - A name in `bash-only.txt` with no such test file makes the run exit 2.
  - The file count stays 15.
  - Update `docs/parity-tests.md`:
    - the two brief rows: run on pure bash in 1c-3 (U1), the black-box case re-created by `shim_run_rejects_draft_like_brief_criteria`;
    - the `test_operator_routes.py` row: a gate since 1c-3.
- [ ] **Step 4: Run** `scripts/test-linux` (no arguments). Expected:
  - exit 0, clippy clean, every non-root line ok;
  - parity 15/15 ok as root and as `nobody`, two of them `ok (bash)`;
  - `test_operator_routes.py ok`.

  Then run `scripts/parity` on macOS (advisory). Record which files pass.
- [ ] **Step 5: Commit** `test(parity): ai-brief, ai-briefs, ai-scheduled, ai-agent swapped; test_operator_routes.py gate; bash-only list`.

### Task 7: Roadmap

**Files:**
- Modify: `docs/superpowers/plans/2026-12-05-roadmap.md`

- [ ] **Step 1: Update** the 1c-3 row with the plan file, "done (date)" and the measured numbers from Task 6's run: the cargo pass count, test binaries, non-root lines, parity as both users, and macOS advisory.
- [ ] **Step 2: Add** "Phase 1c-3: deliberate departures from bash" and "Phase 1c-3: carried forward" sections:
  - departures: D3 (the `--run` text), D7 (native refusal), D10 and D5's in-process fan-out;
  - carried: D9 to 1c-5 with I2, D8 to phase 3, D6's cron `PATH` check to `ai doctor` (1c-5), `agent_memory_summary` to 1c-5, and the phase 2 scheduler and UI job;
  - mark each 1b-4 and 1b-5 carried line taken here as `[Resolved in 1c-3: …]`.
- [ ] **Step 3: Check** for private data and vendor names: `rtk proxy grep -nE "/Users/|/home/[a-z]" docs/superpowers/plans/2026-12-05-roadmap.md` gives nothing.
- [ ] **Step 4: Commit** `docs: roadmap 1c-3 done, departures and carries`.
