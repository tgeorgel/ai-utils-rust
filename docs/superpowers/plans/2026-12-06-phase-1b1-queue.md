# Phase 1b-1 — Queue: picker, claim, unblock Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port `ai-task`'s launcher (everything before the agent runs: preconditions, eligibility, selection, the atomic claim, blocked-chain reports, `--dry-run`) and `--unblock` into `core`, proven equal to the bash tool by differential tests against `ai-task` itself.

**Architecture:** New `core` modules over the 1a readers: `queue` (inbox order, dependency location), `worktree` (read-only queries the picker needs), `precondition`, `picker` (eligibility and selection), `sweep` (one launcher invocation, typed outcome) and `unblock`. Everything outside the tree is injected through small traits (tmux sessions, notifications, spawning the run, the clock), so a sweep runs in-process in tests and the bash-compatible implementations live beside them. A new test harness runs the real `ai-task` in a throwaway app directory (stub tmux, stub `notify-send`) on the same fixture tree, and compares stdout, stderr, exit status, the tree afterwards and the spawn request.

**Tech Stack:** Rust ≥ 1.99, the 1a crate (`ai-core`), `chrono`, `rustix` (process group kill), `tempfile`. `git` and `bash` at runtime (as the bash tool). Differential tests: Linux with GNU tools, `AIU_BASHREF=1` (as 1a).

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md` (§2 G0/G2/G3, §3 items 2–5, 8, 12, 13, §5 `picker.rs`, §5.2, §7). Bash reference: `reference/ai-utils/ai-task` lines 95–215, 411–503, 1275–1691; `lib.sh` lines 486–610, 776–816, 905–1040, 1077–1092, 1171–1270, 1680–1763; `CLAUDE.md` "The six gotchas" and "Other things to watch out for".

**Roadmap context:** the roadmap's "phase-1b-engine" is split; this plan is slice 1 of 5 (rows in the roadmap). The run itself (`ai-task --run`, `ai-eval`, outcomes) is slice 2 and consumes `Spawner` and `Claimed` from here.

## Global Constraints

- Same data and same text: directory names, lock files (`.locks/inbox.lock`), status files (`.precondition/<task>`), the run state file (`run/<task>.state`: `task=`, `runner=`, `session=`, `started=` in that order) and every line `ai-task` prints are reproduced byte for byte. A bash quirk that changes which task is claimed or what is printed is reproduced and gets a named test.
- `core` never reads the process working directory or `$PWD`: a task path argument is absolute (the 1c CLI makes it so). It reads `$HOME` only through `Ctx::home`.
- `core` returns typed outcomes; the mapping to an exit status is a separate pure function (`sweep::exit_code`, `unblock::exit_code`). The framework owns exit statuses 1 and 2 for its own errors (spike finding), so nothing here relies on a panic or an `Err` to produce a status.
- Nothing is spawned by `core`'s launcher code: a claim returns a `Claimed`, and the `Spawner` the caller passes starts the run.
- The inbox lock is held only for select + move + run state (gotcha 3); preconditions run before it (§3.13). `INBOX_LOCK_WAIT` is 30 s (bash `INBOX_LOCK_WAIT_SEC=30`).
- Differential comparisons mask local timestamps: in stdout, stderr and files, `\d{4}-\d{2}-\d{2} \d{2}:\d{2}(:\d{2})?` is replaced by `<TS>` before comparing. Absolute paths of the two fixture trees are replaced by `<TREE>`.
- No vendor name outside `crates/core/src/providers/` (CI grep from 1a). Repository is public: synthetic fixtures only.
- All unit tests run on macOS and Linux; differential tests need GNU `find`/`awk`/`timeout` and run under `AIU_BASHREF=1` (Linux CI and `scripts/test-linux`).

## Where Laravel Rust comes in

Not in this slice, by the spec's design (§5, §5.2): `crates/core` holds every rule and has no Laravel types, and the Laravel Rust app in `app/` wraps it.
- The "queue" here is the bash tool's file inbox (`inbox/*.md` under `inbox.lock`), which the bash `ai-task` keeps claiming from during the migration, so it cannot be a Laravel queue.
- A claimed run is a detached process that must outlive the app (§5.2), so it is not a Laravel job either.
- 1c wraps `sweep` and `unblock` as `#[command("task:sweep")]` and `#[command("task:unblock")]`, maps their outcomes to `u8` with `exit_code`, and supplies the real `Spawner`.
- Phase 2 calls `sweep` from the Laravel scheduler every `sweep_interval_min`, and from the UI's Sweep and Unblock buttons.
- Laravel queues (SQLite `database` driver) carry only the short UI jobs (decompose, propose, history, ask).

## Decisions this plan makes

- **Liveness of a previous attempt** is asked of a `Sessions` trait. `TmuxSessions` runs `tmux has-session -t <name>` with the **bare** name, reproducing bash's prefix match (CLAUDE.md lists it as a known defect): the bash black-box test `test_session_check_uses_task_runner` stubs tmux and compares the argument exactly, and it must pass against the 1c shims. Recognising runs started by the new binary (pid in the state file) is slice 2's, behind the same trait.
- **The run id from the spike's proposed spec edit 3 is not decided here.** `run/<task>.state` keeps bash's four fields; slice 2 appends `pid=`/`host=` (spec §5.2) and, if edit 3 is approved, a run id. Nothing in this plan reads past the four fields.
- **Worktree pruning** (`prune_isolated_worktrees`, run by the launcher before the claim) is slice 3. `SweepDeps::prune` is a hook called at the bash position; this plan passes a no-op.
- **`LoadError::Unknown`** gains bash's suffix `(no providers/<r>.sh under <base>)`, `<base>` being the parent of the providers directory, so stderr matches `ai-task`'s.

## Review Focus

- Inbox file names with spaces, a leading dash, or non-ASCII characters (bash is whitespace-safe): picked in mtime order, moved intact, session name sanitised by `tr -c 'A-Za-z0-9_-' '-' | cut -c1-50` (bytes). Pinned in Task 6 (`odd_file_names`).
- Two inbox files with the same mtime to the nanosecond (a `cp -p`, an unpacked archive): order is the path's bytes, as GNU `sort -n`'s last-resort comparison gives. Pinned in Task 2 (`equal_mtime_orders_by_path`).
- A `## Precondition` command that never exits returns exit `124` after `precondition_timeout_sec`; a command that exits while a background child holds its output open (`sleep 100 & echo started`) returns its own status at the deadline (bash's `$(...)` would hang until the child exits). Either way the sweep goes on. Pinned in Task 4 (`background_child_does_not_hang`).
- An auth cooldown marker with a future mtime (clock skew, a copied tree): counts as active, like `find -mmin -N`. Pinned in Task 5 (`future_cooldown_marker_is_active`).
- A task file removed or moved by a human between selection and the move: the claim reports the failed move (bash status 8 → exit 1), panics never, leaves the run state unwritten. Pinned in Task 6 (`task_vanishing_before_move`).

---

### Task 1: Parity inventory and the launcher harness

**Files:**
- Create: `docs/parity-tests.md`
- Create: `crates/core/tests/support/launcher.rs`; Modify: `crates/core/tests/support/mod.rs`
- Test: `crates/core/tests/launcher_smoke.rs`

**Interfaces:**
- Produces: `support::launcher::Fixture::new() -> Fixture` (temp dir holding `tasks/`, `app/` with copies of `reference/ai-utils/{ai-task,lib.sh}`, `app/config`, `app/providers/`, `bin/{tmux,notify-send}` stubs); `Fixture::tasks() -> &Path`; `Fixture::config(&self, text: &str)` (writes `app/config` and returns the same text for the Rust `Config::parse`); `Fixture::provider(&self, runner: &str)` (six no-op functions, as `test_task_picker.py`); `Fixture::task(&self, name: &str, body: &str, mtime_secs: i64) -> PathBuf` (in `inbox/`); `Fixture::bash(&self, args: &[&str], env: &[(&str, &str)]) -> BashRun` with `struct BashRun { stdout, stderr: String, status: i32, tmux_args: Option<Vec<String>>, notifications: Vec<String> }`; `Fixture::snapshot(&self) -> BTreeMap<String, Vec<u8>>` (every file under `tasks/`, relative path → bytes, timestamps masked); `Fixture::clone_tree(&self) -> Fixture` (same tree, same mtimes, for the Rust side); `support::mask(s: &str, tree: &Path) -> String` (Global Constraints rule).
- The tmux stub answers `has-session` with success only when `$3` equals `ACTIVE_SESSION`, and records any other call's arguments, exactly like `tests/test_task_picker.py`.

- [ ] **Step 1:** Write `docs/parity-tests.md`: one row per file in `reference/ai-utils/tests/`, tagged **black-box** (runs a script; runs unchanged against the 1c shims), **white-box** (sources `lib.sh` or cuts a function; ported as Rust tests), **mixed** (both; each test case tagged) or **not ported**, with the slice that owns it. Starting tags: black-box `test_task_picker.py`, `test_propose_launch.sh`, `test_review_views.sh`, `test_operator_routes.py`, `test_ask.sh`, `test_history.sh`, `test_propose.sh`; white-box `test_dependency_locations.py`, `test_worktree.sh`, `test_criteria_lint.sh`, `test_claude_auth.sh`; mixed `test_agents_view.sh`, `test_brief_criteria.py`, `test_codex.py`; `test_dashboard.py` tests `dashboard_view.py`, the curses viewer `dtask -w` execs: black-box, owned by 1c (`ai status --watch`). Check each tag by reading the file; correct it where the reading disagrees.
- [ ] **Step 2: Failing test** `launcher_smoke.rs::bash_dry_run_on_empty_inbox`: fixture with `default_runner=alpha` and provider `alpha`; `bash(&["--dry-run"])` → `status == 1`, `stdout == "runner: automatic\nwould claim: (nothing eligible)\n"`.
- [ ] **Step 3:** Run `scripts/test-linux --test launcher_smoke` → FAIL (`launcher` missing).
- [ ] **Step 4:** Implement the harness. `TASKS_DIR` is passed explicitly; `PATH` = `bin/` first; `HOME` = the temp dir.
- [ ] **Step 5:** Run → PASS on Linux; on macOS → `skipped: AIU_BASHREF unset`.
- [ ] **Step 6:** Commit `test(core): launcher harness and parity inventory`.

### Task 2: Inbox order and dependency location

**Files:** Create `crates/core/src/queue.rs`; Modify `crates/core/src/taskfile.rs`, `crates/core/src/lib.rs`; Test `crates/core/tests/queue.rs`, `crates/core/tests/queue_diff.rs`

**Interfaces:**
- Produces: `queue::inbox_by_age(tree: &Tree) -> Vec<PathBuf>` (regular `*.md` files directly in `inbox/`, symlinks not followed, oldest mtime first, ties by path bytes); `queue::slug_file_in_dir(dir: &Path, suffix: &str, slug: &str) -> bool`; `enum DepLocation { None, Done, Review, Inbox, Run, Backlog, Missing }` with `as_str()` = bash words; `queue::locate_dep_slug(tree: &Tree, slug: &str) -> DepLocation`; `queue::dep_satisfied(tree: &Tree, task: &str /* content */) -> bool`; `struct Blocked { pub task: String /* basename without .md */, pub dep: String, pub loc: DepLocation }`; `queue::blocked_inbox_tasks(tree: &Tree) -> Vec<Blocked>`; `taskfile::awaiting_eval_from_task(c: &str) -> String`.

- [ ] **Step 1: Failing tests** (`queue.rs`):
  - `task_md_parent_waiting_then_running_then_done`: port of `test_dependency_locations.py` (parent `.task.md` in `inbox/` → `loc == Inbox`; moved to `run/` with a result preamble `done/2026-11-12_21-30_<parent>.task.md` → `Run`; moved to `done/` → no entry).
  - `dep_satisfied_requires_done_task_md`: parent only as a result preamble in `done/` while also in `run/` → false; in `review/` → false; `done/<x>_<slug>.task.md` alone → true; no `## Depends-on` → true; `## Depends-on` `parent.md` strips `.md`.
  - `locate_order`: a slug present in both `review/` and `done/` → `Review`; in `backlog-for-review/` only → `Backlog`; nowhere → `Missing`; `""` → `None`.
  - `equal_mtime_orders_by_path`: three files with identical mtimes `b.md`, `a b.md`, `-c.md` → bytewise order `-c.md`, `a b.md`, `b.md`; a non-`.md` file and a subdirectory are skipped.
  - `awaiting_eval_first_token`: `## Awaiting-Eval\nreport.md extra\n` → `"report.md"`; heading then `## Next` → `""`.
- [ ] **Step 2:** Run `cargo test -p ai-core --test queue` → FAIL.
- [ ] **Step 3:** Implement. `dep_satisfied`: `run/`, `review/`, `inbox/` checked with suffix `.md` first (any hit → false), then `done/*_<slug>.task.md` (bash `find -name` glob; the slug is already `[A-Za-z0-9._-]`).
- [ ] **Step 4: Differential tests** (`queue_diff.rs`, `bashref_test!`): over a fixture tree with tasks in every directory, `blocked_inbox_tasks` Rust rows formatted `"{task}\t{dep}\t{loc}\n"` == `call("blocked_inbox_tasks")` stdout; `locate_dep_slug` for 8 slugs == bash.
- [ ] **Step 5:** Run on both OSes → PASS. Commit `feat(core): inbox order and dependency location`.

### Task 3: Read-only worktree queries

**Files:** Create `crates/core/src/worktree.rs`; Test `crates/core/tests/worktree_query.rs`, `crates/core/tests/worktree_query_diff.rs`

**Interfaces:**
- Consumes: `taskfile::{field, task_slug_from_name, project_from_task}`, `project::{canonical_project, project_isolation, project_working_dir_with_home, Isolation}`.
- Produces: `pub const WORKTREE_DIRNAME: &str = ".ai-worktrees"`; `worktree::worktree_slug(name: &str) -> Option<String>` (`task_slug_from_name`, keep `[A-Za-z0-9._-]`, drop one leading `.`, then `git check-ref-format --branch ai/<slug>` must succeed); `worktree_key(task_path: &Path, content: &str) -> Option<String>` (from `## Brief`'s basename, backticks removed, else the task's own name; iterated to a fixed point, at most 3 passes); `worktree_gitdir(wt: &Path) -> Option<PathBuf>`; `worktree_registered(top: &Path, wt: &Path) -> bool`; `worktree_owner(wt: &Path) -> String`; `worktree_dirty(wt: &Path) -> Option<String>` (porcelain lines that are not in `<gitdir>/ai-setup-paths`; `Some` when dirty, and an unreadable status counts as dirty); `worktree_blocker(tree: &Tree, task_path: &Path, home: &Path) -> Option<String>` (the owning slug, or `None`; no git call unless the task has `## Brief` and its canonical project is `worktree`-isolated).

- [ ] **Step 1: Failing tests** (`worktree_query.rs`, each in a fresh `git init` repo under a temp dir):
  - `slug_rules`: `2026-10-29_step-2.md` → `step-2`; `.hidden` → `hidden`; `a..b` → `None` (git refuses `ai/a..b`); `x.lock` → `None`; `"///"` → `None`.
  - `key_from_brief_basename`: `## Brief\n~/tasks/briefs/done/2026-09-12_08-15_big-refactor.md` → `08-15_big-refactor` (`task_slug_from_name` strips one `YYYY-MM-DD_`; the fixed point is reached on the next pass); a task without `## Brief` named `2026-10-29_step-2.md` → `step-2`.
  - `blocker_cases`: shared project → `None` without spawning git (assert via a project whose working directory does not exist); isolated project, worktree registered at `<top>/.ai-worktrees/<key>`, `ai-owner` = `other-task`, an untracked file → `Some("other-task")`; same with the file listed in `ai-setup-paths` → `None`; owner equal to the task's own slug → `None`.
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement; every git call is `git -C <dir> …` with stdin null and stderr discarded.
- [ ] **Step 4: Differential** (`worktree_query_diff.rs`): `worktree_slug`, `worktree_key` and `worktree_blocker` on the Step 1 repos == `call(...)` (exit status and stdout).
- [ ] **Step 5:** Run → PASS. Commit `feat(core): read-only worktree queries`.

### Task 4: Preconditions

**Files:** Create `crates/core/src/precondition.rs`, `crates/core/src/ctx.rs`, `crates/core/src/notify.rs`; Test `crates/core/tests/precondition.rs`, `crates/core/tests/precondition_diff.rs`

**Interfaces:**
- Consumes: `project::{canonical_project, project_working_dir_with_home}`, `taskfile::project_from_task`.
- Produces: `pub struct Ctx { pub tree: Tree, pub cfg: Config, pub providers_dir: Option<PathBuf>, pub home: PathBuf }` (`crate::ctx`); `precondition::has_section(c: &str) -> bool` (a line matching `^## Precondition[[:space:]]*$`); `precondition_lines(c: &str) -> Vec<String>`; `struct Failure { pub command: String, pub exit: i32, pub timed_out_after: Option<u64>, pub tail: Vec<String> }` with `Display` = bash's report (`command: …\nexit: …` + up to 5 tail lines, no final newline); `precondition_check(tree: &Tree, task: &Path, timeout_sec: u64, home: &Path) -> Result<(), Failure>`; `trait Notifier { fn critical(&self, title: &str, body: &str); }` with `NotifySend` (runs `notify-send -u critical <title> <body>` when on `PATH`, else nothing) — `Notifier` lives in `crate::notify`; `refresh_preconditions(ctx: &Ctx, dir: &Path, notify: Option<&dyn Notifier>, now: NaiveDateTime, filter: &dyn Fn(&Path, &str) -> bool, out: &mut dyn Write) -> io::Result<()>` (`filter` = dependency met and runner matching, supplied by Task 5's picker).

- [ ] **Step 1: Failing tests** (`precondition.rs`):
  - `lines_skip_blank_and_comments`: section `\n  # note\nssh host true\n\ntest -f x\n## Next\nignored` → `["ssh host true", "test -f x"]`; heading `## Precondition  ` (trailing spaces) counts; `## Preconditions` does not.
  - `report_format`: failing `echo out; echo err >&2; exit 3` → `exit == 3`, tail holds both lines (stderr merged, as `2>&1`); `Display` == `"command: echo out; echo err >&2; exit 3\nexit: 3\nout\nerr"`.
  - `timeout_reports_124`: `sleep 5` with 1 s → `exit: 124 (timed out after 1s)`.
  - `quirk_exit_124_reads_as_timeout`: `exit 124` → same `timed out` wording (bash tests only the status).
  - `background_child_does_not_hang`: with 1 s, `sleep 100 & echo started` → `Ok` and `sleep 100` → exit `124` (timed out), each within 3 s.
  - `runs_in_project_dir_else_home`: `pwd` failing with `false` after it shows the project's working directory; a project whose directory is missing → home.
  - `refresh_carries_since_and_notifies_once`: port of `test_failing_precondition_waits_without_touching_the_task` minus the claim: first refresh writes `since:`/`checked:`/report, prints `Waiting on precondition: first (1)`, notifies once; second refresh with a later `now` keeps `since`, does not notify; after the condition holds prints `Precondition met, task claimable again: first` and removes the file; a marker whose task left `inbox/` is removed; the task file's bytes never change.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement `precondition_check`: for each line, `bash -c <line>` in its own process group (`process_group(0)`), stdin null, stdout and stderr on **one** pipe, killed as a group at the timeout (status 124); output read until EOF or the kill, trailing newlines stripped, last 5 lines kept. Markers are written to `<dir>/.tmp.XXXXXX` then renamed.
- [ ] **Step 4: Differential** (`precondition_diff.rs`): `precondition_check` on 6 task files (pass, fail, timeout, comment-only section, absent section, project dir) == `call("precondition_check", [file, "1"])` stdout and status.
- [ ] **Step 5:** Run → PASS. Commit `feat(core): preconditions`.

### Task 5: Eligibility and selection

**Files:** Create `crates/core/src/picker.rs`; Modify `crates/core/src/providers/mod.rs` (`LoadError::Unknown`); Test `crates/core/tests/picker.rs`

**Interfaces:**
- Consumes: Tasks 2–4 (`Ctx`, `Notifier`); `providers::load_provider`; `taskfile::runner_from_task`; `config::Config::{auth_cooldown_min, eval_runner, default_runner}`.
- Produces: `trait Sessions { fn is_live(&self, session: &str) -> bool; }` with `TmuxSessions` (bare `tmux has-session -t <name>`, all output discarded, false when tmux is missing); `picker::session_name(runner: &str, task_name: &str) -> String`; `picker::resolve_runner(ctx: &Ctx, runner_flag: Option<&str>, task: Option<&Path>) -> Option<String>`; `picker::runner_available(ctx: &Ctx, runner: &str, now: SystemTime) -> bool`; `picker::grader_available(ctx: &Ctx, content: &str, now: SystemTime) -> bool`; `struct Invocation<'a> { pub runner: Option<&'a str> /* normalised --runner */ }` with `matches(&self, ctx: &Ctx, content: &str) -> bool`; `picker::select_candidate(ctx: &Ctx, inv: &Invocation, precond_dir: &Path, sessions: &dyn Sessions, now: SystemTime, err: &mut dyn Write) -> Option<PathBuf>`.

- [ ] **Step 1: Failing tests** (`picker.rs`; each builds a `Ctx` on a temp tree with providers `alpha`, `beta` written as in Task 1 and `default_runner=alpha`; mtimes set increasing):
  - Ports of `TaskPickerTests` at selection level: `explicit_filter_and_default_fallback`, `cooldown_is_per_candidate`, `session_check_uses_task_runner` (`FakeSessions` live = `{"ai-beta-first"}` → second task), `unknown_provider_does_not_block_others` (stderr contains `unknown runner 'missing'`, file stays), `dependency_and_grader_cooldown_are_preserved`, `parent_result_preamble_does_not_satisfy_running_dependency`.
  - `no_runner_message`: `default_runner` unset, task without `## Runner` → stderr `No runner for '<path>': set ## Runner or default_runner.\n`, skipped.
  - `precondition_marker_skips` and `worktree_blocker_skips`.
  - `future_cooldown_marker_is_active`: marker mtime now + 10 min → unavailable.
  - `cooldown_expiry`: with `auth_cooldown_min=30`, marker 29 min old → unavailable, 31 min old → available. Bash uses `find -mmin -30`; the test stays a minute off the boundary, and Rust compares age < 30 × 60 s.
  - `session_name_rules`: `("beta", "a b/ç")` → `ai-beta-a-b---` (GNU `tr` works on bytes: `ç` is two bytes, so two dashes; macOS `tr` gives one, and the bash reference is the Linux one; the differential test in Task 6 confirms it); a 70-byte task name → its first 50 bytes.
  - `load_error_unknown_message`: `LoadError::Unknown` Display == `load_provider: unknown runner 'x' (no providers/x.sh under <parent of providers dir>)`.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement in the bash order of checks (Notes: `ai-task` 1343–1367). `runner_available`: no marker → true; marker age = `now − mtime` (negative allowed) and the runner is unavailable while age < `auth_cooldown_min × 60 s`. `grader_available`: true unless `## Awaiting-Eval` is non-empty; grader = `eval_runner` else the task's runner; same cooldown rule.
- [ ] **Step 4:** Run → PASS on both OSes. Commit `feat(core): eligibility and selection`.

### Task 6: The sweep: claim, dry run, blocked-chain report

**Files:** Create `crates/core/src/sweep.rs`; Test `crates/core/tests/sweep.rs`, `crates/core/tests/sweep_diff.rs`

**Interfaces:**
- Consumes: Tasks 2–5; `locks::{lock_exclusive, LockError}`, `Tree::inbox_lock`.
- Produces: `struct SweepArgs<'a> { pub runner_flag: Option<&'a str>, pub task: Option<&'a Path> /* absolute */, pub dry_run: bool }`; `struct Claimed { pub task_file: PathBuf /* in run/ */, pub runner: String, pub session: String }`; `trait Spawner { fn spawn(&self, claimed: &Claimed) -> io::Result<()>; }`; `struct SweepDeps<'a> { pub sessions: &'a dyn Sessions, pub notifier: &'a dyn Notifier, pub spawner: &'a dyn Spawner, pub prune: &'a dyn Fn(&mut dyn Write), pub now: fn() -> (SystemTime, NaiveDateTime), pub lock_wait: Duration /* 30 s in production */ }`; `enum SweepOutcome { Claimed(Claimed), SpawnFailed(Claimed), CooldownSkip, LockBusy, DryRun { picked: Option<PathBuf> }, Blocked, NoRunner, NothingEligible, EmptyInbox, Refused /* bash claim statuses 4,7,8,9,10 and an invalid --runner */, BadArgs }`; `sweep::sweep(ctx: &Ctx, args: &SweepArgs, deps: &SweepDeps, out: &mut dyn Write, err: &mut dyn Write) -> SweepOutcome`; `sweep::exit_code(o: &SweepOutcome) -> u8` (`Claimed`, `CooldownSkip`, `LockBusy`, `DryRun{picked: Some(_)}` → 0, everything else → 1); `sweep::report_blocked_chains(ctx, inv, mode: ReportMode /* Full | DeadOnly */, notifier: Option<&dyn Notifier>, out) -> io::Result<()>`; `sweep::write_run_state(tree, task_name, runner, session, now: NaiveDateTime)`.

- [ ] **Step 1: Failing tests** (`sweep.rs`, in-process with fakes: `RecordingSpawner`, `FakeSessions`, `RecordingNotifier`):
  - `automatic_dispatch_records_and_passes_task_runner`: port; `run/first.state` == `task=first\nrunner=beta\nsession=ai-beta-first\nstarted=<TS>\n` (masked), spawner got `("<tree>/run/first.md", "beta", "ai-beta-first")`, stdout ends with the three lines of `ai-task` 1689–1691, printed only after a successful `spawn` (copy them verbatim from the bash source).
  - `named_task_does_not_need_valid_default_and_allows_override`, `named_task_runs_with_a_warning` (stderr `Warning: ## Precondition fails for first.md; running anyway because it was named.` + report indented two spaces), `failing_precondition_waits_and_next_is_claimed`, `dry_run_writes_no_status_file` (status files go to a temp dir that is removed; no notification), `blocked_dependency_is_not_checked`.
  - `explicit_runner_in_cooldown`: `--runner alpha`, marker fresh → stdout `Auth cooldown active for runner 'alpha' (last failure < 30m ago). Skipping.\nRe-authenticate, then run a task manually or: rm <tree>/.auth-cooldown-alpha\n`, `CooldownSkip`, exit 0.
  - `lock_busy`: hold `.locks/inbox.lock` from the test with `lock_exclusive`; sweep with `lock_wait` = 1 s → stdout `Another launcher is holding the inbox lock (waited 1s). Skipping.` (the message prints `lock_wait` in seconds; bash prints its 30), `LockBusy`, exit 0, inbox untouched. Not in the differential table.
  - `nothing_eligible_full_report`: inbox with a task depending on a `review/` parent, one on a missing slug, one on a queued task, one for another runner under `--runner alpha` → stdout equals the bash text block by block (headings from `ai-task` 1477–1511), two `critical` notifications; `report_blocked_chains(DeadOnly)` after a claim prints only the dead and missing blocks and notifies nothing.
  - `cycle_hint`: two tasks waiting on each other → `No runnable root: every task waits on another still-queued task (possible cycle).`
  - `odd_file_names` (Review Focus): `a b.md`, `-x.md`, `ç.md` are claimed in mtime order, moved intact, sessions per `session_name`.
  - `task_vanishing_before_move` (Review Focus): the move is `pub fn claim_move(src: &Path, dest: &Path) -> io::Result<()>`; on a missing `src` it returns `Err` and `sweep` maps that to `Refused` with no state file (test `claim_move` directly, and `sweep` with a named task path that does not exist → stderr `Task file not found: <path>`, exit 1).
  - `spawn_failure`: `FailingSpawner` → `SpawnFailed`, exit 1, the three `started` lines not printed, the task stays in `run/` with its state file (bash under `set -e` stops at a failed `tmux new-session` the same way).
  - `dry_run_with_task_argument`: stderr `--dry-run does not take a task file argument`, `BadArgs`, exit 1.
  - `empty_inbox`: stdout `Usage: ai-task [--runner NAME] [task.md]\nNo .md task file found in <tree>/inbox\n`, exit 1; the launcher still creates `inbox/ run/ done/ review/ .locks/` (bash `mkdir -p`).
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement `sweep` in bash's order (`ai-task` 1277–1675): mkdirs → invocation runner, **only when `--runner` is given** (`resolve_runner` + `load_provider`, its error on stderr → `Refused`; a named task with no `--runner` never loads `default_runner`) → cooldown skip (no task argument only) → preconditions (real dir, or a temp dir for a dry run; named task: warning only) → dry run → `prune` → lock (30 s) → claim (named or selected; dependency check → `Blocked` with stdout `Task blocked: depends on '<dep>' which is not yet in done/.`) → on a claim: `report_blocked_chains(DeadOnly)`, then `deps.spawner.spawn`, then the three lines → `Claimed`; a spawn error → `SpawnFailed`.
- [ ] **Step 4: Differential** (`sweep_diff.rs`, Task 1 harness): a table of ≥ 12 scenarios (every test above that does not need a fake beyond tmux/notify-send, plus `--runner` with an invalid name) runs once through `Fixture::bash` and once through `sweep` on `clone_tree()`; equal after masking: stdout, stderr, exit status, `snapshot()`, and the spawn (bash `tmux_args` contain `new-session -d -s <session>` and `--run <file> --runner <r>`; compare session, file and runner with the `RecordingSpawner`'s).
- [ ] **Step 5:** Run → PASS. Commit `feat(core): launcher sweep and claim`.

### Task 7: Unblock

**Files:** Create `crates/core/src/unblock.rs`; Test `crates/core/tests/unblock.rs` (unit + differential cases in one file, the latter under `bashref_test!`)

**Interfaces:**
- Consumes: `queue::{blocked_inbox_tasks, locate_dep_slug}`, `taskfile::{retries_from_task, set_retries}`, inbox lock.
- Produces: `enum UnblockOutcome { Unblocked { file: PathBuf, old_retries: u32, also: Vec<String> }, NoSlug, NotInReview { location: DepLocation }, Ambiguous(Vec<PathBuf>), LockBusy }`; `unblock::unblock(tree: &Tree, slug: &str, lock_wait: Duration, out: &mut dyn Write, err: &mut dyn Write) -> UnblockOutcome`; `unblock::exit_code(&UnblockOutcome) -> u8` (`Unblocked` → 0, else 1).

- [ ] **Step 1: Failing tests:**
  - `moves_resets_and_lists_dependents`: `review/2026-11-01_p.md` with `## Retries\n3\n`, inbox child depending on `p` → file now `inbox/2026-11-01_p.md`, `## Retries\n0\n`, stdout == `Unblocked: 2026-11-01_p.md\n  review/ → inbox/\n  ## Retries reset: 3 → 0\n  also unblocks:\n  - <child>\nNote: nothing here checked the task file. If the reason it reached\nreview/ is still in it, the next evaluation sends it straight back.\n`.
  - `path_components_stripped`: `../../etc/p.md` → slug `p`.
  - `ambiguous_refused`: two dated `p` files → stderr lists both (`  - <path>` sorted), nothing moves.
  - `lock_busy_resets_retries_anyway` (bash quirk, reproduced): inbox lock held, 1 s wait → stderr `Could not take the inbox lock (waited 1s). Nothing moved.`, `LockBusy`, the file is still in `review/` **with `## Retries` already reset to 0** (bash calls `set_retries` before taking the lock). `unblock` takes `lock_wait: Duration` like `sweep`.
  - `not_in_review_says_where`: slug in `inbox/` → `It is currently in: inbox/`; nowhere → `That slug is nowhere in the pipeline.`; empty → `--unblock requires a task slug.`
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement (bash order: slug, matches, blocked list **before** the move, `set_retries`, move under the inbox lock).
- [ ] **Step 4: Differential:** each case above through `Fixture::bash(&["--unblock", slug])` vs `unblock` on a clone: stdout, stderr, status, snapshot.
- [ ] **Step 5:** Run → PASS. Commit `feat(core): unblock`.

### Task 8: Claim safety with the bash tool, docs

**Files:** Test `crates/core/tests/interop_claim.rs`; Modify `docs/superpowers/plans/2026-12-05-roadmap.md`

- [ ] **Step 1: Test** `bash_and_rust_never_claim_the_same_task` (`bashref_test!`): 40 tasks in one inbox; a bash loop running `ai-task` (stub tmux) and a Rust loop calling `sweep` concurrently until the inbox is empty → every task is in `run/` exactly once, each has one state file, and the union of bash's and Rust's claims has no duplicate and no gap.
- [ ] **Step 2:** Run under `scripts/test-linux` 5 times → PASS every time.
- [ ] **Step 3:** Roadmap: mark the 1b-1 row `done (<date>)` and add the quirks this plan reproduced (bare tmux session name, `exit 124` read as a timeout, equal-mtime order) to the quirks list.
- [ ] **Step 4:** Full gate: `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace` (macOS), `scripts/test-linux` (0 `skipped` lines with `--nocapture`), vendor grep.
- [ ] **Step 5:** Commit `test(core): claim safety against the bash launcher; roadmap`.
