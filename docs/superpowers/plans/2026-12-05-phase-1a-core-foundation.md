# Phase 1a — `core` foundation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The plain-Rust `core` crate's foundation (tree layout, config, every file reader, locks, the provider trait with compiled, shell and stub providers), proven equal to the bash tool by differential tests.

**Architecture:** A Cargo workspace whose first member is `crates/core`, a library with no Laravel dependency. Every reader is a pure function over file content plus a thin path wrapper. The bash tool is pinned as a git submodule at `reference/ai-utils`; a test harness calls its `lib.sh` functions on the same fixture files and asserts byte-equal output and equal exit status.

**Tech Stack:** Rust ≥ 1.99 (edition 2024), `rustix` (flock), `thiserror`, `chrono` (local time), `tempfile` + `pretty_assertions` (dev). GitHub Actions matrix `macos-latest` + `ubuntu-latest`.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md` (§2 G0/G2/G3/G4, §3, §5 `crates/core`, §5.3 provider trait, §7)

## Global Constraints

- Same data: same directory names, file names and lock file names as the bash tool (`reference/ai-utils/lib.sh` lines 15–42). No new directory under the tasks tree.
- Parity over cleanliness: a bash quirk that changes how an existing task file is read is **reproduced**, never fixed (spec §2 anti-goals; bash `CLAUDE.md` gotcha 4 and agent-layer point 6). Every quirk reproduced gets a named test.
- No vendor name (`claude`, `grok`, `codex`, `anthropic`, `xai`, `openai`) outside `crates/core/src/providers/`. CI runs the grep from bash `CLAUDE.md` "Conventions" adapted to `crates/`.
- Repository is public: fixtures are synthetic (no customer, path or domain from a real tree).
- macOS and Linux: all unit tests run on both. Differential tests need GNU tools (the bash tool is Linux-only) and run when `AIU_BASHREF=1`; CI sets it on Linux only.
- Bash function outputs are compared after the transformation their callers apply: `$(...)` strips trailing newlines, so compare `trim_end_matches('\n')` for single-value readers; compare raw stdout for `section_from_task`.

## Review Focus

- A task file with Windows line endings (`\r\n`), as written by some editors on another machine: readers must return what the bash tool returns (some strip `\r`, `project_from_task` does not). Pinned in Task 4.
- A task file that is not valid UTF-8 (a pasted binary snippet): readers must not panic; read bytes lossily. Pinned in Task 4.
- A config line the simple parser does not understand (`export X=1`, `X=$(cmd)`): warn on stderr naming the line, ignore it, never execute it. Pinned in Task 3.
- `TASKS_DIR` pointing to a directory that does not exist yet: every reader returns its "absent" value, nothing is created. Pinned in Task 2.
- A lock file directory missing at first run: `lock_exclusive` creates `.locks/` and the file, like `exec 9>` in bash does. Pinned in Task 7.

---

### Task 1: Workspace, CI, and the bash reference

**Files:**
- Create: `Cargo.toml` (workspace), `crates/core/Cargo.toml`, `crates/core/src/lib.rs`, `.github/workflows/ci.yml`, `rust-toolchain.toml` (`channel = "1.99"` or later stable), `.gitmodules`
- Create: `crates/core/tests/support/mod.rs`, `crates/core/tests/support/bashref.rs`
- Test: `crates/core/tests/bashref_smoke.rs`

**Interfaces:**
- Produces: `support::bashref::call(func: &str, args: &[&str], env: &[(&str, &str)]) -> BashOut` where `struct BashOut { stdout: String, stderr: String, status: i32 }`; `support::bashref::enabled() -> bool` (true when `AIU_BASHREF=1`); macro `bashref_test!` that early-returns (prints `skipped: AIU_BASHREF unset`) when disabled.

- [ ] **Step 0:** Package name `ai-core` (lib `ai_core`), edition 2024; workspace `members = ["crates/*"]`.
- [ ] **Step 1:** `git submodule add git@github.com:bluerocktel/ai-utils.git reference/ai-utils && git -C reference/ai-utils checkout 050ea02`.
- [ ] **Step 2: Write the failing test** `bashref_smoke.rs::task_slug_from_name_roundtrip`: `call("task_slug_from_name", &["2026-08-13_c1-ch01.md"], &[])` → `stdout == "c1-ch01\n"`, `status == 0`.
- [ ] **Step 3:** Run `AIU_BASHREF=1 cargo test -p ai-core --test bashref_smoke` → FAIL (`support` missing).
- [ ] **Step 4:** Implement `call`: `bash -c 'source "$AIU_LIB"; "$@"' _ <func> <args…>` with `AIU_LIB=<workspace>/reference/ai-utils/lib.sh`, env cleared except `PATH`, `HOME`, plus `env`; `TASKS_DIR` defaults to a fresh temp dir if not given.
- [ ] **Step 5:** Run on Linux → PASS; on macOS without the variable → prints skipped, PASS.
- [ ] **Step 6:** CI: matrix macOS/Linux, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace`; Linux job sets `AIU_BASHREF=1` and checks out submodules; a step runs `! grep -rniE '\b(claude|grok|codex|anthropic|xai|openai)\b' crates --include=*.rs | grep -v '^crates/core/src/providers/'`.
- [ ] **Step 7:** Commit `chore: workspace, CI matrix, bash reference harness`.

### Task 2: Tree layout

**Files:** Create `crates/core/src/tree.rs`; Test `crates/core/tests/tree.rs`

**Interfaces:**
- Produces: `pub struct Tree { pub root: PathBuf }` with methods returning `PathBuf`: `inbox() run() done() review() projects() briefs() briefs_done() backlog_review() locks() precondition() done_log() scheduled() sched_state() suggestions() backlog() history()`; `Tree::cooldown_path(&self, runner: &str) -> Option<PathBuf>`; `Tree::agent_memory_path(&self, slug: &str) -> Option<PathBuf>`.

- [ ] **Step 1: Failing tests:**
  - `paths_match_bash_names`: for root `/t`, `inbox()=="/t/inbox"`, `run()=="/t/run"`, `done()=="/t/done"`, `review()=="/t/review"`, `projects()=="/t/projects"`, `briefs()=="/t/briefs"`, `briefs_done()=="/t/briefs/done"`, `backlog_review()=="/t/backlog-for-review"`, `locks()=="/t/.locks"`, `precondition()=="/t/.precondition"`, `done_log()=="/t/DONE.md"`, `scheduled()=="/t/scheduled"`, `sched_state()=="/t/scheduled/.state"`, `suggestions()=="/t/suggestions"`, `backlog()=="/t/backlog"`, `history()=="/t/.history"`.
  - `cooldown_path_normalises`: `" Claude \n"` → `/t/.auth-cooldown-claude`; `""` and `"  "` → `None`.
  - `agent_memory_path_normalises`: `"My-Routine"` → `/t/scheduled/.state/my-routine.memory.md`; `""` → `None`.
  - `nothing_created_for_missing_root`: building every path for a nonexistent root creates nothing on disk.
  - `bashref_cooldown_path` (differential): for inputs `["claude"," Claude ","GROK","a b"]`, Rust == `call("cooldown_path", …, TASKS_DIR=/t)`.
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement (`cooldown_path` strips all whitespace then lowercases, like `tr -d '[:space:]' | tr upper lower`). **Step 4:** Run → PASS on both OSes.
- [ ] **Step 5:** Commit `feat(core): tree layout`.

### Task 3: Config

**Files:** Create `crates/core/src/config.rs`; Test `crates/core/tests/config.rs`, fixtures `crates/core/tests/fixtures/config/*.conf`

**Interfaces:**
- Produces: `pub struct Config { values: BTreeMap<String,String>, pub warnings: Vec<String> }`; `Config::load(path: &Path) -> Config` (missing file → defaults, no warning); `Config::get(&self, key) -> Option<&str>`; typed getters `default_runner() -> Option<String>`, `max_retries() -> u32`, `auth_cooldown_min() -> u64`, `task_timeout_min() -> u64`, `project_lock_wait_min() -> u64`, `test_timeout_min() -> u64`, `precondition_timeout_sec() -> u64`, `review_proposals() -> bool`, `propose_timeout_min() -> u64`, `suggest_enabled() -> bool`, `suggest_max() -> u32`, `brief_timeout_min() -> u64`, `scheduled_enabled() -> bool`, `scheduled_timeout_min() -> u64`, `plan_ahead_max() -> u32`, `agent_memory_lines() -> u32`, `eval_runner() -> Option<String>`, `eval_model() -> Option<String>`, `default_model() -> Option<String>`, `agents_root() -> Option<PathBuf>`, `brain_root() -> PathBuf` (default `$HOME/Brain`), `eval_timeout_min() -> u64`, `iter()`, `agent_mail_to() -> Option<String>`; `pub fn config_path() -> PathBuf` (`$AI_UTILS_CONFIG`, else `~/.config/ai-utils/config`); `pub fn tasks_dir(cfg: &Config) -> PathBuf` (`$TASKS_DIR`, else `tasks_dir` key, else `~/tasks`).

- [ ] **Step 1:** Collect the defaults the bash scripts actually apply: `grep -nE ':=|:-[0-9]' reference/ai-utils/{ai-task,ai-eval,ai-brief,ai-scheduled,ai-propose,dtask}` and record them as a table in a doc comment on `Config`. Where scripts disagree, the table names each and the getter takes the caller's script as an argument (`enum Caller`) — only if such a disagreement is found.
- [ ] **Step 2: Failing tests:**
  - `defaults_when_missing`: no file → `max_retries()==3`, `auth_cooldown_min()==30`, `task_timeout_min()==45`, `project_lock_wait_min()==60`, `test_timeout_min()==20`, `precondition_timeout_sec()==30`, `review_proposals()`, `propose_timeout_min()==10`, `suggest_enabled()`, `suggest_max()==3`, `brief_timeout_min()==45`, `scheduled_enabled()`, `scheduled_timeout_min()==30`, `plan_ahead_max()==5`, `agent_memory_lines()==40`, `default_runner()==None` (values from `config.example`; adjust only if Step 1 shows the scripts differ).
  - `parses_example`: `reference/ai-utils/config.example` → `default_runner()==Some("claude")`, `brain_root()` == `$HOME/Brain` expanded, no warnings.
  - `quotes_and_home`: `a="x y"`, `b='z'`, `c=~/p`, `d=${HOME}/q` → `x y`, `z`, `$HOME/p`, `$HOME/q`.
  - `agent_memory_lines_fallback`: `agent_memory_lines=abc` and `=0` → `40`.
  - `unknown_line_warns_never_executes`: lines `export X=1`, `Y=$(touch /tmp/aiu-pwned)` → two warnings containing the line numbers; `/tmp/aiu-pwned` not created; `Y` absent.
  - `env_overrides`: `TASKS_DIR=/x` beats `tasks_dir=/y`.
- [ ] **Step 3:** Run → FAIL. **Step 4:** Implement a line parser: `#` comments, blanks, `key=value` with key `[A-Za-z_][A-Za-z0-9_]*`, optional surrounding quotes, expansion of `$HOME`, `${HOME}`, leading `~/`; anything else (including `$(`, backticks, `export`) → warning `config:<line>: not understood, ignored`. **Step 5:** Run → PASS.
- [ ] **Step 6:** Commit `feat(core): config loader (no shell execution)`.

### Task 4: Task-file readers

**Files:** Create `crates/core/src/taskfile.rs`; Test `crates/core/tests/taskfile.rs`, `crates/core/tests/taskfile_diff.rs`; fixtures `crates/core/tests/fixtures/tasks/*.md` (synthetic, one quirk per file, plus 3 realistic full tasks)

**Interfaces:**
- Produces (pure, over `&str` content; path wrappers `*_file(path)` read bytes with `String::from_utf8_lossy` and return the absent value on read error):
  - `runner_raw(c) -> String`; `runner_from_task(c, default_runner: Option<&str>) -> Option<String>`
  - `model_from_task(c) -> String`
  - `project_from_task(c) -> String`
  - `depends_on_from_task(c) -> Option<String>`
  - `retries_from_task(c) -> Option<u32>`
  - `field(c, name) -> String` (bash `field_from_task`)
  - `section(c, name) -> String` (bash `section_from_task`, raw lines each ending `\n`)
  - `task_slug_from_name(name) -> String`
  - `set_retries(path, n: u32) -> io::Result<()>` (writes via temp file + rename, like bash)

- [ ] **Step 1: Failing fixed tests** (run on both OSes), each named after the quirk:
  - `runner_prefix_heading_matches`: `"## Runners\nGrok\n"` → `runner_raw=="grok"` (bash `/^## Runner/` is a prefix match).
  - `runner_first_token_lowercased`: `"## Runner\n  Codex extra\n"` → `"codex"`.
  - `runner_any_or_empty_uses_default`: `"## Runner\nany\n"`, `"## Runner\n\n## Model\n"`, no section → `runner_from_task(c, Some("claude"))==Some("claude")`; with `None` → `None`.
  - `runner_whitespace_line_is_empty`: `"## Runner\n   \nclaude\n"` → default (awk prints the blank `$1` and exits).
  - `model_does_not_stop_at_next_heading`: `"## Model\n## Context\nsome text\n"` → `"sometext"` (no `found && /^##/` exit in bash; spaces removed).
  - `model_keeps_brackets`: `"## Model\nclaude-opus-5 [1m]\n"` → `"claude-opus-5[1m]"`.
  - `project_keeps_cr`: `"## Project\r\ndemo\r\n"` → `"demo\r"` (bash does not strip `\r`; differential test confirms).
  - `depends_on_sanitises_and_skips_empty_tokens`: `"## Depends-on\n**\n`2026-09-12_a.md` - why\n"` → `Some("2026-09-12_a.md")`.
  - `retries_first_numeric_line`: `"## Retries\nx\n2\n"` → `Some(2)`; `"## Retries\n## X\n3\n"` → `None`.
  - `field_inline_and_next_line`: `"## Kind: monitor\n"` → `"monitor"`; `"## Kind monitor"` → `"monitor"`; `"## project \nDemo\n"` → `"Demo"`; `"## Project\n\nx\n"` → `""`.
  - `section_concatenates_repeated_headings`: two `## Aliases` sections → both bodies, in order.
  - `section_heading_colon_and_case`: `"## aliases:\n- a\n"` → `"- a\n"`.
  - `non_utf8_does_not_panic`: bytes `b"## Project\n\xff\xfe\n"` → returns without panic.
  - `set_retries_appends_then_replaces`: no section → appends `"\n## Retries\n1\n"`; existing → replaces the line after the heading.
- [ ] **Step 2: Failing differential test** `taskfile_diff.rs::all_fixtures_match_bash`: for every fixture file × reader (`runner_from_task` with `default_runner=claude`, `model_from_task`, `project_from_task`, `depends_on_from_task`, `retries_from_task`, `field_from_task` for `Runner Model Project Kind Schedule Agent Permission Base Branch`, `section_from_task` for `Aliases Relationships Precondition Acceptance Criteria`), Rust output == bash output (comparison rule from Global Constraints) and Rust `None` ⇔ bash status `1` for `runner_from_task`. Also `set_retries` on a copy of each fixture produces a byte-identical file to bash's.
- [ ] **Step 3:** Run → FAIL. **Step 4:** Implement each reader as a line state machine mirroring the awk in `reference/ai-utils/lib.sh` (`runner_from_task` l.70, `field_from_task` l.98, `section_from_task` l.141, `model_from_task` l.389, `project_from_task` l.394, `depends_on_from_task` l.464, `task_slug_from_name` l.486, `retries_from_task` l.733, `set_retries` l.742). "Whitespace" means awk's default field separator (space, tab, newline) for `$1`; `tr -d '[:space:]'` also removes `\r`, `\v`, `\f`.
- [ ] **Step 5:** Run fixed tests on both OSes and the differential test on Linux → PASS.
- [ ] **Step 6:** Commit `feat(core): task-file readers, bash-identical`.

### Task 5: Job and agent readers, schedules

**Files:** Create `crates/core/src/job.rs`; Test `crates/core/tests/job.rs`, `crates/core/tests/job_diff.rs`; fixtures `crates/core/tests/fixtures/jobs/*.md`

**Interfaces:**
- Consumes: `taskfile::field`.
- Produces: `runner_from_job(c, default_runner) -> Option<String>`; `agent_from_job(c) -> Option<String>` (None = plain job); `enum Permission { Read, Propose, Act }`, `permission_from_job(c) -> Result<Permission, InvalidPermission>`; `enum Schedule { Daily, Weekly, WeeklyOn(chrono::Weekday), Monthly, EveryHours(u32) }`, `Schedule::parse(s) -> Option<Schedule>`, `Schedule::period_sec(&self) -> u64`; `enum Due { Due, NotDue }`, `is_due(schedule: &str, last_run: Option<i64>, now: chrono::DateTime<chrono::Local>) -> Result<Due, InvalidSchedule>`; `read_last_run(tree: &Tree, slug) -> Option<i64>` (digits of the first line of `<slug>.run`, like `head -n1 | tr -dc 0-9`); `stamp_job_run(tree, slug, now) -> io::Result<()>`.

- [ ] **Step 1: Failing tests:**
  - `permission_absent_is_propose`, `permission_unknown_is_error` (`## Permission: admin` → `Err`), `permission_case_and_first_token` (`## Permission: ACT now` → `Act`).
  - `agent_sanitised`: `## Agent: Sales_Bot!` → `Some("salesbot")`; absent → `None`.
  - `schedule_grammar`: `every:0h`, `every:h`, `every:2`, `hourly` → invalid; `every:6h` → `EveryHours(6)`; periods `daily 86400`, `weekly 604800`, `monthly 2678400`, `every:6h 21600`.
  - `is_due_thresholds`: never run → Due; daily at 82 799 s → NotDue, 82 800 → Due; weekly 601 199/601 200; every:6h 21 599/21 600; monthly: same month and < 2 419 200 → NotDue, month changed → Due, ≥ 2 419 200 → Due.
  - `is_due_weekday`: `weekly-mon` on a Monday with last run the previous Monday → Due; same Monday → NotDue; Tuesday → NotDue (local time, `now` injected).
  - `invalid_checked_before_state`: invalid schedule with no state → `Err`, not Due.
  - Differential `job_diff.rs`: `runner_from_job`, `agent_from_job`, `permission_from_job` (stdout and status), `schedule_period_sec` over fixtures and schedule strings == bash.
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement (mirror `lib.sh` l.220–330 and `is_due` l.1520; local time via `chrono::Local`, no `date -d`). **Step 4:** Run → PASS. **Step 5:** Commit `feat(core): job readers and schedules`.

### Task 6: Projects

**Files:** Create `crates/core/src/project.rs`; Test `crates/core/tests/project.rs`, `crates/core/tests/project_diff.rs`; fixtures `crates/core/tests/fixtures/projects/` (a `projects/` dir with `demo-proj.md` listing aliases `demo-proj`, `` `demoproj` ``, `demo-project`)

**Interfaces:**
- Consumes: `Tree`, `taskfile::section`.
- Produces: `canonical_project(tree, raw: &str) -> Option<String>` (None only for empty input); `project_working_dir(tree, proj: &str) -> Option<PathBuf>`; `project_relationship_targets(tree, project) -> Vec<(String /*verb*/, String /*alias*/)>`; `project_isolation(tree, proj) -> Result<Isolation, UnknownIsolation>` with `enum Isolation { Shared, Worktree }`.

- [ ] **Step 1: Failing tests:** `canonical_cases` (`demo-proj`→`demo-proj`, `demoproj`→`demo-proj`, `DemoProj`→`demo-proj`, `totally-unknown`→passthrough, `../etc/x`→`x`, `///`→`_unnamed`, `""`→None, missing `projects/` → sanitised passthrough); `working_dir_tilde_and_backticks` (`` `~/Projects/demo/` `` → `$HOME/Projects/demo/`); `relationships_both_arrows` (`- mirror → a: x`, `- content -> b: y`, `(none)` ignored); `isolation_unknown_is_error`. Differential test for `canonical_project`, `project_working_dir`, `project_relationship_targets`, `project_isolation` == bash.
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement (mirror `lib.sh` l.183, 425, 753, 870). **Step 4:** Run → PASS. **Step 5:** Commit `feat(core): project readers`.

### Task 7: Locks, interoperable with bash `flock`

**Files:** Create `crates/core/src/locks.rs`; Test `crates/core/tests/locks.rs`

**Interfaces:**
- Produces: `pub struct LockGuard` (releases on drop); `lock_exclusive(path: &Path, wait: Duration) -> Result<LockGuard, LockError>`; `try_lock(path) -> Result<Option<LockGuard>, io::Error>`; `enum LockError { Timeout, Io(io::Error) }`; `Tree::inbox_lock()`, `Tree::project_lock(canonical)` convenience paths (`.locks/inbox.lock`, `.locks/<canonical>.lock`).

- [ ] **Step 1: Failing tests:**
  - `creates_dir_and_file`: on a fresh tree, `lock_exclusive(tree.project_lock("p"), 1s)` creates `.locks/p.lock`.
  - `second_holder_times_out`: guard held; a thread calling `lock_exclusive(…, 200ms)` → `Err(Timeout)` after ≥ 200 ms; after drop, succeeds.
  - `interop_rust_blocks_bash` (Linux, `AIU_BASHREF=1`): Rust holds the lock; `flock -n <file> true` exits `1`. After drop, exits `0`.
  - `interop_bash_blocks_rust` (Linux): `bash -c 'exec 9>"$1"; flock 9; sleep 2' _ <file> &` then `try_lock` → `None`.
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement with `rustix::fs::flock(fd, FlockOperation::NonBlockingLockExclusive)` polled every 50 ms until the deadline; open with create + write, no truncate needed. **Step 4:** Run → PASS. **Step 5:** Commit `feat(core): flock locks shared with the bash tool`.

### Task 8: Provider trait, shell provider, stub provider

**Files:** Create `crates/core/src/providers/mod.rs`, `crates/core/src/providers/shell.rs`, `crates/core/src/providers/stub.rs`; Test `crates/core/tests/providers.rs`; fixture `crates/core/tests/fixtures/providers/stub.sh` (copy of the stub in `reference/ai-utils/tests/test_propose.sh`)

**Interfaces:**
- Produces:
  ```rust
  pub struct RunRequest { pub prompt: String, pub model: String, pub workdir: Option<PathBuf>, pub timeout: Duration, pub json_out: PathBuf, pub err_out: PathBuf }
  pub struct Caps { pub streaming: bool, pub resume: bool, pub input: bool }
  pub trait Provider: Send + Sync {
      fn name(&self) -> &str;
      fn run(&self, req: &RunRequest) -> io::Result<i32>;      // CLI exit status verbatim; 124 on timeout
      fn json_text(&self, capture: &Path) -> String;
      fn usage_table(&self, capture: &Path) -> String;         // a "## Token Usage" fragment
      fn is_auth_failure(&self, capture: &Path) -> bool;
      fn model_alias(&self, raw: &str) -> String;
      fn preamble_extra(&self, task_file: &Path) -> String;
      fn capabilities(&self) -> Caps { Caps { streaming: false, resume: false, input: false } }
  }
  pub fn load_provider(name: &str, providers_dir: Option<&Path>, cfg: &Config) -> Result<Box<dyn Provider>, LoadError>;
  pub enum LoadError { Empty, InvalidName(String), Unknown(String), MissingFunction { runner: String, function: &'static str }, SourceFailed(String) }
  ```
  Compiled providers (`claude`, `grok`, `codex`) are registered in `load_provider` but **implemented in phase 1b**; in 1a they are absent, so only `shell` and `stub` load.

- [ ] **Step 1: Failing tests:**
  - `name_normalised_and_validated`: `" Stub "` loads as `stub`; `"../x"` → `InvalidName`; `""` → `Empty`; `"nope"` → `Unknown("nope")`.
  - `shell_provider_missing_function_refused`: a `providers/half.sh` defining five of six functions → `MissingFunction { function: "ai_preamble_extra", .. }` (message names the runner and function, like bash `load_provider`).
  - `shell_provider_run_exit_verbatim`: stub `ai_run` exiting `124` → `run()==Ok(124)`; stdout and stderr land in `json_out` and `err_out` separately.
  - `shell_provider_functions_roundtrip`: `json_text`, `usage_table`, `is_auth_failure`, `model_alias`, `preamble_extra` return what the stub prints/returns.
  - `shell_provider_sees_config`: config keys are exported as env vars to each call (stub echoes `$default_model`).
  - `rust_stub_scripted`: `stub::Stub::scripted(vec![Outcome::Exit(0, "{\"result\":\"ok\"}"), Outcome::Exit(124, "")])` returns those in order.
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement `shell.rs`: each method runs `bash -c 'source "$1"; shift; "$@"' _ <file> <fn> <args…>`; `load_provider` checks `declare -F` for all six in one bash call; resolution order: compiled name → `<providers_dir>/<name>.sh` (config key `providers_dir`, default `~/.config/ai-utils/providers`). **Step 4:** Run → PASS. **Step 5:** Commit `feat(core): provider trait, shell and stub providers`.

### Task 9: Phase gate

- [ ] **Step 1:** `cargo test --workspace` green on macOS; `AIU_BASHREF=1 cargo test --workspace` green on Linux; CI green on both.
- [ ] **Step 2:** Vendor grep clean (Task 1 Step 6).
- [ ] **Step 3:** Append to `docs/superpowers/plans/2026-12-05-roadmap.md` the list of bash quirks reproduced (one line each, with its test name), for the phase-1b plan.
- [ ] **Step 4:** Commit `docs: phase 1a done, quirks list`.
