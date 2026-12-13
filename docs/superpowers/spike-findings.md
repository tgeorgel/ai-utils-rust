# Phase 0 spike — findings

Throwaway. The spike code was deleted at phase 1c-1 and lives in git history before the commit "chore: retire the phase-0 spike". Nothing here is reused.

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
| Command may declare `-n`, `-q`, `-v` | observed for `-n` (`-q`/`-v` per the error text) | not verified | **no**: any command declaring them makes the **whole binary** refuse to start (every command exits 1: "conflicts with the console's reserved quiet, verbose, or no-interaction options"). `ai-history -n N` cannot be a clap option |
| Old flags passed through verbatim | observed | observed | yes with `#[arg(trailing_var_arg = true, allow_hyphen_values = true)] args: Vec<String>` **after `--`**: `spike legacy:raw -- -n 5 --run f -q` → `["-n","5","--run","f","-q"]`. Without `--`, a leading `-n` is eaten as `--no-interaction`. Non-UTF-8 argument → exit 2 |
| Cold start, `probe:exit 0` | measured 6.4 ms mean (50 runs, timed loop; hyperfine not installed) | measured 13.5 ms mean (Docker, bind mount: upper bound) | fine for shims and cron |
| Boot with no `~/.config/ai-utils-spike/` | observed | observed | commands that don't touch the DB run fine. A DB command fails "unable to open database file": `mode=rwc` creates the **file** but not its **folder** |
| `migrate --force` needed first? | observed | observed | yes for the server: with the default `SESSION_DRIVER=database`, every `web` page is **500** ("no such table: sessions") until migrated. The server itself starts and does not crash |
| `${HOME}` in `.env` | observed | observed | expanded |

Exit-code overlap to plan for in 1c: the framework itself exits **1** when a command returns `Err` or panics and **2** on a usage error (unknown flag, non-UTF-8 argument). `ai-eval` uses 0–5, so a `legacy:ai-eval` must catch its own errors and map them rather than let the framework pick 1 or 2.

**Shim strategy (spec §5.1):** shims are one line, `exec ai legacy:<script> -- "$@"`,
each `legacy:*` command taking the raw argument vector and parsing the old
flags itself (clap cannot own `-n`). Dashed names would also allow
`ai ai-task -- "$@"`, but `legacy:` keeps them grouped in `list`.
(1c-1: the final shim also sets `AI_SCRIPT_DIR`; it is `shims/ai-ask`, see spec §5.1.)

## Running outside the app directory (Task 2)

| Question | macOS | Linux | Answer |
|---|---|---|---|
| Command from another cwd | observed | observed | runs, but **`.env` is not read** (the framework reads `.env` from the cwd): DB falls back to the `postgres` connection, `APP_URL` to defaults |
| Server from another cwd | observed | observed | 400 on every request (host check against default `APP_URL`) and 500 once that passes (no DB) |
| `APP_BASE_PATH` alone | observed | not verified | **not enough**: views/assets resolve, `.env` still is not read (docs say so too) |
| `APP_BASE_PATH` + `set_current_dir(APP_BASE_PATH)` first thing in `main` | observed | observed | everything works: pages 200, assets 200, DB commands OK |
| Minimum files beside the binary | observed | not verified | `.env`, `public/` (built assets, favicon), `resources/views/` (`app.html`, read at runtime). `storage/` not needed for these checks |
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

## Inertia page, AI Elements, live events (Task 3)

Setup that worked: `npx shadcn@latest init -t laravel -b radix -p nova`
(must name a preset, else it prompts even with `-y`), then
`npx ai-elements@latest add conversation message prompt-input tool`,
`npm install @laravel/echo-react laravel-echo pusher-js`, `reverb` Cargo
feature, `BROADCAST_CONNECTION=reverb`, `configureEcho({ broadcaster: 'reverb', namespace: false })`,
`spike reverb:start` as a second process. `spike:emit` uses
`broadcast::public("run.spike").send_now("message", json!(..))` (no queue
worker needed); the page listens with `useEchoPublic('run.spike', '.message', …)`.

| Question | macOS | Linux | Answer |
|---|---|---|---|
| Page shows the three emitted messages without a reload | observed (Chrome: initial message + `step 1..3`, status `connected`); measured in the Tauri WebKit view (Task 5) | measured in the Tauri WebKitGTK view under xvfb (Task 5) | yes |
| AI Elements without the Vercel AI SDK runtime | observed | not verified | yes: every import from `ai` is `import type` (`UIMessage`, `ToolUIPart`, `ChatStatus`…), erased at build. The `ai` package is still installed as a dependency for the types |
| `ai-elements` CLI file placement | observed | not verified | **wrong**: it wrote `src/components/ai-elements/` (inside the Rust `src/`!) despite `components.json` aliases; moved by hand to `resources/js/components/ai-elements/` |
| Reverb in production | docs | docs | **adjust**: the framework docs call `reverb:start` "for local development" and point production at Laravel Cloud. For a desktop app the local server *is* production; it binds `0.0.0.0:8080` by default — must set `REVERB_SERVER_HOST=127.0.0.1` (done here) and a free port. It is a second process to supervise, beside the HTTP server |

## PTY terminal over websocket (Task 6, done before Task 5)

Laravel Rust 0.2's HTTP layer has **no raw websocket routes** (Reverb speaks
the Pusher protocol; handlers offer SSE event streams only). The PTY bridge is
a plain `tokio-tungstenite` listener on `127.0.0.1:8782` beside the app
(`spike:pty`, its own process here), `portable-pty` 0.9 for `bash -l`. Text
frames are keystrokes; `\x01resize:COLS,ROWS` resizes. The page `/term` is
xterm.js + fit addon.

| Question | macOS | Linux | Answer |
|---|---|---|---|
| Typing a command (`cd /tmp && ls`), output back | observed (Chrome, xterm.js) | measured (scripted websocket client) | works |
| Ctrl-C interrupts the foreground job | observed (Chrome) + measured (`sleep 20`, `^C`, `$?` = 130) | measured (`$?` = 130) | works |
| Resize | measured (client: `stty size` → `20 50`, then `40 120`); xterm fit at load gave 138 cols | measured (`20 50`, `40 120`) | works. Resizing the Chrome window from the automation did not change the viewport, so the live window-resize path in the browser is **not verified** |
| In a Tauri window | measured (Task 5 beacon); observed by hand (typing, `ls`, `cd`, Ctrl-C on `sleep 100`, live resize: `stty size` 29 93 → 45 121) | measured (Task 5 beacon, xvfb) | works on macOS. The shell is `bash -l` (hardcoded), not the user's login shell: the real app must start `$SHELL` |

Adjust for the spec: the server gets a second listener (or the PTY bridge
lives in the Reverb-side process); one origin for the page and two ports for
websockets (Reverb, PTY). Lock both to loopback and check the `Origin`.

## Tauri shell with the server as sidecar (Task 5)

`spike/desktop` (create-tauri-app, vanilla-ts, Tauri 2). The shell picks free
ports, starts three children of the bundled `spike` (`bundle.externalBin`):
the server, `reverb:start` and `spike:pty`, passing **every setting as
environment variables** (`APP_BASE_PATH=<resources>/app`, ports, `SESSION_DRIVER=cookie`,
DB and Reverb settings). It opens a window on `/chat` and one on `/term`.
`RunEvent::Exit` kills the children. `/launch` (spike-only GET) starts a detached
Task-4 run. Pages report what they rendered to `/beacon` (logged by the server),
so the webviews are checked without screenshots.

| Question | macOS | Linux | Answer |
|---|---|---|---|
| Bundles build | observed: `.app` 55 MB | observed: `.deb` 22 MB, `.AppImage` 102 MB (Docker, arm64) | yes |
| Chat page in the Tauri webview, Echo connected | measured by beacon: WebKit UA, `echo=connected`, `messages=1` | measured by beacon under `xvfb-run` (WebKitGTK): same | yes |
| Live events reach the Tauri webview | measured: `spike:emit` → beacon `messages` 2, 3, 4 | measured: → 3, 4 | yes |
| Terminal page in the Tauri webview runs bash | measured: the page typed `echo BEACON-$((6*7))`, saw `BEACON-42`, xterm 93×29; typing by hand and live window resize observed | measured: same, 98×31 | yes on macOS; by hand on Linux **not verified** |
| `.env` in `bundle.resources` | **dropped** from the `.app` (`Resources/app/` has `public/`, `resources/` only) | present in the `.deb` | adjust: don't ship `.env`; pass settings as env vars (done here, works) |
| Run launched from the app survives quitting it | observed: AppleScript `quit` → shell and sidecars gone, run events 33 → 39 afterwards | not verified | yes on macOS |
| Normal quit kills the children | observed (`sidecars killed`, no `spike` process left) | not verified | yes |
| Children on **SIGTERM** to the shell (captured PIDs) | observed: shell gone, sidecar **orphaned** (ppid 1) | observed: shell gone, server, `reverb:start`, `spike:pty` all **orphaned** | adjust: `RunEvent::Exit` does not run on a signal; children must die with their parent (Linux `PR_SET_PDEATHSIG`; macOS: watch the parent / a pipe EOF) and the shell should handle SIGTERM |
| Same run id launched twice | observed: two `spike:exec tauri-run` processes, the second replaced the socket | not verified | adjust: unique run ids; `launch` refuses a live id |
| Native notification | observed on screen ("Server ready" in Notification Centre, app name and icon) | `Ok(())` under xvfb, **not verified** | needs a human look |

On the first build's first load the webview's asset requests were logged as
`499` (client closed) yet the page ran (its button sent `/launch`); not seen
again with the beacon build, not investigated.

## Verdict (Task 7)

| Spec | Verdict |
|---|---|
| §5.1 commands, `u8` exit codes, stdout/stderr split | **holds** (macOS + Linux) |
| §5.1 shims | **adjust**: `legacy:<script>` commands take the raw argument vector after `--` and parse the old flags themselves; the shim is `exec ai legacy:<script> -- "$@"` (1c-1: the final shim also sets `AI_SCRIPT_DIR`; see `shims/ai-ask`). Clap cannot own `-n`/`-q`/`-v` (reserved by the framework; declaring one breaks every command) |
| §5.1 start time | **holds**: 6.4 ms (macOS), ≤ 13.5 ms (Linux in Docker) |
| §5.1 no-DB boot / "DB created on first run" | **adjust**: the binary must create `~/.config/ai-utils/` itself (`mode=rwc` won't make the folder) and run migrations on boot, or keep sessions/cache off the DB (`cookie` session driver). Until then a fresh install serves 500s |
| §5.1 running from cron/launchd/Tauri | **adjust**: `APP_BASE_PATH` does not load `.env`; `main` must chdir to the base (absolutising file arguments first) or the app must take every setting from the environment. Needs `.env`, `public/`, `resources/views/` beside it |
| §5.1 SQLite concurrency | **holds**: 0 lock errors in 180 concurrent-writer runs per OS, default journal |
| §5.2 detached runs + control socket | **holds** (macOS + Linux), with **adjust**: name sockets by a short run id, not `run/<task>.sock` (104-byte path limit on macOS), and refuse a second launch of a live id |
| §5.3 live events over Reverb, AI Elements without the AI SDK runtime | **holds**: Chrome and the Tauri WebKit view on macOS, the Tauri WebKitGTK view on Linux (xvfb). **Adjust**: Reverb is documented as local-development only, binds `0.0.0.0` by default and is a second process to supervise; the spec should name it as a supervised loopback-only child of the app |
| §5.5 AI Elements | **holds** (type-only imports from `ai`); the `ai-elements` CLI misplaces files into the Rust `src/` — move them |
| §5.5 PTY terminal | **holds** for bash over websocket (typing, Ctrl-C, resize) on macOS + Linux; **adjust**: Laravel Rust has no raw websocket routes, so the PTY bridge is a separate `tokio-tungstenite` listener (loopback, Origin check). Runs in the Tauri window on both OSes (beacon); typing and resize by hand observed on macOS; **adjust**: start the user's `$SHELL`, not `bash` |
| §6 Tauri bundling | **holds** for building `.app`, `.deb`, `.AppImage` and running the server as a sidecar; **adjust**: do not ship `.env` as a resource (dropped from the `.app`), pass settings as env vars (done, works); make the children die with the shell on signals (all orphaned on SIGTERM, both OSes) |

Not tested by this spike (not in its plan): the Laravel scheduler running inside the server (§5.2).

### Still needs a human

- Did the "Server ready" notification appear (macOS; and on a Linux desktop)?
- Linux on a real desktop: open the `.AppImage` (in `spike/target-linux/bundle/`
  after a Linux build), look at both windows, type in the terminal, resize it,
  quit, and check a launched run survives.
- macOS: type in the Tauri terminal window and resize it.

### Proposed spec edits (for approval before the phase 1c plan)

1. §5.1: replace "a `legacy:*` command per script holding the old clap
   definition" with "a `legacy:*` command per script taking the raw arguments
   after `--`; old flags are parsed by hand (the framework reserves
   `-n/-q/-v`)".
2. §5.1: add "On start the binary creates `~/.config/ai-utils/`, runs pending
   migrations, and does not depend on its working directory: the desktop shell
   and the scheduler pass settings as environment variables." (Env-only
   settings were verified in the Tauri shell; mkdir + migrate on boot is
   proposed, **not verified**.)
3. §5.2: `run/<run-id>.sock` with a short run id, recorded in
   `run/<task>.state`; a second launch of a live run is refused.
4. §5.3: Reverb runs as a loopback-only child process supervised by the app.
5. §5.5: the PTY bridge is its own loopback websocket listener.
6. §6: the server, Reverb and PTY children exit when the shell does, even on a signal (proposed, not verified).
