# Phase 1b-5 — Scheduled jobs and the agent layer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port `ai-scheduled` and `ai-agent` into `core`, proven equal to the bash tool. That covers:
- the sweep over `scheduled/*.md`;
- the three kinds: `template`, `monitor` and `planner`;
- the agent layer: permission block, memory ledger and operator routes;
- the read-only `ai-agent` viewer.

It is proven by `tests/test_operator_routes.py` ported case by case, by differential tests of every kind and every view, by prompt goldens taken from `--dry-run --show-prompt`, and by G0 scheduled scenarios.

**Architecture:** a new module `crates/core/src/scheduled/`, one file per responsibility, plus `crates/core/src/agents.rs`:

| File | Bash it ports |
|---|---|
| `scheduled/mod.rs` | config readout (ai-scheduled l.110–147), the sweep (l.928–1042) |
| `scheduled/template.rs` | `job_body`, `render_template_task`, `dispatch_template` (l.149–182, 494–536) |
| `scheduled/agent.rs` | `permission_block`, `agent_memory_block`, `append_agent_memory`, `routes_from_job`, `operator_routes_spec` (l.202–351) |
| `scheduled/routes.rs` | `split_blocks`, `block_field`, `block_body`, `send_operator_message`, `deliver_operator_routes` (l.353–482) |
| `scheduled/monitor.rs` | `cooldown_active`, `show_prompt`, `dispatch_monitor` (l.184–193, 484–492, 538–730) |
| `scheduled/planner.rs` | `dispatch_planner` (l.732–926) |
| `agents.rs` | `agents_dir` (lib.sh l.351–384) and all of `ai-agent` |

`jobs_run` follows the shape of `sweep::sweep` and `brief::decompose`: `(ctx, args, deps, out, err) -> Outcome`, with an `exit_code(&Outcome) -> u8`. The `agents` views take `(ctx, view, …, out, err)` and return their exit status.

**Tech Stack:** Rust ≥ 1.99, `ai-core` (1a–1b-4). No new dependency. At runtime: `bash`, GNU `timeout` (shell providers), and the configured mail command. Differential tests run on Linux with GNU tools and `AIU_BASHREF=1`.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md`:
- §2 "Recurring work" and the non-goal on permissions;
- §3 G0;
- §5 `scheduled.rs`;
- §5.1 (`ai jobs:run`, `ai agent:list|show|validate|publish-plan`; "Output text of the read-only views (`dtask`, `ai-agent`) stays byte-identical");
- §5.2 (scheduler and queues);
- §7 (G0 scenarios, interop).

Bash reference:
- `reference/ai-utils/ai-scheduled` and `ai-agent` (all of both);
- `lib.sh` l.98–140 (`field_from_task`), l.220–300 (job readers, `agent_memory_path`), l.351–384 (`agents_dir`), l.1520–1590 (`is_due`, `stamp_job_run`), l.1599–1678 (`slug_exists`, `write_stub`, `extract_block`);
- `agents/CONTRACT.md`;
- `tests/test_operator_routes.py`;
- `CLAUDE.md`: "The recurring-job engine (`ai-scheduled`)" items 1–9 and "The agent layer" items 1–7.

**Roadmap context:** slice 5 of the 1b split. Row: "`test_operator_routes.py` green; G0 scheduled scenarios green".

## Global Constraints

- **Same data and same text.** These are reproduced byte for byte:
  - every line `ai-scheduled` and `ai-agent` print, on stdout and on stderr;
  - every byte written to `backlog-for-review/`, `inbox/` (automation only), `suggestions/`, `briefs/`, `scheduled/.state/` (`<slug>.run`, `<slug>.snapshot.md`, `<slug>.memory.md`) and `<brain_root>/personal/journal/`;
  - the cooldown marker's presence;
  - every prompt passed to the provider, with its model, working directory, timeout and call env;
  - every mail sent: its arguments and its body;
  - every notification: urgency, title and body.
- **A plain job is untouched.** Every agent-layer behaviour is gated on `## Agent`. A job without it gets:
  - a byte-identical prompt, with no permission block, no PRIOR RUNS section and no OPERATOR ROUTES item;
  - its output never scanned for `===MESSAGE===` or `===BRIEF===`;
  - no memory line.
- **The review gate.** `scheduled/` writes into `inbox/` in one place only: `template.rs`, for a project whose `## Automation` is `auto`. Monitors and planners write to `suggestions/`, routes write to `briefs/`, and neither ever names `inbox/`. A test greps `src/scheduled/` for `inbox` and allows it only in `template.rs` and in the log text `inbox (## Automation: auto — review gate bypassed)`.
- **A run that did not happen stamps nothing.** No `.run`, no snapshot and no memory line after:
  - a cooldown skip;
  - an auth failure, a 124 or an empty answer;
  - a failed send;
  - a `read` planner;
  - a dry run.
- **Hermetic tests.** This engine writes outside `tasks/`. Every fixture therefore sets:
  - `HOME` to the temp root;
  - `brain_root` inside it;
  - `agent_mail_cmd` to the recording mailer of `test_operator_routes.py`;
  - only `@example.test` addresses.

  The differential compares the journal directory and the mail log as well as `tasks/`.
- **`ai-agent` writes nothing.** It makes no agent call and loads no provider. It writes nothing under `tasks/`, under the agents root or anywhere else, `--publish-plan` included, which prints `cp` lines and runs none. A test snapshots both trees before and after all four views.
- **One clock.** `deps.now` is read wherever bash calls `date`:
  - `is_due` and `stamp_job_run`;
  - the template's `%Y-%m-%d` and `%H-%M`;
  - the journal's `%Y-%m-%d`;
  - the memory line's `%Y-%m-%d %H:%M`.

  Tests use the fixed instant of the `date` shim.
- **Unchanged from earlier slices:**
  - stdout and stderr of an agent call are separate files;
  - the auth cooldown is per runner, and here it is the job's runner;
  - `ai_preamble_extra` is not appended;
  - no vendor name outside `providers/`;
  - synthetic fixtures only (public repo);
  - unit tests run on macOS and Linux, differential tests under `AIU_BASHREF=1`;
  - masks are `<TS>`, `<TREE>` and `<SHA>`.

## Where Laravel Rust comes in

**Not in this slice.** Every rule lives in `crates/core`, which has no Laravel types. Due-ness stays in `core` and is not handed to Laravel's scheduler, because `scheduled/.state/<slug>.run` is the file the bash engine reads too. During the cutover either engine may run a job, and each must see the other's stamp (`interop_engines_share_state`, Task 7).
- **1c** adds the console commands:
  - `#[command("jobs:run")]` and the `ai-scheduled` shim, with its flag parsing (`--runner`, `--job`, `--force`, `--dry-run`, `--show-prompt`), including the `--show-prompt is only usable together with --dry-run` refusal;
  - `#[command("agent:list|show|validate|publish-plan")]` and the `ai-agent` shim;
  - the production default agents root;
  - reading `PATH` for the call env.
- **Phase 2:** spec §5.2 says "The Laravel scheduler replaces the cron lines: `task:sweep` every `sweep_interval_min` (default 15), `jobs:run` every minute (`is_due` still decides per job)." That is where Laravel's scheduler comes in. It fires `jobs:run`; `core` still decides which job is due.
- A monitor or planner call can run up to `scheduled_timeout_min`, so it is not a Laravel queue job. The spec keeps queues for "short app jobs started from the UI".
- **Phase 4** (Bots tab) calls `agents::validate` for live **Validate** and `agents::publish_plan` for the **Publish** preview.

## Decisions this plan makes

- **Reuse, after checking.** These already exist and match the bash lines named:
  - `taskfile::field` (`field_from_task`);
  - `job::{runner_from_job, agent_from_job, permission_from_job, Schedule, is_due, read_last_run, stamp_job_run}`;
  - `tree::{cooldown_path, agent_memory_path, sched_state}`;
  - `suggest::{write_stub, slug_exists}`, with `write_stub`'s `log_prefix` set to `"ai-scheduled: "` (bash `STUB_LOG_PREFIX`) and no `allowed` list;
  - `providers::load_provider`, `notify::Notifier`.

  These are **not** reused, because bash differs here:
  - **No `canonical_project`.** The project is `field_from_task Project | awk '{print $1}'`, raw, used for the `Automation` lookup, the rendered `## Project` and the planner's context.
  - **The model is the job's `## Model`** passed to `ai_model_alias`. There is no `default_model` step.
  - **The cooldown is set on auth and never cleared** after a good call. `ai-brief` clears it; this engine does not.
- **Two block readers, kept apart.** `extract_block` (snapshot, signal, report, the monitor's stub) and `split_blocks` (message, brief) match the start marker as a whole line (`$0 == start`). The planner's splitter matches it as a prefix (`/^===SUGGESTION===/`), and so does `suggest.rs`'s splitter, which the planner reuses.
- **Memory slugs are cleaned three ways.** The monitor uses `basename … | tr -cd '[:alnum:]-'`. The planner uses `tr -cd '[:alnum:]-'` with no `basename`. `write_stub` does its own. Each is ported from its own line.
- **Raw config values where bash uses them as text.**
  - `scheduled_timeout_min` and `plan_ahead_max` are printed raw, in log lines and in the planner prompt.
  - Add `Config::scheduled_timeout_min_raw()` and `Config::plan_ahead_max_raw()`, as `suggest_max_raw` did.
  - A non-numeric `plan_ahead_max` never caps: bash's `[ -ge ]` fails. Its `integer expression expected` stderr line is not reproduced (departure).
  - A non-numeric `scheduled_timeout_min` uses `Config::scheduled_timeout_min()`'s number. Bash's arithmetic reads it as a variable name (departure).
  - `agent_messages_max` and `agent_briefs_max` fall back as bash does: empty or non-digit gives 3 and 2.
- **`set -e` is off inside the agentic kinds.**
  - `( dispatch_monitor … ) || log …` puts the whole subshell in a `||` list, so a failed write inside a monitor or planner prints the tool's message and the run carries on.
  - The `monitor dispatch failed (exit N) — no state write` line appears only when the subshell's last command fails, which is `stamp_job_run`.
  - The template kind and the main loop run with `set -e` live. A failed `mkdir -p` or render ends the sweep (`Aborted { message, status }`).
  - Each site is measured against bash and pinned. Failures that only a non-root user can hit go into `scripts/test-linux`'s non-root pass.
  - Rust prints its own one-line error where bash prints the tool's message (the 1b-3/1b-4 departure family).
- **The call env carries `PATH`.** Bash exports `PATH="$HOME/.local/bin:$PATH"` before anything else, so both the provider call and the mail command see it. `JobsDeps::path` is the inherited `PATH` (`core` reads no env). The call env and the mail command get `<home>/.local/bin:<path>`.
- **The mail command is a process, not a trait.** `routes::send_operator_message(cmd, reply_to, to, subject, body, path) -> bool` spawns `agent_mail_cmd`:
  - arguments `-s <subject> [-S reply-to=<r>] -. <to>`;
  - the body plus `\n` on stdin;
  - stdout and stderr discarded;
  - success is exit 0;
  - a spawn error is a failed send, as bash's 127 is.

  Tests point it at the recording script, so no test can reach a real relay.
- **Kinds arrive task by task.** `Kind` holds `Template` in Task 1, gains `Monitor` in Task 4 and `Planner` in Task 5. Until a kind exists, no test uses it.
- **The agents root is passed in.** `agents::agents_dir(cfg, default_root, err)` resolves `agents_root` verbatim, with no existence fallback: a warning on stderr, and the path is still returned. Otherwise it uses `default_root`, which the caller chooses (1c decides the production one). The `--validate` label is `agents` unless `agents_root` is set, in which case it is the resolved path.
- **Listings in byte order.** `agent_dirs` and `routine_files` sort under the C locale in tests. Rust sorts bytes; a production `LANG` may order differently, as recorded in 1b-4. `routine_files` is `find -type f -name '*.md'`, so dotfiles are included and symlinks excluded. `AGENT.md` must be a regular file.
- **Prompt texts are generated from the bash source,** as `brief/prompt.rs` does. The monitor and planner prompts, the stub spec, the three permission rules, the PRIOR RUNS heading and the OPERATOR ROUTES texts are each evaluated by bash with a sentinel per interpolation, then split. The test derives them from the reference again and compares. Nothing is retyped from this plan.
- **"Green" means ported case by case.** Each of the thirteen `test_operator_routes.py` tests names its Rust test in `docs/parity-tests.md`. The Python file itself runs against the shims in 1c.

## Review Focus

- **Odd job slugs.** `Watch.md`, `my job.md`, `x.y.md`, a dotfile `.hidden.md`, a directory named `d.md`, an unreadable job file, and a non-`.md` file with `## Kind:`. Expected:
  - `.run` and the snapshot use the raw slug, while the memory path lowercases it and strips its whitespace;
  - the glob skips the directory and dotfiles, as `nullglob` without `dotglob` does;
  - an unreadable file is a plain job that is skipped as missing `## Kind`;
  - the stray file is named in the `WARNING:` line.

  Pinned in Task 1 (`sweep_matches_bash`) and Task 4 (`monitor_matches_bash`).
- **Odd agent answers.** A CRLF answer (no `===SNAPSHOT===` line matches, so the previous snapshot is kept and the signal is "no"), `===SIGNAL===` with ` YES \n`, a report with no END, two `===SNAPSHOT===` blocks (the first wins), `NONE` with trailing spaces (not `-x`, so it is parsed as stubs), and a second signal on the same day (the journal file is overwritten). Expected: bash's files and lines. Pinned in Task 4 and Task 5.
- **Hostile names from the model.** These brief slugs: `../../inbox/evil.md`, `.hidden`, `x.md`, `x-brief`, an empty slug, a slug already in `briefs/done/`, and the same slug twice. Stub slugs `../x` and an existing slug. Expected:
  - every write lands directly in `briefs/` or `suggestions/`;
  - names are reduced as bash reduces them;
  - nothing is ever overwritten;
  - `inbox/` never exists.

  Pinned in Task 3 (`routes_match_bash`) and Task 4.
- **A send that fails after an earlier one went out.** Message 1 is sent and message 2 fails. Expected: the run is inconclusive. Message 1 is not recorded anywhere (no memory line, no snapshot, no `.run`), so the next run sends it again, as bash does. No brief is written. Pinned in Task 3 and Task 4.
- **Two runners, one paused.** Runner A's cooldown is active, and the sweep holds a template on A, a monitor on A and a monitor on B. Expected:
  - the template renders;
  - A's monitor logs the skip and stamps nothing;
  - B's monitor runs;
  - an auth failure on B sets B's marker only, and a good call on A never removes A's.

  Pinned in Task 4 (`monitor_matches_bash`) and Task 7 (`g0_auth_pauses_one_runner`).

---

### Task 1: The sweep, job resolution and the template kind

**Files:**
- Create: `crates/core/src/scheduled/mod.rs`, `crates/core/src/scheduled/template.rs`, `crates/core/tests/support/sched.rs`
- Modify: `crates/core/src/lib.rs`, `crates/core/src/config.rs` (two `_raw` accessors), `crates/core/tests/support/mod.rs`
- Test: `crates/core/tests/scheduled.rs`, `crates/core/tests/scheduled_diff.rs`

**Interfaces:**
- `scheduled::Settings` holds the readout of l.110–141 from `Config`:
  - `timeout_min: u64`, `timeout_min_raw: String`;
  - `plan_ahead_max_raw: String`;
  - `memory_lines: u32`;
  - `brain_root: PathBuf`;
  - `mail_to: Option<String>`, `mail_reply_to: Option<String>`, `mail_cmd: String`;
  - `messages_max: u64`, `briefs_max: u64`.

  It is built by `Settings::from_config(cfg: &Config) -> Settings`.
- `scheduled::JobsArgs<'a> { runner_flag: Option<&'a str>, job_filter: Option<&'a str>, force: bool, dry_run: bool, show_prompt: bool }`.
- `scheduled::JobsDeps<'a> { notifier: &'a dyn Notifier, now: &'a dyn Fn() -> DateTime<FixedOffset>, path: Option<&'a OsStr> }`.
- `scheduled::jobs_run(ctx: &Ctx, args: &JobsArgs, deps: &JobsDeps, out: &mut dyn Write, err: &mut dyn Write) -> JobsOutcome`, where:

  ```rust
  pub enum JobsOutcome { Swept, Disabled, Aborted { message: String, status: u8 } }
  ```

  `scheduled::exit_code(&JobsOutcome) -> u8` maps `Swept` and `Disabled` to 0.
- `scheduled::ResolvedJob { path: PathBuf, slug: String, project: Option<String>, runner: String, model_raw: String, agent: Option<String>, perm: Option<Permission> }` is what the loop resolves per job and hands to each kind's `dispatch`.
- `template::job_body(c: &[u8]) -> Vec<u8>` ports the awk that drops the leading run of `## (Kind|Schedule|Project|Model|Runner|Agent|Permission|Routes)` headers and blank lines.
- The loop follows l.928–1040 in order:
  - `scheduled_enabled` is checked first, with no output;
  - an absent `scheduled/` exits 0;
  - the stray warning comes before the job list;
  - per job: the `--job` filter, then kind, schedule, project, model, agent, the permission hard skip, the runner (the `--runner` flag gets `tr -d '[:space:]'` and lowercase), the missing or unknown kind, the provider check (a load failure prints only the skip line), due-ness (`--force` skips it; 2 is a skip line; 1 is silent);
  - then the dispatch.
- [ ] **Step 1: Failing tests** in `scheduled.rs` (Rust only):
  - `job_body_strips_header_run_only`: headers after the first body line stay.
  - `template_renders_project_runner_body`: `## Project\nx\n\n## Runner\nfake\n\n<body>`. Without a project, the file starts at `## Runner`.
  - `template_minute_name_on_collision`: a second render the same day is named `<date>_<slug>-HH-MM.md`.
  - `automation_auto_goes_to_inbox`: the only test in this slice where `inbox/` may exist.
  - `scheduled_module_names_inbox_only_in_template`: the grep guard of Global Constraints.
- [ ] **Step 2: Failing differential test** `sweep_matches_bash` in `scheduled_diff.rs`.
  - Each case runs bash `ai-scheduled` and Rust's `jobs_run` on twin trees. It compares stdout, stderr, exit status, notifications and a snapshot of `tasks/` and the journal dir.
  - Cases:
    - an empty and an absent `scheduled/`;
    - `scheduled_enabled=0` (and `false`, which is on);
    - a due daily template, then a second sweep at the same instant (not due, silent);
    - `--force` on a not-due job;
    - `--dry-run` (the `WOULD render` line, nothing written);
    - `--job` matching and not matching;
    - `--runner ' Fake '`;
    - an agent template, which gets ` (agent 'x')` in the log line;
    - an unrecognised `## Permission` on an agent job;
    - no `## Runner` and no `default_runner`;
    - a runner with no provider;
    - a missing `## Kind`, and `## Kind: bogus`;
    - `## Schedule: every:0h`, and none at all;
    - `Automation: AUTO` in the project file;
    - the stray `dirty-git-trees` file;
    - the Review Focus slugs (`Watch.md`, `my job.md`, `.hidden.md`, a directory `d.md`, an unreadable file: non-root only).
  - One `set -e` stop: `backlog-for-review/` not creatable (a file in its place). Bash exits 1 mid-sweep and later jobs never run.
- [ ] **Step 3:** Run `cargo test -p ai-core --test scheduled` and `scripts/test-linux --test scheduled_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run both again, then the whole suite on both platforms. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): scheduled sweep and template kind`.

### Task 2: Agent-layer texts and the memory ledger

**Files:**
- Create: `crates/core/src/scheduled/agent.rs`
- Test: `crates/core/tests/scheduled_agent.rs`, `crates/core/tests/scheduled_agent_diff.rs`

**Interfaces:**
- `agent::permission_block(agent: Option<&str>, perm: Option<Permission>) -> String` is empty when there is no agent. Otherwise it is `\n\n` plus the contract text.
- `agent::agent_memory_block(tree: &Tree, slug: &str, agent: Option<&str>, lines: u32) -> String`:
  - it is empty when there is no agent, or when `agent_memory_path` refuses the slug;
  - an absent or whitespace-only ledger gives `(none - this routine has no memory yet)`;
  - otherwise it is `tail -n lines` with trailing newlines stripped.
- `agent::append_agent_memory(tree: &Tree, slug: &str, perm: Permission, signal: &str, outcome: &str, lines: u32, now: DateTime<FixedOffset>) -> io::Result<()>`:
  - it appends `YYYY-MM-DD HH:MM | perm=… | signal=… | <outcome or nothing>\n`;
  - then it trims to the last `lines` lines through a sibling temp file;
  - when `agent_memory_path` refuses the slug, it writes nothing and returns `Ok`.
- `agent::routes_from_job(c: &[u8]) -> Vec<Route>`, with `enum Route { Message, Brief }`:
  - the `## Routes` field, `,` turned into a space, lowercased;
  - split on whitespace, keeping `message` and `brief`, sorted and deduplicated.
- `agent::operator_routes_spec(agent: Option<&str>, perm: Option<Permission>, routes: &[Route], settings: &Settings) -> String`.
- [ ] **Step 1: Failing tests** in `scheduled_agent.rs`:
  - `plain_job_gets_no_bytes`: all three texts are empty without an agent.
  - `memory_trimmed_to_bound`: 45 appends with `lines=40` leave 40 lines, the newest last.
  - `memory_lines_zero_or_junk_is_40`: through `Settings`.
  - `routes_parse_case_commas_unknown`: `Message, BRIEF, bogus,brief` gives `[Brief, Message]`.
- [ ] **Step 2: Failing differential test** `agent_texts_match_bash` in `scheduled_agent_diff.rs`.
  - It sources `lib.sh` plus the six function definitions cut from `ai-scheduled` by name (`awk` from `^name() {` to the next `^}`). It sets the globals they read (`AGENT_MEMORY_LINES`, `AGENT_MAIL_TO`, the two caps, `SCHED_STATE_DIR`).
  - It compares each function's output with Rust's over a matrix:
    - permission read, propose, act and none;
    - routes none, message, brief and both;
    - mail configured or not, with caps 3/2 and 1/1;
    - memory absent, blank and 45 lines.
  - The prompt-level comparison is Task 4's.
- [ ] **Step 3:** Run `cargo test -p ai-core --test scheduled_agent` and `scripts/test-linux --test scheduled_agent_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement. The texts are generated from the bash source (Decisions).
- [ ] **Step 5:** Run both again. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): agent-layer texts and memory ledger`.

### Task 3: Operator routes delivery

**Files:**
- Create: `crates/core/src/scheduled/routes.rs`
- Test: `crates/core/tests/scheduled_routes.rs`, `crates/core/tests/scheduled_routes_diff.rs`

**Interfaces:**
- `routes::split_blocks(text: &[u8], start: &str) -> Vec<Vec<u8>>`: whole-line start marker, an `===END===` prefix ends the block, and an unterminated block is kept.
- `routes::block_field(block: &[u8], key: &str) -> String` and `routes::block_body(block: &[u8]) -> Vec<u8>` (l.364–365).
- `routes::send_operator_message(settings: &Settings, subject: &str, body: &[u8], path: Option<&OsStr>) -> bool` (Decisions).
- `routes::deliver_operator_routes(ctx: &Ctx, settings: &Settings, slug: &str, agent: &str, perm: Permission, routes: &[Route], text: &[u8], deps: &JobsDeps, out: &mut dyn Write) -> Result<Option<String>, ()>`:
  - `Err(())` is bash's `return 1`, a failed send;
  - `Ok(outcome)` is `ROUTES_OUTCOME` (`messages=N`, `briefs=a,b`, both joined by `, `, or `None`).

  It works in this order:
  1. the read refusal;
  2. the two "no route" refusal lines;
  3. the messages, with their checks in bash's order (no `agent_mail_to`, the cap, then an empty subject or body), the subject cut to 200 bytes after `tr -d '\r'`, and the `[agent] ` prefix;
  4. the briefs: the name reduced by `basename`, `tr -cd 'A-Za-z0-9._-'`, then the leading dots, `.md` and `-brief` stripped; refused if it exists in `briefs/` or `briefs/done/`; written through a hidden temp file `.<name>.XXXXXX` in `briefs/`, then renamed;
  5. the one `new brief` notification.
- [ ] **Step 1: Failing tests** in `scheduled_routes.rs`:
  - `split_blocks_whole_line_marker`: ` ===BRIEF===` and `===BRIEF=== x` do not open a block.
  - `brief_names_reduced`, over the Review Focus names.
  - `send_failure_after_first_message`: message 1 is sent, message 2 fails. The result is `Err`, no brief is written and the mail log holds one call.
  - `spawn_error_is_failed_send`: `agent_mail_cmd` names a missing binary.
- [ ] **Step 2: Failing differential test** `routes_match_bash` in `scheduled_routes_diff.rs`.
  - It sources the four functions plus `deliver_operator_routes` (and `log`, `notify`) as Task 2 does, with the recording mailer.
  - It compares stdout, the return status, `ROUTES_OUTCOME`, the mail log (args and body), notifications and `briefs/`.
  - Cases:
    - the read refusal (with and without blocks);
    - each "no route" line;
    - no `agent_mail_to`;
    - caps 1/1 with two of each;
    - an empty subject; a whitespace-only body;
    - a CR in the subject; a 250-byte subject;
    - the hostile brief names;
    - an existing brief in `briefs/` and in `briefs/done/`;
    - the same slug twice;
    - a failed send (`MAIL_EXIT=1`);
    - the send failing after the first message.
- [ ] **Step 3:** Run `cargo test -p ai-core --test scheduled_routes` and `scripts/test-linux --test scheduled_routes_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run both again. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): operator routes delivery`.

### Task 4: The monitor kind and `test_operator_routes.py`

**Files:**
- Create: `crates/core/src/scheduled/monitor.rs`
- Modify: `crates/core/src/scheduled/mod.rs` (`Kind::Monitor`)
- Test: `crates/core/tests/scheduled_monitor.rs`, `crates/core/tests/scheduled_monitor_diff.rs`, `crates/core/tests/operator_routes.rs`

**Interfaces:**
- `monitor::dispatch(ctx: &Ctx, settings: &Settings, job: &ResolvedJob, args: &JobsArgs, deps: &JobsDeps, out: &mut dyn Write, err: &mut dyn Write) -> DispatchStatus`.
  - `ResolvedJob` is Task 1's.
  - `DispatchStatus` is `Ok`, or `Failed(i32)` for the subshell's non-zero status, which the loop turns into `monitor dispatch failed (exit N) — no state write`.
- The flow follows l.549–729 in order:
  1. the cooldown skip;
  2. the previous snapshot or `(none — this is the first run of this monitor)`;
  3. the stub spec: the read suppression line comes first, then the project, then no project;
  4. the prompt;
  5. the dry run, with `show_prompt`;
  6. the call: workdir `None`, timeout `timeout_min * 60`, env `PATH`;
  7. auth (marker, notification), then 124 or empty (a log line each, nothing written);
  8. routes, for agents only (`Err` returns early, stamping nothing);
  9. the snapshot, refreshed or kept;
  10. the signal; on yes: the report to `<brain_root>/personal/journal/monitor-<slug>-<date>.md`, the stub through `write_stub`, then the notification only when a report was written;
  11. the memory line (agents only);
  12. the stamp.
- [ ] **Step 1: Failing tests** in `operator_routes.rs`.
  - These are the thirteen `test_operator_routes.py` tests, named after them (`test_routes_offered_only_to_agent_routines_above_read`, …, `test_unconfigured_mail_refuses_message_but_writes_brief`).
  - They run Rust's `jobs_run` with `force: true` through the same `fake` provider and recording mailer.
  - Each asserts what the Python test asserts.
- [ ] **Step 2: Failing tests** in `scheduled_monitor.rs`:
  - `read_monitor_never_sees_stub_template`: a `read` monitor with a project.
  - `failed_send_stamps_nothing`.
  - `cooldown_untouched_by_good_call`.
  - `memory_only_on_conclusive_run`: auth, 124, empty and dry run append nothing.
- [ ] **Step 3: Failing differential tests** in `scheduled_monitor_diff.rs`.
  - `monitor_prompt_matches_bash`: `--dry-run --show-prompt` output, compared byte for byte, over a matrix:
    - plain or agent;
    - permission read, propose or act;
    - routes none, message, brief or both;
    - with or without a project;
    - mail configured or not;
    - memory absent or present;
    - a snapshot present;
    - a body holding `$HOME`, `` ` ``, `"` and three trailing blank lines.

    The plain-job case is the byte-identity gate.
  - `monitor_matches_bash`, a full sweep with `--force`. It compares stdout, stderr, status, notifications, the recorded calls (prompt, args, env), the mail log, and `tasks/` plus the journal. Cases:
    - first run; no signal; a signal with report and stub; a signal with no report;
    - a stub refused by `slug_exists`;
    - auth; 124; empty;
    - a cooldown set and lapsed;
    - the CRLF answer; ` YES `; two snapshot blocks; a second signal on the same day;
    - `Watch.md`;
    - the routes cases of Task 3 through the whole run;
    - the Review Focus "two runners, one paused" sweep.
  - Measured `set -e`-off sites, non-root only:
    - the journal dir not creatable (the log line still says `report →`);
    - `.state/` not writable, so the stamp fails, giving the `monitor dispatch failed (exit 1)` line.
- [ ] **Step 4:** Run `cargo test -p ai-core --test operator_routes --test scheduled_monitor` and `scripts/test-linux --test scheduled_monitor_diff`. Expected: FAIL.
- [ ] **Step 5:** Implement. Add the non-root cases to `scripts/test-linux`'s non-root pass.
- [ ] **Step 6:** Run all again, then the whole suite on both platforms. Expected: PASS.
- [ ] **Step 7:** Commit `feat(core): monitor kind and operator routes`.

### Task 5: The planner kind

**Files:**
- Create: `crates/core/src/scheduled/planner.rs`
- Modify: `crates/core/src/scheduled/mod.rs` (`Kind::Planner`)
- Test: `crates/core/tests/scheduled_planner.rs`, `crates/core/tests/scheduled_planner_diff.rs`

**Interfaces:**
- `planner::dispatch(...)` has the same signature as `monitor::dispatch`.
- The flow follows l.749–925 in order:
  1. the `read` skip, before the cooldown;
  2. the cooldown;
  3. the four contexts:
     - `done/*.md` by mtime, newest 15 (`ls -t`: ties keep `ls`'s name order), filename plus the `## Summary` awk;
     - the job's project file, or every `projects/*.md` in glob order;
     - the queue listing over `inbox`, `backlog`, `backlog-for-review`, `suggestions`, `run`, in that order;
     - `review/`;
  4. the prompt;
  5. the dry run;
  6. the call;
  7. auth, then 124 or empty;
  8. a `NONE` line (`grep -qx`): a log line, memory `no | nothing`, the stamp;
  9. the stub split (prefix marker, through `suggest.rs`'s splitter), the cap, `write_stub` per stub, the summary line, the notification when one or more stubs were written;
  10. memory;
  11. the stamp.
- [ ] **Step 1: Failing tests** in `scheduled_planner.rs`:
  - `read_planner_skips_before_call`: no call, no `.run`.
  - `cap_counts_written_not_parsed`: with `plan_ahead_max=2` and four stubs where the second is refused, three are attempted, two are written and the line says `2 suggestion(s), 2 skipped (cap 2)`.
  - `none_is_a_successful_run`.
- [ ] **Step 2: Failing differential tests** in `scheduled_planner_diff.rs`:
  - `planner_prompt_matches_bash`: `--dry-run --show-prompt` over plain or agent; project or none; an empty tree; 20 done files with mixed Summary sections and equal mtimes; every queue populated; `review/` populated; memory present.
  - `planner_matches_bash`, a full sweep. Cases:
    - `NONE`; `NONE ` with a trailing space;
    - three stubs; stubs over the cap; a refused stub; a stub slug `../x`;
    - auth; 124; empty;
    - a `read` agent;
    - `plan_ahead_max=abc` (never capped; bash's `[` stderr line masked as a recorded departure).
- [ ] **Step 3:** Run `cargo test -p ai-core --test scheduled_planner` and `scripts/test-linux --test scheduled_planner_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run both again, then the whole suite on both platforms. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): planner kind`.

### Task 6: The `ai-agent` views

**Files:**
- Create: `crates/core/src/agents.rs`
- Modify: `crates/core/src/lib.rs`
- Test: `crates/core/tests/agents.rs`, `crates/core/tests/agents_diff.rs`

**Interfaces:**
- `agents::agents_dir(cfg: &Config, default_root: &Path, err: &mut dyn Write) -> AgentsView`, where `AgentsView { root: PathBuf, label: String }`. An explicit `agents_root` has its trailing `/` stripped. When it is not a directory, the function prints `agents_dir: agents_root is set but '<root>' is not a directory` and still returns the path.
- `agents::list(ctx: &Ctx, view: &AgentsView, out: &mut dyn Write) -> u8` uses the `%-20s %-26s %-9s %-12s %-8s %s` table. It prints `(no agents defined)` or `(no routines defined)`, and `?` for an unparseable field.
- `agents::show(ctx: &Ctx, view: &AgentsView, slug: &str, out: &mut dyn Write, err: &mut dyn Write) -> u8` prints the charter header lines, then the routine file verbatim (bytes). An unknown slug prints `ai-agent: no routine with slug '<slug>'` on stderr and returns 1.
- `agents::validate(ctx: &Ctx, view: &AgentsView, out: &mut dyn Write) -> u8` gives one `OK:` or `ERROR:` line per charter and per routine, with the errors joined by `; ` in bash's order (l.201–293), and returns 1 if any failed.
  - The schedule check calls `job::is_due` with the slug and the whitespace-stripped schedule, and only `InvalidSchedule` is an error.
  - The runner check is `<providers_dir>/<runner>.sh`.
- `agents::publish_plan(ctx: &Ctx, view: &AgentsView, slug: Option<&str>, out: &mut dyn Write) -> u8`: the five header lines, a `cp '<routine>' '<scheduled>/<slug>.md'` per routine (overwrite noted), and the two "no routine" endings.
- [ ] **Step 1: Failing tests** in `agents.rs`:
  - `views_write_nothing`: snapshots of `tasks/` and the agents root are equal before and after all four views, over every fixture below.
  - `explicit_root_has_no_fallback`: `agents_root` names a missing directory, the default root holds agents, and `list` prints `(no agents defined)` plus the warning.
  - `contract_example_validates`: the worked example in `reference/ai-utils/agents/CONTRACT.md` (the charter and routine blocks), cut out at test time and validated OK.
- [ ] **Step 2: Failing differential test** `agents_match_bash` in `agents_diff.rs`. It runs bash `ai-agent` in each mode against twin fixtures and compares stdout, stderr and exit status. Fixtures:
  - no agents root; an empty one;
  - the CONTRACT example;
  - two agents with three routines, one of them published;
  - a dotfile routine; a symlinked `AGENT.md` (not an agent);
  - every `--validate` error:
    - missing Domain or Sources;
    - a bad ceiling;
    - a slug outside `[a-z0-9-]`;
    - a bad kind; an invalid schedule;
    - a missing Agent; an Agent naming another directory;
    - a bad permission; a permission over the ceiling;
    - an unknown project; an unknown runner;
    - a duplicate slug across agents;
    - a collision with a plain job in `scheduled/`;
  - `agents_root` set (label = path) and unset (label `agents`);
  - `--show` known and unknown;
  - `--publish-plan` with and without a slug, and an unknown slug.
- [ ] **Step 3:** Run `cargo test -p ai-core --test agents` and `scripts/test-linux --test agents_diff`. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run both again. Expected: PASS.
- [ ] **Step 6:** Commit `feat(core): ai-agent views`.

### Task 7: G0 scheduled scenarios, interop, docs

**Files:**
- Create: `crates/core/tests/g0_scheduled.rs`, `crates/core/tests/interop_scheduled.rs`
- Modify: `crates/core/tests/support/g0.rs` (a jobs step), `docs/parity-tests.md`, `docs/superpowers/plans/2026-12-05-roadmap.md`

**Interfaces:**
- `G0::job(&self, slug: &str, text: &str)` writes `scheduled/<slug>.md`.
- `G0::jobs_once(&self) -> JobsOutcome` runs `jobs_run` with the stub responses, the recording mailer and the G0 clock.
- `G0::promote_from(&self, dir: &str, file: &str)` is the human's move into `inbox/` (`backlog-for-review/` or `suggestions/`).
- [ ] **Step 1: Failing G0 scenarios** in `g0_scheduled.rs`. Each drives job sweeps, task sweeps and the clock until idle:
  - `g0_template_to_done`: a daily template renders into `backlog-for-review/`. Nothing runs until it is promoted, then it runs to `done/`. A sweep later that day renders nothing; the next day renders a new task.
  - `g0_template_automation_auto`: the same with `## Automation: auto`. It goes straight to `inbox/` and runs with no promotion.
  - `g0_monitor_silence_then_signal`: the first run writes a snapshot. A no-signal run is silent and refreshes it. A signal writes the journal report and one suggestion, which is promoted and run to `done/`.
  - `g0_routine_brief_to_review`: an agent monitor at `propose` with `## Routes: brief` writes `briefs/x-brief.md`. `decompose_once` (1b-4) turns it into tasks in `backlog-for-review/`, and nothing reaches `inbox/` until promotion.
  - `g0_auth_pauses_one_runner`: the Review Focus sweep. After the cooldown, A's monitor runs and stamps.
  - `g0_planner_proposes_ranked`: three stubs with `plan_ahead_max=2` give two suggestions. A later `NONE` run stamps and writes nothing.
- [ ] **Step 2: Failing interop tests** in `interop_scheduled.rs`, Linux only:
  - `interop_engines_share_state`: bash's `ai-scheduled` runs a daily monitor routine; a Rust sweep at the same instant finds it not due. After the period, Rust's prompt carries bash's snapshot and memory lines, and the reverse.
  - `interop_rust_template_runs_in_bash`: a task Rust rendered is promoted and run by bash's `ai-task`.
- [ ] **Step 3:** Run `cargo test -p ai-core --test g0_scheduled` and `scripts/test-linux --test g0_scheduled --test interop_scheduled`. Expected: FAIL.
- [ ] **Step 4:** Implement the harness steps.
- [ ] **Step 5:** Run again, then the whole suite on both platforms. Expected: PASS. Run `g0_scheduled` and `interop_scheduled` three more times on Linux; all pass.
- [ ] **Step 6: Docs.**
  - `docs/parity-tests.md`: a `test_operator_routes.py` section where each of the thirteen tests names its Rust test, plus the owners of the CLAUDE.md engine items 1–9 and agent-layer items 1–7.
  - The roadmap:
    - the 1b-5 row is done, with its exit criterion;
    - "Phase 1b-5" sections for quirks reproduced (with test names), deliberate departures (at least the `plan_ahead_max` and `scheduled_timeout_min` non-numeric cases and the `set -e` stderr wording, plus every ledger departure) and carried forward (the 1c, Phase 2 and Phase 4 items of "Where Laravel Rust comes in", and `agent_memory_summary` for 1c's `ai status`).
- [ ] **Step 7:** Commit `feat(core): G0 scheduled scenarios, interop; roadmap 1b-5`.
