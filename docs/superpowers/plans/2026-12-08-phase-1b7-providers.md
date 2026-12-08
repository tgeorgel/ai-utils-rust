# Phase 1b-7 — Compiled providers and the usage-limit pause Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Compile the three vendor providers (`claude`, `grok`, `codex`) into `core`, proven equal to the bash provider files function by function. Fix the two shell-provider departures carried from 1b-6. Add the one G0 behaviour the bash tool lacks: a provider that reports a usage or rate limit pauses its runner until the reset time it gives (else for the cooldown), and costs no retry.

**Architecture:**

| File | What it holds |
|---|---|
| `providers/jq.rs` | the jq subset the provider files use: a JSON input stream (several documents, an invalid tail), `-r` output, `\(…)` interpolation, `//`, `-s` slurp, `-e`; outputs byte-equal to jq 1.7.1 |
| `providers/cli.rs` | the shared `ai_run` mechanics: `timeout SEC <cli> <args…>`, stdout and stderr to the two capture files, the exit status verbatim, an optional stdin body, `PATH` from `Ctx::cli_path` |
| `providers/grep.rs` | `grep -qiE` per line for the providers' fixed pattern sets (ported by hand to `regex::bytes`, ASCII case folding) |
| `providers/claude.rs`, `grok.rs`, `codex.rs` | the six functions of `reference/ai-utils/providers/<r>.sh`, plus `usage_limit` |
| `providers/limit.rs` | `UsageLimit`, reset-time parsing, and `pause_runner` (the cooldown marker, shifted for a reset time) |
| `providers/shell.rs` | prompt through a file, config keys as shell variables, the optional `ai_usage_limit` function |

**Tech Stack:** Rust ≥ 1.99, `ai-core` (1a–1b-6). **No new crate:** `serde_json` (from 1b-6, with `preserve_order` and `arbitrary_precision` features if Task 1's measurements need them), `regex`, `chrono`. At runtime: GNU `timeout` (already required by `eval` and `worktree`), the vendor CLIs. Differential tests run on Linux with `jq` installed by `scripts/test-linux` and `AIU_BASHREF=1`.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md`:
- §1 G0 "Nothing is lost when a provider is down" (the **New** usage-limit sentence);
- §5 layout (`providers/`: "only place naming vendors");
- §5.3 (the trait, "Providers are compiled in (`claude`, `grok`, `codex`), plus a shell provider");
- §7 (G0 scenario "usage limit pauses until the reset time"; stub runner; interop).

Bash reference:
- `reference/ai-utils/providers/{claude,grok,codex}.sh`. The **files** are the oracle; `CONTRACT.md`'s pattern lists are stale;
- `lib.sh` `load_provider`, `cooldown_path`; `ai-task` `runner_available` and `grader_available` (`find -mmin -N`); `dtask` `_cooldown_active` and `_cooldown_left`;
- `tests/test_codex.py`, `tests/test_claude_auth.sh`, the vendor-provider paths of `tests/test_ask.sh` and `tests/test_history.sh`;
- `tests/fixtures/{claude-result.json,grok-result.json,grok-result-nocost.json,auth-401.txt,third-party-401-result.json}`.

**Roadmap context:** slice 7, the last of 1b. Row: "Provider fixtures from `tests/fixtures/` parse identically; the G0 usage-limit scenario is green".

## Global Constraints

- **A compiled provider equals its `.sh` file.** For every input in the corpus, these are byte-identical to the bash function sourced from `reference/ai-utils/providers/<r>.sh`:
  - `json_text` (after `$(…)`) and `json_text_raw` (as printed);
  - the `usage_table` fragment;
  - `is_auth_failure`, `model_alias` and `preamble_extra`;
  - for `run`: the fake CLI's recorded argv, stdin, cwd and environment, both capture files, and the exit status.
- **Quirks of the files are reproduced, not fixed:**
  - grok's envelope test reads `.result`, not its own `.text`;
  - claude lowercases aliases and grok does not;
  - codex's here-string appends one `\n` to the prompt on stdin;
  - `grep -qiE` matches line by line;
  - jq's `//` treats `false` like `null`;
  - a non-string `.result` prints as jq prints it;
  - several JSON documents in one capture give several outputs, and an invalid tail keeps the outputs before it;
  - codex's `-s` slurp of a malformed stream gives nothing;
  - claude ignores a workdir that is not a directory, and so do grok's `--cwd` and codex's `--cd`.
- **Resolution:** a compiled provider wins over a same-named `<providers_dir>/<r>.sh`; any other runner name goes to the shell provider as before. Never a fallback to another runner.
- **The prompt reaches a vendor CLI the way bash passes it:**
  - argv (`-p PROMPT`) for claude and grok. Bash has the same 128 KiB-per-argument limit on Linux; it is reproduced and recorded.
  - stdin plus `\n` for codex.
- **Exit statuses are verbatim:** 124 on timeout, 127 for a missing CLI or `timeout`, 126 not executable, 128+n on a signal. `timeout` is GNU coreutils, as in bash; its process group is the one 1c's SIGTERM handler will kill.
- **Usage limit (new, no bash oracle):**
  - detected only from a CLI-level error. Never from agent prose in a completed result: the same tiering as auth;
  - checked after auth, so an auth hit wins;
  - on detection, the call site defers exactly as it does for an auth failure (no retry counted, task requeued, grader verdict deferred), and pauses the runner through the **same** `.auth-cooldown-<runner>` marker. Its mtime is set to `reset − auth_cooldown_min`, so bash's `find -mmin -N` and `dtask`'s "left" also wait until the reset. With no reset time, the mtime is now (a plain cooldown);
  - a reset more than 8 days ahead is clamped to 8 days. A reset in the past is a plain cooldown;
  - `ai-ask`, `ai-history` and `ai-propose` never write a marker. They report the limit and exit as on auth.
- **Unchanged from earlier slices:**
  - no vendor name outside `providers/`;
  - synthetic fixtures only (public repo);
  - `core` reads no env and never the cwd;
  - unit tests on macOS and Linux, differentials under `AIU_BASHREF=1`.

## Where Laravel Rust comes in

**Not in this slice.** Providers are `core`, with no Laravel types.
- **1c:**
  - the console commands set `Ctx::cli_path` from the process `PATH`;
  - `test_codex.py`, `test_claude_auth.sh`, `test_ask.sh` and `test_history.sh` run as-is against the shims, with the compiled providers taking `providers/codex.sh`'s place;
  - `ai status` (dtask) shows a usage-limit pause with its reset time, read from the marker's content line (below).
- **Phase 2:**
  - the Tasks tab's per-runner pause banner, from the same marker;
  - the queued jobs (propose, history, ask) report a usage limit through the same `core` result as auth;
  - shipping the Mac app must bundle or require GNU `timeout`, which `eval` and `worktree` already need. This is a packaging decision, recorded.
- **Phase 3:** `parse_event`, `resume`, streaming (`--output-format stream-json`, `codex exec --json` events) and takeover. `Caps` stays all-false here.

## Decisions this plan makes

- **Keep the `timeout` binary; no native timer.** `eval` and `worktree` already spawn `timeout`. The statuses (124, 125, 126, 127), the process group and the TERM-only kill are then GNU's by construction. A native timer would have to reproduce all of them and would still leave `eval` on the binary. Cost if wrong: the Mac app needs coreutils (phase 2 packaging), which it needed anyway.
- **jq is ported, not called.** The app must not depend on `jq`. `providers/jq.rs` implements exactly the programs the three files run, not a jq interpreter. The oracle is jq 1.7.1 (Debian trixie, installed by `scripts/test-linux`); macOS jq 1.8.x differences are recorded, not chased. Number rendering (`0.10`, `1.0`, `1e3`, `-0`, `1E+2`, `100000000000000000001`, `1.5e300`) is **measured first** in Task 1 for `-r` output and for interpolation. The serde_json features are chosen from that measurement.
- **`Ctx` gains `cli_path: Option<OsString>`** (default `None` means the process `PATH`). Compiled providers set it as `PATH` on the `timeout` command; Rust's `Command` then resolves `timeout`, and `timeout` resolves the CLI, from it. `load_provider` takes it as a fourth argument, and every call site passes `ctx.cli_path.as_deref()`. This is what lets in-process tests put a fake `claude`/`grok`/`codex` first, as the bash tests do with `PATH`.
- **The shell provider's prompt travels in a file.** A temp file is mode 0600, in a `tempfile::tempdir()`, and removed after the call. The wrapper reads it with `prompt=$(cat "$f"; printf x); prompt=${prompt%x}`, which keeps trailing newlines, then calls `ai_run "$prompt" …`. An env var has the same 128 KiB per-string limit as argv, and stdin belongs to the CLI. Pinned by a test with a 200 KiB prompt on Linux.
- **Config keys become unexported shell variables in the shell provider**, as in bash, where `load_config` sets them unexported. The wrapper gets `key='value'` lines (single quotes escaped as `'\''`) from a second temp file it sources before the provider file, so the vendor CLI no longer sees them in its environment. This closes the 1b-2 departure.
- **The sourced provider's own stderr stays inherited** (no sink in `run`'s signature). In 1c the process stderr is the script's stderr, so bash's behaviour holds. A test pins that a provider warning reaches the process stderr, not a capture. Phase 2 decides where a server-side job's stderr goes. Cost if wrong: one more trait change in phase 2.
- **Usage-limit wordings are unverified.** No capture in the reference repo shows one. The patterns below come from vendor error pages and third-party reports, so they are a best guess, kept in one table per provider so a real capture can correct them in one place. Their failure direction is safe: a missed limit reads as today's ordinary failure (or deferral on 124/no text). The one real risk is a false positive, which the tiering prevents.
  - claude, from stderr, or from `.result` only when `.is_error == true`:
    - `usage limit reached`
    - `you(’|')ve hit your (session |weekly |usage )?limit`
    - `(5-hour|weekly|session) limit reached`
  - codex, from `error` / `turn.failed` messages (the same extraction as auth), or from plain stderr:
    - `usage limit`
    - `you(’|')ve hit your .*limit`
    - `rate limit reached`
  - grok, from stderr, or from the JSON only when `.text` is empty:
    - `usage limit`
    - `rate.?limit(ed| exceeded| reached)`
    - `(^|[^0-9])429([^0-9]|$)`
- **Reset times parsed** (`limit::parse_reset(text, now, local)`, first match wins). Anything else gives `None`, which means the plain cooldown.
  - `|<10-digit epoch>` after the limit phrase.
  - `resets <h>[:<mm>](am|pm)`, with an optional `(<Zone>)` that is ignored. Read as the next such wall-clock time in local time, at or after now.
  - `try again at <h>:<mm> (AM|PM)`, and `try again at <Mon> <d>[st|nd|rd|th], <yyyy> <h>:<mm> (AM|PM)`.
  - `try again in [N day(s)] [N hour(s)] [N minute(s)]`.
  - Local time is the injected `&dyn Fn(i64) -> DateTime<FixedOffset>` (as `AskDeps::local_time`). It is resolved in two passes, so a reset across a DST change lands right.
- **The marker carries one content line**, `usage-limit <reset-epoch>\n` (or `usage-limit -\n`). Bash ignores marker content: it only `touch`es and ages it. An auth failure in Rust truncates the marker to empty, so a later auth pause is not read as a limit. Bash's `touch` keeps old content; 1c reads the line only when `mtime == reset − cooldown`, which it says when it lands.
- **Shell providers may define an optional seventh function** `ai_usage_limit FILE`. Exit 0 means a limit; it prints the reset epoch, or nothing. It is not part of `CONTRACT_FUNCTIONS`, and a file without it never reports a limit. The tests' `script.sh` gains it (`limit=` line) for the shell-provider path of the G0 scenario.

## Review Focus

- **Agent prose quoting a limit or a 401.** A completed claude result, a grok `.text` and a codex `agent_message` or command output that contain `usage limit reached`, `429` or `HTTP 401`. Expected: neither auth nor limit fires. Pinned in Tasks 2–3 (`*_limit_tiering`, plus the auth corpus).
- **A capture that is not what the provider expects.** An empty file, a missing file, a non-JSON stderr dump, a grok capture in a claude provider, a codex stream with a truncated last line, NUL bytes, invalid UTF-8, CRLF. Expected: bash's output for each function, never a panic. Pinned in Tasks 1–3 (corpus differentials).
- **The shifted marker seen by bash.** Rust pauses a runner until a reset 3 hours ahead with a 30-minute cooldown. Expected:
  - bash `ai-task` skips that runner's tasks at +1 h and at +2 h 50 min, and claims at +3 h 01 min;
  - `dtask` shows about 180 minutes left;
  - a bash auth failure in between makes it a plain 30-minute cooldown again.

  Pinned in Task 5 (`interop_limit`, Linux, with mtimes set rather than slept).
- **A prompt over 128 KiB.** Through the shell provider (Linux): it runs, and the bytes reach `ai_run` intact, trailing newlines included. Through compiled codex: stdin, intact. Through compiled claude or grok: the same status and the same empty CLI record as bash, with the wording recorded. Pinned in Tasks 2–4.
- **The fake CLI is missing or hangs.** No `claude` on `cli_path`: 127 and timeout's message in the err capture, as bash. A CLI that ignores TERM: the call waits, as bash's does (not tested by sleeping; pinned by argv: no `-k`). A 1 s timeout on a sleeping CLI: 124. Pinned in Task 2.

---

### Task 1: jq subset (`providers/jq.rs`) and the jq oracle

**Files:**
- Create: `crates/core/src/providers/jq.rs`, `crates/core/tests/jq_diff.rs`
- Modify: `crates/core/src/providers/mod.rs` (`pub(crate) mod jq;`, test-visible via a `#[doc(hidden)] pub` re-export if the test needs it), `scripts/test-linux` (install `jq` with gawk and util-linux; under `AIU_BASHREF=1` fail loudly when `jq --version` is not `jq-1.7.1`), `crates/core/Cargo.toml` (serde_json features, if measured necessary)

**Interfaces:**
- Produces:
  - `jq::stream(bytes: &[u8]) -> (Vec<Value>, bool)`: the documents parsed in order, and whether an invalid tail stopped the stream (jq prints outputs before the error);
  - `jq::slurp(bytes: &[u8]) -> Option<Vec<Value>>`: `-s`, which is `None` when any part is invalid;
  - `jq::raw(v: &Value) -> Vec<u8>`: one `-r` output with its `\n` (strings raw; everything else jq's 2-space pretty form);
  - `jq::interp(v: &Value) -> String`: `\(…)` (strings raw, everything else compact JSON);
  - `jq::truthy(v: Option<&Value>) -> bool`: the `//` rule (absent, `null` and `false` are falsy);
  - `jq::get(v: &Value, key: &str) -> Option<&Value>`: `.key`, `None` on a non-object, as an error swallowed by `//` or `2>/dev/null`;
  - `Value` keeps object key order and duplicate-key semantics as jq 1.7.1 does (measured).

- [ ] **Step 1: Measure.** In the Linux image with jq 1.7.1, record `jq -r '.x'`, `jq -r '"\(.x)"'`, `jq -c .` and `jq -r 'to_entries[]|.key'` on every number spelling listed in Decisions, on objects with duplicate keys, on non-ASCII and control-character strings, on `"\u0000"`, and on invalid UTF-8 bytes. Paste the outputs as the expected constants of `jq_unit` with the generating command in a comment.
- [ ] **Step 2: Write the failing tests**
  - `jq_unit`: the measured constants;
  - `stream_and_tail`: two documents; a document then garbage; whitespace only; empty input; a lone `"`;
  - `slurp_all_or_nothing`;
  - `jq_diff::jq_matches_jq` (Linux, `bashref_test!`): for a generated corpus (the five reference fixtures plus every Review Focus capture shape), each Rust function against the real `jq` invocation it replaces, byte for byte.
- [ ] **Step 3: Run to verify they fail** — `cargo test -p ai-core --test jq_diff` → FAIL (module missing).
- [ ] **Step 4: Implement `jq.rs`.** A tolerant reader in front of `serde_json::Deserializer::from_slice(..).into_iter()`, collecting until the first error; invalid UTF-8 is replaced as jq does (measured).
- [ ] **Step 5: Run to verify they pass** — `cargo test -p ai-core jq` → PASS; `scripts/test-linux --test jq_diff -- --nocapture` → PASS, no `skipped`.
- [ ] **Step 6: Commit** — `feat(core): jq subset for providers`.

### Task 2: `cli.rs`, `grep.rs` and the compiled `claude`

**Files:**
- Create: `crates/core/src/providers/{cli.rs,grep.rs,claude.rs}`, `crates/core/tests/provider_claude.rs`, `crates/core/tests/provider_claude_diff.rs`, `crates/core/tests/support/fakecli.rs`
- Modify: `crates/core/src/providers/mod.rs` (trait: `usage_limit` default `None`, see Task 5; `json_text_raw` overridden by every compiled provider), `crates/core/src/ctx.rs` (`cli_path`)

**Interfaces:**
- Consumes: `jq::*` (Task 1).
- Produces:
  - `cli::run(program: &str, args: &[OsString], stdin: Option<&[u8]>, req: &RunRequest, cli_path: Option<&OsStr>) -> io::Result<i32>`: `timeout <secs> <program> <args>`, stdout to `json_out` and stderr to `err_out` (opened in that order; a failed open is status 1 with bash's message on the process stderr), `req.env` added, cwd unchanged (each provider decides);
  - `grep::any_line(bytes: &[u8], re: &regex::bytes::Regex) -> bool`;
  - `claude::Claude::new(cli_path: Option<OsString>)`, implementing `Provider`;
  - `support::fakecli::install(dir, name)`: a fake vendor CLI that writes argv NUL-separated, stdin, cwd and `env -0` to a record directory, then prints `$FAKE_STDOUT_FILE` and `$FAKE_STDERR_FILE`, sleeps `$FAKE_SLEEP`, and exits `$FAKE_RC`. It is shared by Tasks 3–5.

- [ ] **Step 1: Write the failing tests**
  - `claude_fixtures_parse_identically`: `claude-result.json`, `auth-401.txt` and `third-party-401-result.json` through `json_text`, `json_text_raw`, `usage_table` and `is_auth_failure`, against expected bytes taken from the bash functions (pasted constants, with the command in a comment).
  - `provider_claude_diff::claude_matches_bash` (Linux): `ShellProvider` on `reference/ai-utils/providers/claude.sh` against `Claude`, over a corpus:
    - the five fixtures;
    - `.result` set to `false`, `null`, a number, an object, an array, and a string with trailing newlines;
    - two documents, an invalid tail, a non-object top level, NUL, invalid UTF-8, CRLF;
    - `modelUsage` empty, absent, or with snake_case keys; `total_cost_usd` missing;
    - every `strong` and `broad` auth pattern in stderr and in an envelope with and without a non-empty `.result`;
    - aliases `opus`, `OPUS`, `opus1m`, `Fable`, `''` and `claude-x[1m]`;
    - task files with and without `## Workflow`, and a missing task file.
  - `claude_run_matches_bash` (Linux): with the fake CLI first on the path, compare argv, stdin, cwd, env (`PWD`/`SHLVL`/`_` masked) and both captures, for:
    - a model and an empty model;
    - workdir that is a directory, a file, missing, or empty;
    - `req.env` set;
    - FAKE_RC 0, 3, and death by signal;
    - a 1 s timeout on a sleeping CLI (124);
    - no `claude` on the path (127; the err capture compared);
    - a 200 KiB prompt (status compared, wording recorded).
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement** `cli.rs`, `grep.rs` (the `strong`/`broad` sets of `claude.sh` as written there) and `claude.rs`. The `cd` in a subshell becomes `current_dir` when the workdir is a directory. A chdir failure is status 126 with a message in the err capture, recorded.
- [ ] **Step 4: Run to verify they pass** — macOS unit tests, then `scripts/test-linux --test provider_claude_diff -- --nocapture`.
- [ ] **Step 5: Commit** — `feat(core): compiled claude provider`.

### Task 3: The compiled `grok` and `codex`

**Files:**
- Create: `crates/core/src/providers/{grok.rs,codex.rs}`, `crates/core/tests/provider_grok_codex.rs`, `crates/core/tests/provider_grok_codex_diff.rs`

**Interfaces:**
- Consumes: `cli::run`, `grep::any_line`, `jq::*`, `support::fakecli`.
- Produces: `grok::Grok::new(cli_path)` and `codex::Codex::new(cli_path)`, implementing `Provider`.

- [ ] **Step 1: Write the failing tests**
  - `grok_fixtures_parse_identically`: `grok-result.json` and `grok-result-nocost.json`, with the session line present and absent.
  - `codex_ports_test_codex_py`: one Rust test per `test_codex.py` method, on the compiled provider:
    - `final_message_and_usage`;
    - `incomplete_failed_and_malformed_are_empty`;
    - `new_turn_does_not_reuse_old_answer`;
    - `auth_errors_only_not_agent_or_tool_output`;
    - `invocation_quoting_streams_status_and_shell_options`, with its argv, stdin, the leading `-`, and the status;
    - `missing_usage_and_model_passthrough`.

    The two black-box methods (`evaluator_accepts_provider_result_and_defers_auth`, `project_instruction_resolution`) go to `eval` tests on the compiled codex with the fake CLI.
  - `provider_grok_codex_diff::{grok_matches_bash, codex_matches_bash, grok_run_matches_bash, codex_run_matches_bash}` (Linux): Task 2's corpus shapes, plus:
    - for grok: `.text` against `.result` (the envelope quirk), `totalCostUSD`, and `sessionId` against `session_id`;
    - for codex: JSONL with a truncated line, `turn.started` resetting the text, `turn.failed` after a message, a non-object line (auth then scans the plain text), `401` inside a number (`4010`), and a curly apostrophe;
    - the codex stdin, which is the prompt plus `\n`.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement both from the `.sh` files**, not from `CONTRACT.md`.
- [ ] **Step 4: Run to verify they pass** (macOS and `scripts/test-linux --test provider_grok_codex_diff`).
- [ ] **Step 5: Commit** — `feat(core): compiled grok and codex providers`.

### Task 4: Resolution, shell-provider fixes, and the vendor paths of `test_ask.sh` and `test_history.sh`

**Files:**
- Modify:
  - `crates/core/src/providers/{mod.rs,shell.rs}`;
  - every `load_provider` call site (14, via `ctx.cli_path`);
  - `crates/core/tests/{ask_diff.rs,history_diff.rs}`;
  - `crates/core/tests/support/{ask.rs,history.rs}`;
  - `crates/core/tests/fixtures/providers/script.sh` (only if a test needs it);
  - `docs/parity-tests.md` (the `test_codex.py` and `test_claude_auth.sh` rows re-owned to the compiled-provider tests).
- Test: `crates/core/tests/providers.rs` (extend, or create if absent)

**Interfaces:**
- Consumes: `Claude`, `Grok` and `Codex` (Tasks 2–3).
- Produces: `load_provider(name: &str, providers_dir: Option<&Path>, cfg: &Config, cli_path: Option<&OsStr>) -> Result<Box<dyn Provider>, LoadError>`. `claude`, `grok` and `codex` are compiled, whatever the providers directory holds. Its doc comment drops "none until phase 1b".

- [ ] **Step 1: Write the failing tests**
  - `compiled_wins_over_sh_file`: a `providers/claude.sh` defining a different alias table is ignored.
  - `unknown_runner_still_needs_sh`: same error text as before.
  - `test_claude_auth_ported`: the one case of `test_claude_auth.sh`, on `Claude`.
  - `shell_prompt_over_128k` (Linux): a 200 KiB prompt with three trailing newlines reaches `ai_run` intact; it is recorded by `script.sh` to a file and compared.
  - `shell_config_not_exported`: `ai_run` sees `$default_runner`, and the program it runs does not have it in `env`.
  - `shell_provider_stderr_inherited`: a provider writing to stderr during `ai_run` writes to the process stderr and to neither capture. Run it as a child test process, asserting on its stderr.
  - `ask_diff::ask_vendor_codex_matches_bash` and `history_diff::history_vendor_codex_matches_bash` (Linux): the `test_ask.sh` and `test_history.sh` setups with `providers/codex.sh` copied in, `ask_runner=codex` / `history_runner=codex`, and the fake codex first on `PATH` for bash and on `cli_path` for Rust. Cases:
    - a normal answer;
    - `FAKE_EMPTY=1` with `FAKE_STDERR='Please run codex login'` (auth: the message, the exit status, and no marker);
    - a marker present (no call).

    Compare stdout, stderr, status, the recorded prompt and the trees.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
  - Resolution in `load_provider`, before the `.sh` lookup.
  - The shell provider gets the two temp files (prompt and config).
  - Update the 14 call sites.
- [ ] **Step 4: Run the full suite on macOS and Linux.** Every earlier differential stays green (the stub and script providers are shell providers, unchanged in behaviour).
- [ ] **Step 5: Commit** — `feat(core): compiled providers resolved first; shell prompt via file`.

### Task 5: The usage-limit pause, its G0 scenario, interop and docs

**Files:**
- Create:
  - `crates/core/src/providers/limit.rs`;
  - `crates/core/tests/limit.rs`, `crates/core/tests/g0_limit.rs`, `crates/core/tests/interop_limit.rs`.
- Modify:
  - `providers/{mod.rs,claude.rs,grok.rs,codex.rs,shell.rs,stub.rs}`;
  - the deferral sites: `run/mod.rs` (work call), `run/outcome.rs` and `eval/mod.rs` (grader), `brief/decompose.rs` (both sites), `scheduled/mod.rs`, `oneshot.rs` (`limit` field; ask, history and propose report it);
  - the deps of those sites gain `local_time` as `AskDeps` has it;
  - `crates/core/tests/fixtures/providers/script.sh` (`limit=` line, `ai_usage_limit`), `crates/core/tests/support/g0.rs`;
  - `docs/parity-tests.md`, `docs/superpowers/plans/2026-12-05-roadmap.md`.

**Interfaces:**
- Consumes: everything above.
- Produces:
  - `limit::UsageLimit { reset: Option<SystemTime> }`;
  - `Provider::usage_limit(&self, json: &Path, err: &Path, now: SystemTime, local: &dyn Fn(i64) -> DateTime<FixedOffset>) -> Option<UsageLimit>`, default `None`;
  - `limit::parse_reset(text: &str, now: SystemTime, local: &dyn Fn(i64) -> DateTime<FixedOffset>) -> Option<SystemTime>`;
  - `limit::pause_runner(marker: &Path, limit: Option<&UsageLimit>, now: SystemTime, cooldown: Duration) -> io::Result<()>`. `None` means auth: truncate the content to empty and set the mtime to now. `Some` writes the content line, and sets the mtime to `clamp(reset) − cooldown` or to now;
  - `run::Deferral::UsageLimit { reset: Option<SystemTime> }`;
  - `stub::Outcome::Limit(Option<i64>)` (a reset epoch);
  - `oneshot::Oneshot.limit: Option<UsageLimit>`.

- [ ] **Step 1: Write the failing tests**
  - `limit::parse_reset_table`: each format in Decisions, plus:
    - `3pm` when now is already past 3pm (tomorrow);
    - a DST-change day (zone fn with two offsets);
    - `try again in 4 days 3 hours 20 minutes`;
    - garbage, which gives `None`;
    - a reset 30 days ahead, which is clamped;
    - a past epoch, which is a plain cooldown.
  - `limit::{claude,grok,codex}_limit_tiering`:
    - each pattern is detected in the CLI error channel;
    - the same text inside a completed result, a grok `.text`, or a codex `agent_message` or `command_execution` output is not;
    - an auth hit plus a limit returns auth at the call sites.
  - `limit::pause_runner_marker`:
    - the content line and the shifted mtime;
    - an auth pause afterwards empties the content;
    - `picker`, `scheduled::cooldown_active` and `sweep` all treat a future mtime as active until `reset`;
    - a successful run still removes the marker.
  - `g0_limit::usage_limit_pauses_until_reset`: a stub runner hits its limit with a reset 3 h ahead (injected clock). Then:
    - the task is in `inbox/` with retries unchanged and a `Deferred: usage limit` block;
    - a sweep at +1 h runs another runner's task and not this runner's;
    - a sweep at +3 h 01 min runs it to PASS.

    Variants: a grader at its limit defers the verdict, and the grade-only resume after the reset never reruns; a limit with no reset resumes after the cooldown; the shell-provider path (`script.sh` with `limit=`) gives the same result.
  - `interop_limit::bash_waits_for_shifted_marker` (Linux): the Review Focus case, with bash `ai-task --dry-run` and `dtask` against a tree where Rust wrote the marker.
  - `ask` / `history` / `propose`: a limit prints `<script>: runner '<r>' hit its usage limit (resets <local HH:MM>)` (or `(no reset time given)`), exits as on auth, and writes no marker.
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement.**
  - Detection in each provider uses Decisions' table.
  - At each site the check runs after the auth check, in the same branch shape.
  - Wording of the run's result block:
    - the block: `Deferred: usage limit reached (no work performed, retry not counted).`, then the raw text, then `**Deferred:** <now> — requeued to inbox; runner paused until <reset local, or "the cooldown ends">.`;
    - the log line: `DEFERRED (usage limit — not counted as retry)`;
    - the notification: `ai-task [<runner>]: Usage Limit`, with the body `<task> deferred — <runner> is paused until <…>.`
  - The other sites reuse their auth texts, with `usage limit` in place of `authentication failure`.
- [ ] **Step 4: Docs.**
  - `parity-tests.md`: owners for the fixtures, `test_codex.py`, `test_claude_auth.sh`, and the vendor paths of `test_ask.sh` and `test_history.sh`.
  - Roadmap row 1b-7: `done (<date>)`, with its exit evidence.
  - Roadmap sections "Phase 1b-7: bash quirks reproduced", "deliberate departures" and "carried forward":
    - 1c: `cli_path`, the `ai status` limit banner, and running the four bash test files against the shims;
    - phase 2: `timeout` packaging and the pause banner;
    - phase 3: events, resume and streaming;
    - closing the three 1b-6 carries.
- [ ] **Step 5: Run the full gates:**
  - `cargo test -p ai-core` on macOS;
  - `scripts/test-linux`: all passed, the non-root pass all ok, no `AIU_BASHREF unset`;
  - `cargo fmt --check`;
  - `cargo clippy -p ai-core --all-targets -- -D warnings`.
- [ ] **Step 6: Commit** — `feat(core): usage-limit pause; G0 and interop; roadmap 1b-7`.
