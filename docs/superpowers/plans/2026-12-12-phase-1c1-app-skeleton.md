# Phase 1c-1 — The `ai` binary, the legacy environment, and `ai-ask` against its shim Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A walking skeleton for phase 1c. It covers:
- the Laravel Rust app crate (binary `ai`);
- the environment every `legacy:*` command builds its `Ctx` from;
- one ported script, `ai-ask`, as `legacy:ai-ask` and `agent:ask`, with its one-line shim;
- a parity harness that runs the bash tool's own test files on a tree where the ported scripts are replaced by shims.

The exit gate: `tests/test_ask.sh` passes against the shim on macOS and Linux, and the 14 other bash test files still pass on that mixed tree.

**Architecture:**

| File | What it holds |
|---|---|
| `app/` | the Laravel Rust app (`laravel-rust` 0.3), binary `ai`, a workspace member. No vendor names, no rules: it adapts `core` to the CLI |
| `app/src/main.rs` | creates `~/.config/ai-utils/` on start, then runs the framework. No chdir for console commands |
| `app/src/legacy/env.rs` | `LegacyEnv`: the shim's directory, `HOME`, `TASKS_DIR`, `PATH` and the local zone, read once from the process and turned into a `core::Ctx` plus the deps values. The only place in `app` that reads the environment |
| `app/src/legacy/io.rs` | byte-exact stdout and stderr writers, `isatty` checks, and the lazy stdin reader |
| `app/src/console/ask.rs` | `legacy:ai-ask` (bash's argument loop, by hand) and `agent:ask` (clap), both calling `core::ask::run` |
| `shims/ai-ask` | `AI_SCRIPT_DIR=… exec ai legacy:ai-ask -- "$@"` |
| `tests/parity/` | `ported.txt` (scripts replaced by shims), `gates.txt` (bash test files that must pass), `run` (builds the mixed tree, runs every bash test file) |

**Tech Stack:** Rust 1.99; `laravel-rust` 0.3 (console only in this slice: no HTTP, no DB, no Reverb); `ai-core`; `rustix` (`isatty`), `chrono` (local zone) as in `core`. The bash tests need `python3`, GNU `date`/`timeout`, `jq`, `flock`, gawk, git ≥ 2.48, and a UTF-8 locale on Linux.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md`:
- §5 layout (`app/`, `shims/`, `tests/parity/`);
- §5.1 (commands, `u8` exit codes, stdout/stderr, the shim line as edited 2026-12-12, "On start the binary creates `~/.config/ai-utils/`");
- §7 ("the bash tool's tests running against the shims").

Spike evidence, moved by Task 1: `docs/superpowers/spike-findings.md` §Console and §Running outside the app directory.

Bash reference: `reference/ai-utils/ai-ask` (argument loop l.1–60), `lib.sh` `load_config` (`$SCRIPT_DIR/config`), `AI_LIB_DIR/providers`, and `tests/test_ask.sh`.

**Roadmap context:** 1c is split into five slices (Task 6 writes the rows). This is 1c-1.

## Measured before writing (2026-12-12)

- **Baseline:** all 15 bash test files pass against the bash tool itself, on macOS (bash 5.3, Homebrew coreutils) and on Linux (`rust:1.99`, as root and as `nobody`). Linux needs two things:
  - git ≥ 2.48 (`test_worktree.sh`; the backports `.deb` files `scripts/test-linux` already caches);
  - `LC_ALL=C.UTF-8` (`test_agents_view.sh` fails under POSIX on its `⏳` lines).
- **Script lookup:** every bash test copies or runs the scripts from the test file's parent directory (`REPO_DIR`, or `ROOT` in Python). Some copy a script into a temp `$APP` beside a `config` and `providers/` (`test_ask.sh`, `test_task_picker.py`, `test_operator_routes.py`). So a shim must find its config through its **own** location, `$(dirname "$(realpath "$0")")`, as bash's `SCRIPT_DIR` does.
- **White-box tests:** these source functions out of a bash script and cannot run against a shim. They stay bash-only (already ported in 1b, owners in `docs/parity-tests.md`):
  - `test_brief_criteria.py`, `test_criteria_lint.sh` (source `ai-brief`);
  - `test_claude_auth.sh` (sources `providers/claude.sh`);
  - `test_dependency_locations.py`, `test_worktree.sh` (source `lib.sh`);
  - `test_codex.py`'s `lib.sh` half;
  - `test_dashboard.py` (`dashboard_view.py`, not in the spec).
- **laravel-rust 0.3.0** (the spike used 0.2), measured on a scratch copy of the spike app:
  - arguments after `--` pass raw: `-n 5 "" "a b" -- --x -q` arrives as exactly those seven strings. Without `--`, a leading `-n` is swallowed;
  - a non-UTF-8 argument is refused before the command runs;
  - nothing on stderr at boot;
  - stdin is not read unless the command reads it (an open pipe does not hang);
  - the cwd is the caller's;
  - a `libc::signal` SIGTERM handler that re-raises gives status 143;
  - 0.3 renamed the migration transaction type (`AnyTransaction` → `Transaction`).
  - **Not verified:** migrations on boot.

## Global Constraints

- **Never touch the live setup:** `~/tasks`, the crontab and the `~/bin` symlinks. Every test and manual run sets `HOME` and `TASKS_DIR` to scratch directories. The binary creates `~/.config/ai-utils/`, so an unset scratch `HOME` would write to the real one.
- **The repo is public:** no private data (username, hostname, home paths, keys, customer or real event names). Synthetic fixtures only.
- **`reference/ai-utils/` is a read-only submodule.** The parity harness copies it; it never edits it in place.
- **`core` reads no environment variables and never the cwd.** `app/src/legacy/env.rs` reads them and passes them in. `app` names no vendor (`claude`, `grok`, `codex`, `anthropic`, `openai`, `xai`…) outside tests.
- **The shim is one line after its shebang:** `AI_SCRIPT_DIR="$(dirname "$(realpath "$0")")" exec ai legacy:<script> -- "$@"`. `ai` is found on `PATH`. Old flags are parsed by hand in the `legacy:*` command, because the framework reserves `-n/-q/-v` (spec §5.1 as edited).
- **The legacy layout is the shim's directory, as bash's is the script's:**
  - config `$AI_SCRIPT_DIR/config` (`load_config`);
  - providers `$AI_SCRIPT_DIR/providers` (`AI_LIB_DIR/providers`);
  - the default agents root `$AI_SCRIPT_DIR/agents`;
  - the tree `$TASKS_DIR`, else `tasks_dir`, else `$HOME/tasks`.
  
  The new commands (`agent:ask`, …) use `~/.config/ai-utils/config` and `~/.config/ai-utils/providers` (`core::config::config_path_from`, `picker::providers_dir`).
- **Output is bytes.** `core` writes to `&mut dyn Write`. The commands hand it locked `stdout()`/`stderr()`, never `console.line`, which would add or translate newlines. The `u8` from `core` is the exit status verbatim.
- **Exit statuses the framework owns:** 1 on `Err` or panic, 2 on a usage error (unknown option on a clap command, non-UTF-8 argument). A `legacy:*` command never returns `Err` and never panics on input. It declares no clap option at all, only the trailing raw vector.
- **macOS and Linux:**
  - `cargo test --workspace` green on both;
  - `scripts/test-linux` runs the parity harness after the cargo tests, as root and again as `nobody`, with `LC_ALL=C.UTF-8`;
  - `scripts/parity` runs it on macOS.

## Where Laravel Rust comes in

**Here, for the first time.** The `ai` binary is a Laravel Rust 0.3 app, though only the console is used in 1c-1: `#[command]`, the `u8` exit status, and the raw trailing arguments. HTTP, the database, Reverb and Inertia stay unused until phase 2. Spec §5.1 says the binary "runs pending migrations" on start; with no table needed before phase 2, 1c-1 creates the folder only (Decision D3).

## Decisions this plan makes

- **D1. The spike is retired here.**
  - `spike/FINDINGS.md` moves to `docs/superpowers/spike-findings.md`, and the references follow it.
  - The rest of `spike/` is deleted: the findings file says "delete `spike/` when phase 1c starts", and git keeps the code.
- **D2. The app lives at `app/`** (spec §5), added to `[workspace] members` beside `crates/*`. The package name is `ai-app` and the binary `ai`.
- **D3. Boot creates `~/.config/ai-utils/` (mode 0700) and nothing else.** The database file and migrations arrive with the first table, in phase 2, where the spec's "runs pending migrations" is implemented and verified. Cost if wrong: none until a command needs the DB.
- **D4. No chdir.** The spike's advice (chdir to the app base for `.env`) is for the server. Console commands keep the caller's cwd, because relative arguments and "as typed" messages depend on it. The app reads no `.env` in 1c. Phase 2 decides the server's base path.
- **D5. A missing `AI_SCRIPT_DIR`** (a `legacy:*` command run by hand): exit 1 with `ai: legacy:<script> must be run through its shim (AI_SCRIPT_DIR unset)` on stderr. No guessing.
- **D6. Non-UTF-8 arguments** are refused by the framework with status 2 before the command runs. Bash would pass the bytes on. This is recorded as a departure; no bash test passes one.
- **D7. The parity tree** is a fresh copy of `reference/ai-utils` in a temp directory, built for each run:
  - the scripts named in `tests/parity/ported.txt` are replaced by the files in `shims/`;
  - the built `ai` is first on `PATH`.
  
  Every bash test file runs on it. The files in `gates.txt` are the slice's exit criterion. The others must keep passing, which proves that bash and the shims coexist in one tree.

## Review Focus

- **A shim reached through a symlink or a copy.** The shim must resolve its own directory the way bash's `realpath "$0"` does: a copy in `$APP` reads `$APP/config`; a symlink in `~/bin` reads the target's directory. Pinned in Task 3 (`legacy_env_follows_symlinked_shim`).
- **Arguments bash passes as-is:** an empty question word, `--` inside the question, `-n`, a leading `-`, and words with spaces. Expected: the words joined with single spaces as bash's `"$*"`, and `--context` honoured only where bash's loop sees it. Pinned in Task 4 (`legacy_ask_args`).
- **stdin.**
  - A terminal: never read.
  - An open pipe on a path that does not need it (listing agents, `--context`, an unknown agent): returns at once.
  - A pipe with a question: read once.
  
  Pinned in Task 4 (`ask_does_not_block_on_open_pipe`).
- **Boot side effects.** With a scratch `HOME`, a run creates `~/.config/ai-utils/` and nothing else in `HOME`. No `.env` read, no DB file, nothing on stderr. Pinned in Task 2 (`boot_creates_config_dir_only`).
- **Exit statuses.** `ai-ask`'s 0, 1 and 2 pass through. A panic inside `core` would surface as the framework's 1; a status other than bash's is a finding. Pinned by `test_ask.sh` itself in Task 5.

---

### Task 1: Retire the spike

**Files:**
- Move: `spike/FINDINGS.md` → `docs/superpowers/spike-findings.md`
- Delete: every other tracked file under `spike/`
- Modify: `Cargo.toml` (drop `exclude = ["spike"]`); `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md`, `docs/superpowers/plans/2026-12-05-roadmap.md` and `docs/superpowers/plans/2026-12-05-phase-0-spike.md` (references to `spike/FINDINGS.md`)

**Interfaces:** none.

- [ ] **Step 1:** `git mv spike/FINDINGS.md docs/superpowers/spike-findings.md`, then `git rm -r -q spike`. Remove `exclude = ["spike"]` from the root `Cargo.toml`. Delete the untracked `spike/` leftovers (`target`, `target-linux`, `node_modules`) with `rm -rf spike`. Check first that `git status --short spike` is empty after the `git rm`.
- [ ] **Step 2:** `grep -rn "spike/" docs Cargo.toml scripts`. Every hit names `docs/superpowers/spike-findings.md` instead, or is a historical sentence in the phase-0 plan. Change the first line of the moved file to say the spike code was deleted at 1c-1 and lives in git history before this commit.
- [ ] **Step 3:** `cargo test --workspace` passes (core unchanged).
- [ ] **Step 4:** Commit `chore: retire the phase-0 spike; findings move to docs`.

### Task 2: The `ai` app crate and its boot

**Files:**
- Create: `app/Cargo.toml`, `app/src/main.rs`, `app/src/lib.rs`, `app/src/console/mod.rs`
- Modify: root `Cargo.toml` (`members = ["crates/*", "app"]`)
- Test: `app/tests/boot.rs`

**Interfaces:**
- Produces:
  - `pub fn ensure_config_dir(home: &Path) -> io::Result<PathBuf>`: creates `<home>/.config/ai-utils` with mode 0700 when absent, and leaves an existing directory's mode alone;
  - the `ai` binary.
  - The test helper `app/tests/support/mod.rs::ai(home: &Path, tasks: &Path) -> Command`: the built binary (`env!("CARGO_BIN_EXE_ai")`) with an empty environment except `HOME`, `TASKS_DIR`, and `PATH` set to the test's own `PATH`.

- [ ] **Step 1: The failing tests** in `app/tests/boot.rs`:
  - `boot_creates_config_dir_only`: run `ai list` with a scratch `HOME`. Expect status 0, stderr empty, `<home>/.config/ai-utils` a directory with mode 0700, and nothing else under `HOME` (walk the tree).
  - `boot_keeps_existing_dir_mode`: pre-create the directory with mode 0755. After a run it is still 0755.
  - `list_names_ask_commands`: `ai list` stdout contains `legacy:ai-ask` and `agent:ask`. This fails until Task 4. Mark it `#[ignore = "Task 4"]` here, and Task 4 removes the attribute.
- [ ] **Step 2:** `cargo test -p ai-app --test boot`. Expect a compile failure: no crate yet.
- [ ] **Step 3:** Create the crate, on `laravel-rust = { version = "0.3", default-features = false }` plus only the console feature, if 0.3 splits features. Record what the features list allowed. `main` is the following:
  ```rust
  fn main() -> ExitCode {
      if let Some(home) = std::env::var_os("HOME") { let _ = ai_app::ensure_config_dir(Path::new(&home)); }
      ai_app::configure().run()
  }
  ```
  `configure()` registers the console module only. No routes, no DB pool, no `.env`.
- [ ] **Step 4:** Run `cargo test -p ai-app --test boot` (2 pass, 1 ignored), then `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check`.
- [ ] **Step 5:** Commit `feat(app): the ai binary (laravel-rust 0.3), config dir on boot`.

### Task 3: `LegacyEnv`, from the process to a `Ctx`

**Files:**
- Create: `app/src/legacy/mod.rs`, `app/src/legacy/env.rs`, `app/src/legacy/io.rs`
- Test: `app/tests/legacy_env.rs`

**Interfaces:**
- Consumes:
  - `core::config::{Config, tasks_dir_from}`;
  - `core::tree::Tree`;
  - `core::ctx::Ctx`.
- Produces:
  - ```rust
    pub struct LegacyEnv {
        pub script_dir: PathBuf,      // realpath'd by the shim already; used as given
        pub home: PathBuf,
        pub tasks_env: Option<OsString>,
        pub path: Option<OsString>,
    }
    impl LegacyEnv {
        pub fn from_vars(get: &dyn Fn(&str) -> Option<OsString>, script: &str) -> Result<LegacyEnv, String>; // Err = D5's message
        pub fn from_process(script: &str) -> Result<LegacyEnv, String>;    // from_vars(std::env::var_os)
        pub fn ctx(&self) -> Ctx;     // cfg = Config::load_with_home(script_dir/config, home); tree = tasks_dir_from(tasks_env, &cfg, home); providers_dir = Some(script_dir/providers); cli_path = path
        pub fn default_agents_root(&self) -> PathBuf; // script_dir/agents
    }
    pub fn local_time(epoch: i64) -> DateTime<FixedOffset>; // chrono::Local, DST-correct
    pub fn now() -> DateTime<FixedOffset>;
    ```
  - `io.rs`:
    - `pub fn stdin_is_tty() -> bool` and `pub fn stderr_is_tty() -> bool` (`rustix::termios::isatty`);
    - `pub fn read_stdin() -> io::Result<Vec<u8>>`;
    - `pub fn finish(status: u8) -> u8`, which flushes stdout and stderr and returns `status`.

- [ ] **Step 1: The failing tests** in `app/tests/legacy_env.rs`, all through `from_vars` with a map (no process env):
  - `legacy_env_reads_script_dir_config`: `script_dir/config` holds `tasks_dir=<t1>`. With no `TASKS_DIR`, `ctx().tree` is `<t1>`. With `TASKS_DIR=<t2>`, it is `<t2>`. With neither and no key, it is `<home>/tasks`.
  - `legacy_env_providers_beside_shim`: `ctx().providers_dir == Some(script_dir/providers)`, even when the config sets `providers_dir` (bash's `load_provider` ignores the key).
  - `legacy_env_requires_script_dir`: no `AI_SCRIPT_DIR` gives `Err("ai: legacy:ai-ask must be run through its shim (AI_SCRIPT_DIR unset)")`.
  - `legacy_env_follows_symlinked_shim`: a real shim file (Task 5's text, written by the test) in `<d>/real/ai-ask`, a symlink `<d>/bin/ai-ask` → it, and a fake `ai` on `PATH` that prints `$AI_SCRIPT_DIR`. Running the symlink prints `<d>/real`, and running a copy in `<d>/copy/` prints `<d>/copy`.
  - `local_time_is_dst_correct`: with `TZ=Europe/Paris` set **on a child process** (the test re-runs itself, filtered, with that env), `local_time` of `1782000000` (summer) has offset +02:00 and of `1767225600` (winter) +01:00.
- [ ] **Step 2:** `cargo test -p ai-app --test legacy_env` fails (no module).
- [ ] **Step 3:** Implement. `from_vars` reads `AI_SCRIPT_DIR`, `HOME`, `TASKS_DIR` and `PATH`. An empty `AI_SCRIPT_DIR` counts as unset. A missing `HOME` gives `/`, as bash's `~` expansion gives an empty prefix.
- [ ] **Step 4:** `cargo test -p ai-app` green, plus clippy and fmt.
- [ ] **Step 5:** Commit `feat(app): legacy environment from the shim's directory`.

### Task 4: `legacy:ai-ask` and `agent:ask`

**Files:**
- Create: `app/src/console/ask.rs`
- Modify: `app/src/console/mod.rs`
- Test: `app/tests/ask.rs` (and remove Task 2's `#[ignore]`)

**Interfaces:**
- Consumes:
  - `core::ask::{run, AskArgs, AskDeps}` (`ask.rs:53-79`, `:384`);
  - `LegacyEnv`;
  - `io.rs`.
- Produces:
  - `pub fn parse_legacy_ask(args: &[String]) -> Result<LegacyAsk, (u8, String)>`, with `pub struct LegacyAsk { pub agent: Option<String>, pub question: String, pub context_only: bool, pub help: bool }`. The `Err` carries the exit status and bash's exact stderr text for its refusals;
  - `#[command("legacy:ai-ask")]`, taking only `#[arg(trailing_var_arg = true, allow_hyphen_values = true)] args: Vec<String>`;
  - `#[command("agent:ask")]`, with clap: `agent: Option<String>`, `#[arg(long)] context: bool`, and the trailing `question: Vec<String>`. It builds the same `AskArgs` from `~/.config/ai-utils`.

- [ ] **Step 1: The failing tests.**
  - `legacy_ask_args`, a table over `parse_legacy_ask`, each row's expected value read from bash's loop in `reference/ai-utils/ai-ask` (the implementer copies the loop's behaviour, not a guess). Rows:
    - `[]` → list agents;
    - `["mail"]`;
    - `["mail","--context"]`;
    - `["mail","a","b"]` → question `"a b"`;
    - `["mail","--","--context"]`;
    - `["mail","",""]`;
    - `["-h"]` and `["--help"]`;
    - `["mail","-n","5"]`;
    - `["--bogus"]`.
    
    Where the file's loop is ambiguous for a row, the test is a differential: under `AIU_BASHREF=1` on Linux, the bash script runs with the same argv on a scratch tree, and status, stdout and stderr must be equal.
  - `ask_does_not_block_on_open_pipe`: start `ai legacy:ai-ask` (via a written shim) with stdin an open pipe nobody writes to. Do this for the agent list, `mail --context`, and `nosuch hi`. Each exits within 5 s with bash's status.
  - `ask_lists_agents_through_shim`: a scratch `$APP` with `config` (`agents_root=<A>`) and two agents, run through the shim. stdout equals bash's listing for the same tree: a golden, or a differential on Linux.
- [ ] **Step 2:** `cargo test -p ai-app --test ask` fails.
- [ ] **Step 3:** Implement. Wire `AskDeps { default_agents_root, local_time, stderr_tty, now }` from `LegacyEnv` and `io.rs`. `stdin` is `Some(&read_stdin)` unless `stdin_is_tty()`. Return `io::finish(core::ask::run(...))`.
- [ ] **Step 4:** `cargo test -p ai-app` green, the ignore removed from `list_names_ask_commands`, clippy and fmt. On Linux: `scripts/test-linux -p ai-app`.
- [ ] **Step 5:** Commit `feat(app): legacy:ai-ask and agent:ask`.

### Task 5: The shim and the parity harness

**Files:**
- Create:
  - `shims/ai-ask` (mode 0755);
  - `tests/parity/ported.txt` (one line: `ai-ask`);
  - `tests/parity/gates.txt` (one line: `test_ask.sh`);
  - `tests/parity/run`;
  - `scripts/parity` (macOS entry point).
- Modify:
  - `scripts/test-linux`: after the cargo tests, install `python3` if missing, then run `tests/parity/run` with `LC_ALL=C.UTF-8`, as root and as `nobody`, on a full run only;
  - `docs/parity-tests.md` (`test_ask.sh` → "1c-1: green against the shim").

**Interfaces:**
- Consumes: the `ai` binary from Task 4.
- Produces: `tests/parity/run [--ai PATH]`. It:
  1. copies `reference/ai-utils` (without `.git`) to `mktemp -d`;
  2. replaces each script in `ported.txt` with `shims/<script>`;
  3. puts a directory holding `ai` first on `PATH`;
  4. sets `HOME` and `TASKS_DIR` to scratch directories;
  5. runs every `tests/test_*` file (`.py` with `python3 -I`, `.sh` with `bash`), each with a 300 s `timeout`;
  6. prints one line per file, `<file> ok|FAIL (gate)|FAIL`.
  
  It exits 0 only when every file passes. It never writes under `reference/`.

- [ ] **Step 1:** Write `shims/ai-ask`, exactly:
  ```sh
  #!/bin/sh
  AI_SCRIPT_DIR="$(dirname "$(realpath "$0")")" exec ai legacy:ai-ask -- "$@"
  ```
- [ ] **Step 2:** Write `tests/parity/run`. Then `scripts/parity` builds `cargo build -p ai-app` and runs it with `--ai target/debug/ai`.
- [ ] **Step 3:** Run `scripts/parity` on macOS. Expect 15 lines, all `ok`, and `test_ask.sh ok`. If `test_ask.sh` fails, fix the command (Task 4's code), never the test.
- [ ] **Step 4:** Run `scripts/test-linux` with no arguments. Expect the cargo results unchanged, then the parity lines, 15 `ok` as root and 15 as `nobody`.
- [ ] **Step 5:** Commit `feat: ai-ask shim; the bash tests run on a mixed shim tree`.

### Task 6: Roadmap and departures

**Files:** `docs/superpowers/plans/2026-12-05-roadmap.md`

- [ ] **Step 1:** Replace the `phase-1c-cli` row with five rows. Status: 1c-1 done with this slice's evidence (the parity lines, macOS and Linux); the others "to write". Exit criteria:
  - **1c-1. `ai` app, legacy env, `ai-ask` shim:** `test_ask.sh` green against the shim, and the 14 other bash files green on the mixed tree.
  - **1c-2. Queue and run** (`ai-task`, `ai-eval`; `task:sweep`, `task:run`, `task:unblock`, `task:prune-worktrees`, `task:eval`; the production Spawner, `ProposalLauncher`, `Notifier`; the SIGHUP/SIGTERM handler): `test_task_picker.py`, `test_propose_launch.sh` and `test_codex.py`'s black-box half against the shims.
  - **1c-3. Briefs, jobs and agents** (`ai-brief`, `ai-briefs`, `ai-scheduled`, `ai-agent`): `test_operator_routes.py` against the shims.
  - **1c-4. Proposals and history** (`ai-propose`, `ai-history`): `test_propose.sh` and `test_history.sh` against the shims.
  - **1c-5. `ai status`, `ai init`, `ai doctor`, mixed run** (`dtask` with its classification, AGENTS, WORKTREES and the usage-limit pause; `init`): `test_agents_view.sh` and `test_review_views.sh` against the shims; the mixed-run interop test on Linux.
- [ ] **Step 2:** Under a new heading "Phase 1c-1: deliberate departures from bash", record:
  - D6: a non-UTF-8 argument gives status 2;
  - the framework's status 1 on a panic;
  - no `.env`;
  - D3: no DB yet.
  
  Under "Phase 1c-1: carried forward", record:
  - the open tmux question for 1c-2. `test_task_picker.py` asserts on a stubbed `tmux` launch line (`ai-beta-first`, `--runner beta`), while spec §5.2 runs a detached `setsid` child and drops tmux. The 1c-2 plan puts this choice to the user;
  - the white-box files that stay bash-only.
- [ ] **Step 3:** Commit `docs: roadmap splits 1c; 1c-1 done`.
