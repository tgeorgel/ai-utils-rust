# Phase 0 spike — findings

Throwaway. Nothing here is reused; delete `spike/` when phase 1c starts.

Versions: `laravel` CLI 0.5.1 scaffolds **`laravel-rust` 0.2.0** (the plan assumed
0.1), which requires rustc ≥ 1.99. macOS = Darwin 25 (arm64). Linux = Docker
`rust:1.99` (Debian, arm64) on the same machine.

Tags: **measured** (a number from a run), **observed** (seen to work/fail),
**not verified** (built or reasoned about only).

## Console (Task 1)

| Question | macOS | Linux | Answer |
|---|---|---|---|
| `u8` return is the exit status (0 1 2 3 4 5 124) | observed | observed | yes, exact |
| `console.line` → stdout only, `info` → stderr only, no colour/markers when piped | observed | observed | yes: `probe:exit 5 --out hi >o 2>e` gives `o` = `hi\n` exactly |
| Command name with a dash (`ai-task`) | observed | observed | allowed, shows in `list` |
| Command name `group:name-with-dash` (`legacy:ai-history`) | observed | observed | allowed |
| Command may declare `-n`, `-q`, `-v` | observed | — | **no**: any command declaring them makes the **whole binary** refuse to start (every command exits 1: "conflicts with the console's reserved quiet, verbose, or no-interaction options"). `ai-history -n N` cannot be a clap option |
| Old flags passed through verbatim | observed | observed | yes with `#[arg(trailing_var_arg = true, allow_hyphen_values = true)] args: Vec<String>` **after `--`**: `spike legacy:raw -- -n 5 --run f -q` → `["-n","5","--run","f","-q"]`. Without `--`, a leading `-n` is eaten as `--no-interaction`. Non-UTF-8 argument → exit 2 |
| Cold start, `probe:exit 0` | measured 6.4 ms mean (50 runs, timed loop; hyperfine not installed) | measured 13.5 ms mean (Docker, bind mount: upper bound) | fine for shims and cron |
| Boot with no `~/.config/ai-utils-spike/` | observed | observed | commands that don't touch the DB run fine. A DB command fails "unable to open database file": `mode=rwc` creates the **file** but not its **folder** |
| `migrate --force` needed first? | observed | observed | yes for the server: with the default `SESSION_DRIVER=database`, every `web` page is **500** ("no such table: sessions") until migrated. The server itself starts and does not crash |
| `${HOME}` in `.env` | observed | observed | expanded |

**Shim strategy (spec §5.1):** shims are one line, `exec ai legacy:<script> -- "$@"`,
each `legacy:*` command taking the raw argument vector and parsing the old
flags itself (clap cannot own `-n`). Dashed names would also allow
`ai ai-task -- "$@"`, but `legacy:` keeps them grouped in `list`.

## Running outside the app directory (Task 2)

| Question | macOS | Linux | Answer |
|---|---|---|---|
| Command from another cwd | observed | observed | runs, but **`.env` is not read** (the framework reads `.env` from the cwd): DB falls back to the `postgres` connection, `APP_URL` to defaults |
| Server from another cwd | observed | observed | 400 on every request (host check against default `APP_URL`) and 500 once that passes (no DB) |
| `APP_BASE_PATH` alone | observed | — | **not enough**: views/assets resolve, `.env` still is not read (docs say so too) |
| `APP_BASE_PATH` + `set_current_dir(APP_BASE_PATH)` first thing in `main` | observed | observed | everything works: pages 200, assets 200, DB commands OK |
| Minimum files beside the binary | observed | — | `.env`, `public/` (built assets, favicon), `resources/views/` (`app.html`, read at runtime). `storage/` not needed for these checks |
| Two DB-writing commands at once, server up, 50 rounds | measured 0/100 failures | measured 0/100 | no "database is locked" |
| Four writers × 200 rows, 20 rounds | measured 0/80 failures | measured 0/80 | default journal (`delete`) + sqlx busy timeout is enough; WAL not needed so far. Note: the option is spelled `busy_timeout`, not `_busy_timeout` |

Consequence for phase 1c: `main` must `chdir` to the app's base before
`configure()`, so every CLI argument naming a file must be made absolute
**before** that chdir (or the app must stop depending on cwd for `.env`).

## Detached runs and control socket (Task 4)

`spike:launch ID` re-executes the binary as `spike:exec ID` with
`pre_exec(setsid)`, stdin `/dev/null`, stdout/stderr to `run/ID.out|.err`, and
returns at once. `spike:exec` runs the stand-in agent, appends each line to
`run/ID.events.jsonl` and listens on `run/ID.sock` (tokio `UnixListener`).
Needs tokio features `net`, `process`, `time` and the `libc` crate.

| Question | macOS | Linux | Answer |
|---|---|---|---|
| Run survives its launching terminal | observed | observed | yes: harness (`pty.fork`, close the pty, SIGHUP the launching job) — the launching shell dies by signal 1, events go 3 → 6 afterwards. The run has its own session/group, no tty, parent PID 1 |
| `printf 'stop\n' \| nc -U run/ID.sock` stops it | observed | observed | yes, exits 0, writes `{"stopped":true}`, removes the socket; the agent child is killed (`kill_on_drop` + explicit kill), none left behind |
| Natural end | observed | observed | three events, exit 0, socket removed |

Risk for 1c: a Unix socket path is limited to 104 bytes on macOS (108 on
Linux). `~/.config/ai-utils/run/<task-slug>.sock` with a long task slug can
exceed it; name sockets by a short run id, not the slug.
