# Phase 0 — Laravel Rust + Tauri spike (throwaway)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Answer, with evidence, the questions that decide whether the spec's architecture holds on Laravel Rust 0.1 and Tauri, on macOS and Linux.

**Architecture:** A throwaway Laravel Rust app in `spike/` (never imported by later phases), wrapped by a throwaway Tauri shell in `spike/desktop/`. Each task answers one question and records the answer in `docs/superpowers/spike-findings.md`.

**Tech Stack:** Rust ≥ 1.99, `laravel-rust` 0.1 (`laravel` CLI from `curl -fsSL https://laravel.com/install.sh | sh`), Inertia + React + shadcn/ui + AI Elements, Tauri 2, SQLite.

**Spec:** `docs/superpowers/specs/2026-12-05-ai-utils-app-design.md` (§5.1, §5.2, §5.3, §5.5, §6 phase 0)

## Global Constraints

- Throwaway: no tests beyond what proves an answer; nothing in `spike/` is reused. Delete `spike/` when phase 1c starts.
- Every finding is measured on **both macOS and Linux** (a Linux VM/container is fine for non-GUI items; Tauri on Linux needs a desktop or `xvfb-run`).
- Database: SQLite only (`database-sqlite` feature), file under `~/.config/ai-utils-spike/`.
- No vendor CLI is called; the agent stand-in is `bash -c 'for i in 1 2 3; do echo "{\"n\":$i}"; sleep 1; done'`.

## Review Focus

- First run on a machine with no `~/.config/ai-utils-spike/`: commands must create it, not crash.
- Running the binary from a directory other than the app directory (cron/launchd do this): views and assets must still resolve.
- Two console commands at once (cron sweep while the server runs): SQLite must not report "database is locked" as a hard failure.
- Quitting the Tauri app while a detached child runs: the child must survive.
- A command's stdout piped into another program: no status text mixed into stdout.

---

### Task 1: Console command semantics

**Files:** Create `spike/` (via `laravel new spike --rust`), `spike/src/console/probe.rs`, `docs/superpowers/spike-findings.md`

- [ ] **Step 1:** Create the app with SQLite: `laravel new spike --rust`, switch Cargo feature `database-postgres` → `database-sqlite`, `DB_CONNECTION=sqlite`, `DATABASE_URL=sqlite://$HOME/.config/ai-utils-spike/app.sqlite?mode=rwc`.
- [ ] **Step 2:** Add `#[command("probe:exit")] async fn probe_exit(code: u8, #[arg(long)] out: Option<String>, console: &mut Console) -> u8` that prints `out` with `console.line` (stdout), an `info` (stderr), and returns `code`.
- [ ] **Step 3:** Build release and verify:
  - `./target/release/spike probe:exit 5 --out hi > o 2> e; echo $?` → prints `5`; `o` contains exactly `hi\n`; `e` holds the info line.
  - Repeat for codes `0 1 2 3 4 5 124`.
- [ ] **Step 4:** Check whether a command name may contain a dash (`#[command("ai-task")]`) or only `group:name`. Record which shim strategy (spec §5.1) works.
- [ ] **Step 5:** Measure cold start: `hyperfine './target/release/spike probe:exit 0'` (macOS and Linux). Record mean.
- [ ] **Step 6:** Delete `~/.config/ai-utils-spike/` and run the command again: record whether it boots without a DB file, and whether `migrate --force` must run first.
- [ ] **Step 7:** Record answers in `docs/superpowers/spike-findings.md` under "Console". Commit: `git commit -m "spike: console command semantics"`.

### Task 2: Running outside the app directory

**Files:** `docs/superpowers/spike-findings.md`

- [ ] **Step 1:** `cd /tmp && /path/to/spike probe:exit 0` and `cd /tmp && /path/to/spike` (server): record which fail and how.
- [ ] **Step 2:** Retry with `APP_BASE_PATH=/path/to/spike`. Record the minimum set of files (`public/`, `resources/views/`, `storage/`, `.env`) needed beside the binary.
- [ ] **Step 3:** Run two commands concurrently against the SQLite DB (`spike probe:exit 0 & spike probe:exit 0 & wait`) 50 times with the server running; record any lock error. If any, test `?mode=rwc&_journal_mode=WAL&_busy_timeout=5000`.
- [ ] **Step 4:** Commit findings.

### Task 3: Inertia page with AI Elements and live events

**Files:** `spike/resources/js/Pages/Chat.tsx`, `spike/src/http/chat.rs`, `spike/src/console/emit.rs`

- [ ] **Step 1:** Install shadcn/ui and AI Elements (`npx shadcn@latest init`, `npx ai-elements@latest add conversation message prompt-input tool`).
- [ ] **Step 2:** `Chat.tsx` renders `Conversation` with `Message`s from a prop, and appends messages received over a Reverb channel `run.spike`.
- [ ] **Step 3:** `#[command("spike:emit")]` broadcasts three events `{role:"assistant", text:"step N"}` one second apart.
- [ ] **Step 4:** Verify in a browser: page shows three messages appearing live. Record: whether AI Elements components render without the Vercel AI SDK runtime (props only), and Reverb setup steps.
- [ ] **Step 5:** Commit.

### Task 4: Detached run process + control socket

**Files:** `spike/src/console/exec.rs`, `spike/src/console/launch.rs`

- [ ] **Step 1:** `#[command("spike:launch")]` spawns `spike spike:exec <id>` detached: new session (`setsid` via `pre_exec` + `libc::setsid`), stdin `/dev/null`, stdout/stderr to `run/<id>.out` / `run/<id>.err`, returns immediately.
- [ ] **Step 2:** `spike:exec` runs the stand-in agent (Global Constraints), appending each line to `run/<id>.events.jsonl`, and listens on `run/<id>.sock`; a line `stop\n` on the socket kills the child and exits 0.
- [ ] **Step 3:** Verify: launch, close the terminal that launched it, events file keeps growing; `printf 'stop\n' | nc -U run/<id>.sock` stops it. Record on macOS and Linux.
- [ ] **Step 4:** Commit.

### Task 5: Tauri shell with the server as sidecar

**Files:** `spike/desktop/` (`npm create tauri-app`), `spike/desktop/src-tauri/tauri.conf.json`

- [ ] **Step 1:** Bundle the spike binary as a sidecar (`bundle.externalBin`) and `public/`, `resources/views/`, `.env` as `bundle.resources`.
- [ ] **Step 2:** On start, spawn the sidecar with `APP_BASE_PATH` = resources dir and a free port; point the webview at `http://127.0.0.1:<port>/chat`. Kill the sidecar on window close (but not detached runs).
- [ ] **Step 3:** Build `.app` (macOS) and `.AppImage`/`.deb` (Linux). Verify the Chat page loads; launch a Task-4 run from a button, quit the app, confirm the run continues.
- [ ] **Step 4:** Send one native notification from Tauri on both OSes.
- [ ] **Step 5:** Commit.

### Task 6: PTY terminal over websocket

**Files:** `spike/src/http/pty.rs`, `spike/resources/js/Pages/Term.tsx`

- [ ] **Step 1:** Spawn `bash -l` in a PTY (`portable-pty`), bridge it to xterm.js over a websocket route (Laravel Rust if it exposes raw websockets; otherwise a plain `tokio-tungstenite` listener beside it — record which).
- [ ] **Step 2:** Verify typing `ls`, resizing, and Ctrl-C work in the Tauri window on both OSes.
- [ ] **Step 3:** Commit.

### Task 7: Verdict

- [ ] **Step 1:** Write `docs/superpowers/spike-findings.md` "Verdict": for each of spec §5.1 (commands, shims, exit codes, no-DB boot, start time), §5.2 (detached runs), §5.3 (live events), §5.5 (AI Elements, PTY), §6 (Tauri bundling): **holds** / **adjust: …**.
- [ ] **Step 2:** If anything is "adjust", propose the spec edit in the same file; the human approves before phase 1c's plan is written.
- [ ] **Step 3:** Commit: `git commit -m "spike: verdict"`.
