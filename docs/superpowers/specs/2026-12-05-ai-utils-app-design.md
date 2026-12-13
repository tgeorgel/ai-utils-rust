# ai-utils app — design

Date: 2026-12-05. Status: draft for approval (builder-checked).

A native Mac app, and one CLI binary, built on Laravel Rust, that replaces the
bash scripts of `bluerocktel/ai-utils` (referred to below as **the bash tool**)
while staying compatible with them, and adds a UI for running tasks and
managing bots.

## 1. Intent

The bash tool turns written briefs into chains of tasks, runs each with a
coding agent (Claude, Grok, Codex), grades the result against acceptance
criteria, retries or parks it for a human, and runs recurring agent routines.
It is bash-only, Linux-only (GNU `flock`, `timeout`, `notify-send`), and its
only views are terminal dashboards (`dtask`, `ai-agent`).

The user wants, on their Mac:

- a UI to manage the task runner (briefs, review gate, queue, running tasks,
  results) and **bots** (agents and their routines), as two modes of one app
  switched by tabs;
- to open a running task as a **live chat**, and **take over** the agent when
  needed (this replaces attaching to the tmux session);
- tasks running in a **dedicated worktree and branch**, shown per project the
  way Superconductor-like apps do (branch name, `+added -removed`, age);
- later: **remote hosts** (VPSs). Install the same binary on a VPS, pair it
  with the Mac app, delegate a task to it, close the laptop, and the VPS keeps
  working.

And it wants to try **Laravel Rust** (beta 0.1, released 2026-12-01) as the
framework. Beta churn is accepted.

## 2. Goals, non-goals, anti-goals

Goals

- G0. **Keep what makes the bash tool useful.** The port is judged first on
  this, before any new feature:
  - **Hands-off queue work.** Tasks are claimed, run, graded against their
    acceptance criteria, retried with the evaluator's feedback, and parked in
    `review/` only when a human is really needed. Dependency chains run in
    order. Running on a timer, unattended.
  - **Nothing is lost when a provider is down.** A login/auth failure pauses
    only that runner (per-runner cooldown) and the queue resumes on its own
    when credentials work again. Deferrals (auth failure, busy project,
    timeout, missing precondition, grader down) cost no retry. A finished
    run whose grader was down is graded later, never run twice. **New:**
    the same pause-and-resume applies when a provider reports a usage or
    rate limit ("tokens are back" at the reset time it gives, else after the
    cooldown). The bash tool has no such detection today: a usage limit
    currently looks like a failed run.
  - **The human gate.** Agent-written tasks wait in `backlog-for-review/`
    until a human approves them.
  - **Dashboards.** `dtask` (queues, running, blocked chains, review,
    per-runner pause banners, preconditions, WORKTREES, AGENTS, recent
    activity) and `dtask -w` keep working in the terminal, with the same
    information; the app shows the same, never a different classification
    (one shared rule, as `blocked_inbox_tasks` is today).
  - **Records and help.** `DONE.md` and result files with token usage,
    follow-up suggestions, drafted fixes for `review/` tasks
    (`ai-propose`), project history (`ai-history`), asking an agent
    (`ai-ask`).
  - **Recurring work.** `ai-scheduled` jobs (template, monitor, planner),
    agents and routines with their permission model and memory.
  - **Plain markdown on disk**, editable with any program, readable with
    `cat`.
- G1. One Rust binary `ai` that is a Laravel Rust app: no argument starts the
  server, a command name runs a CLI command.
- G2. **CLI parity.** Every bash script, flag and exit code keeps working via
  compatibility shims (`ai-task`, `ai-eval`, `dtask`, …). CLI users lose
  nothing.
- G3. **Same data.** `~/tasks/` (path configurable, chosen at first launch and
  in settings) stays the source of truth, as plain markdown editable with any
  program. Same directories, same file formats, same lock files, same state
  files. The bash tool and the new binary can run against one tree at the same
  time during a migration.
- G4. **macOS and Linux are both first-class from phase 1**: the CLI, the
  headless server and the desktop app (Tauri builds for both). Teammates on
  Linux use the same binary. CI builds and tests on both.
- G5. Mac app: Tasks tab, Bots tab, live chat with takeover, branch sidebar.
- G6. Architecture ready for remote hosts (phase 6), without building them
  first.

Non-goals (for now)

- Windows. Rust itself compiles for Windows, but this engine is Unix by
  nature: `flock(2)` locks shared with the bash tool, detached `setsid`
  processes, Unix sockets for takeover, PTYs, bash shell providers, and
  `## Test Command` / `## Worktree Setup` lines that are shell scripts
  written for Linux/macOS. A Windows port would mean replacing each of
  those, plus WSL-or-not decisions for every project. Not planned; the
  Unix-specific parts stay behind small modules (`locks`, `process`,
  `pty`) so it stays possible.
- A multi-user/team server. One user per install; remote hosts are that same
  user's machines.
- Replacing the vendor CLIs (`claude`, `grok`, `codex`). Providers still shell
  out to them.
- Changing the task/brief/job/project file formats.

Anti-goals (would be a failure even if it works)

- A UI action that bypasses the **human review gate**: nothing generated by an
  agent reaches `inbox/` without a human click, exactly as today.
- Moving the source of truth into the database, so that editing a file by hand
  is ignored or overwritten.
- A UI that silently raises a routine's `## Permission` or an agent's
  `## Permission-Ceiling`, or publishes a routine without an explicit human
  action.
- Losing any of the bash tool's hard-won rules (CLAUDE.md "gotchas"): a port
  that is cleaner but re-introduces a fixed bug is worse than the bash tool.
- Changing the prompt delivered to existing tasks. Prompts must render
  byte-identical to the bash tool's for the same inputs.

## 3. Constraints carried over from the bash tool

These come from the bash tool's `CLAUDE.md` and are requirements of the port,
not suggestions. The porter reads that file in full before starting; the list
below is the index.

1. stdout and stderr of every agent call captured separately, never merged.
2. Auth cooldown marker per runner: `.auth-cooldown-<runner>`.
3. Project lock `.locks/<canonical-project>.lock` shared across runners, held
   for run + eval; inbox lock held milliseconds. Lock-wait timeout = deferral.
4. Unset `## Runner` → `default_runner`; never "any runner".
5. `## Depends-on` takes exactly one parent.
6. Auth-failure detection is tiered (strong vs broad patterns).
7. `ai-eval` exit codes 0/1/2/3/4/5 unchanged, each with its own branch;
   UNSATISFIABLE needs the `## Unsatisfiable Criteria` evidence section.
8. Deferrals burn no retry; `set_retries` shared by FAIL and unblock.
9. `ai-brief` has no write path into `inbox/`. `## Automation: auto` on a
   template job is the only one.
10. Agent-layer behaviour gated on `## Agent`; unknown `## Permission` is a
    hard skip; `read` enforced in code; memory ledger appended only on
    conclusive runs.
11. Worktree rules (10 of them): one worktree per brief, removal never loses
    work, nothing merges, base branch resolution order, etc.
12. Split grading (`eval_runner`/`eval_model`) and the `## Awaiting-Eval`
    resume.
13. `## Precondition` checked before the inbox lock; `dtask` never runs one.
14. No vendor name outside the provider modules.
15. The repository is public: no customer names, private paths or real agent
    definitions (they live in the private `agents_root` repo).

## 4. Approaches considered

- **A. Wrapper.** Keep bash as the engine, Rust app reads/writes `~/tasks/`.
  Cheapest start, but two languages forever, still not Mac-native (the
  scripts need GNU tools), and remote hosts would mean driving bash, tmux and
  cron over SSH. Rejected.
- **B. Full port, drop-in compatible.** Chosen by the user. One binary, same
  files and locks, shims for the old command names, the bash tool's own test
  suite as the parity proof.
- **C. Full port with a database as source of truth.** Breaks editing tasks
  with other programs and the teammate's live tree. Rejected.

Framework: Laravel Rust (user's choice) over Laravel Go. Rust also gives
Tauri for the native window.

## 5. Architecture

```
ai-utils-app/                      one Cargo workspace
  crates/core/                     plain Rust library: the engine, no Laravel types
    tree.rs        paths, directory layout, atomic moves
    taskfile.rs    task/brief/job/project/charter parsers (byte-compatible)
    locks.rs       flock(2) on the same lock files as the bash tool
    picker.rs      select_candidate, blocked chains, preconditions, worktree blocker
    providers/     trait Provider + claude, grok, codex (only place naming vendors)
    run.rs         one task execution (work phase, eval, outcomes)
    eval.rs        grading, exit-code semantics
    brief.rs       decomposition, criteria lint, repair pass, graph check
    scheduled.rs   is_due, template/monitor/planner, agent layer, routes
    worktree.rs    the worktree helpers
    prompts/       prompt templates, rendered byte-identical to the bash tool
  app/                             the Laravel Rust app (binary `ai`)
    src/console/   CLI commands, thin wrappers over core
    src/http/      JSON API + Inertia pages
    src/jobs/      short app jobs (decompose, propose, history, ask)
    resources/js/  React + shadcn/ui + AI Elements
  desktop/                         Tauri shell (macOS bundle)
  shims/                           ai-task, ai-eval, ai-brief, ai-briefs, ai-scheduled,
                                   ai-agent, ai-history, ai-ask, ai-propose, dtask, ai-init
  tests/parity/                    the bash tool's tests, run against the shims
```

`core` holds every rule; `app` only adapts it to the CLI, HTTP and UI. That
keeps the engine testable without booting Laravel, and keeps the beta
framework at the edges.

### 5.1 The binary and the CLI

Laravel Rust apps run a console command when given one and start the HTTP
server otherwise (`#[command("name")]`, clap arguments, `u8` exit codes,
`line`/`table` to stdout and status messages to stderr).

| Bash tool | New command | Shim keeps old syntax |
|---|---|---|
| `ai-task` | `ai task:sweep` (claim + launch) | yes |
| `ai-task --run FILE` | `ai task:exec FILE` (internal) | yes |
| `ai-task --unblock SLUG` | `ai task:unblock SLUG` | yes |
| `ai-eval` | `ai task:eval` (exit 0–5) | yes |
| `ai-brief` / `ai-briefs` | `ai brief:decompose [--all]` | yes |
| `ai-scheduled` | `ai jobs:run` | yes |
| `ai-agent` | `ai agent:list|show|validate|publish-plan` | yes |
| `ai-history` | `ai project:history` | yes |
| `ai-ask` | `ai agent:ask` | yes |
| `ai-propose` | `ai review:propose` / `--apply` | yes |
| `dtask` / `dtask -w` | `ai status` / `ai status --watch` | yes |
| `init` | `ai init` | yes (`ai-init`) |

Each shim is one line after its shebang (`shims/ai-ask` is the model):

```sh
AI_SCRIPT_DIR="$(dirname "$(realpath "$0")")" exec ai legacy:<script> -- "$@"
```

The shim passes its own realpath'd directory, so the legacy layout
(`config`, `providers`, `agents`) is the shim's directory, as bash's is the
script's; `ai` is found on `PATH`. A `legacy:*` command per script takes
the raw arguments after `--` and parses the old flags by hand: the framework reserves `-n`, `-q` and `-v`, so clap cannot
own them (spike, Task 1). Output text of the
read-only views (`dtask`, `ai-agent`) stays byte-identical where the bash
tests compare it.

Configuration: the same `key=value` format, read from
`~/.config/ai-utils/config` (first launch offers to import the bash tool's
`config`). The tasks folder is `tasks_dir` there, `TASKS_DIR` still
overrides. The Laravel `.env` holds only app settings (port, DB path).

On start the binary creates `~/.config/ai-utils/`, runs pending
migrations, and does not depend on its working directory: the desktop shell
and the scheduler pass settings as environment variables (spike, Tasks 2 and 5).

Database: one SQLite file in `~/.config/ai-utils/`, created on first run.
Holds app settings, hosts, UI preferences and a rebuildable search index.
Never task state.

### 5.2 Running agents (replaces tmux)

A task run must outlive the app window and the CLI call that started it, as
the tmux session did today. So a run is a **detached child process**
(`ai task:exec`, own session via `setsid`), not a Laravel queue job.

- It writes the provider's event stream to `run/<task>.events.jsonl`
  (additive file) and keeps the separate stdout/stderr captures the bash tool
  writes.
- It listens on `run/<run-id>.sock` for control messages (takeover, message,
  stop). The run id is short and recorded in `run/<task>.state`, because a
  Unix socket path is limited to 104 bytes on macOS. A second launch of a
  live run is refused.
- `task:sweep` stays the only claimer; the inbox and project locks are the
  bash tool's files, so a bash `ai-task` and the new binary never double-run.
- Mixed runs with the bash tool (claim safety only): the bash picker skips an
  inbox task whose tmux session is alive, and the new binary moves a claimed
  task out of `inbox/` under the same `inbox.lock`, so neither can claim the
  other's run. The new binary writes `run/<task>.state` with the same fields
  plus `pid=` and `host=`. Accepted cost during a migration: bash `dtask`
  labels the new binary's runs as orphans (it only knows tmux). The new
  binary recognises bash runs by their tmux session when `tmux` is present.
  tmux is not a dependency of the new binary.
- A global `max_parallel_runs` config key (default: unlimited, as today; the
  project lock is the real limit).

Laravel queues (SQLite `database` driver, no Redis) are used only for short
app jobs started from the UI: decompose a brief, draft a proposal, history,
ask.

The Laravel scheduler replaces the cron lines: `task:sweep` every
`sweep_interval_min` (default 15), `jobs:run` every minute (`is_due` still
decides per job). It runs inside the server while the app is open. For
headless use, Settings offers to install a launchd agent (Mac) or prints the
cron line (Linux) running `ai schedule:run`; it is never installed silently.

### 5.3 Live chat and takeover

The provider trait grows beyond the six bash functions:

```rust
trait Provider {
    // the six existing functions, same semantics
    fn run(&self, req: RunRequest) -> RunExit;          // exit code verbatim, 124 = timeout
    fn json_text(&self, capture: &Path) -> String;
    fn usage_table(&self, capture: &Path) -> String;
    fn is_auth_failure(&self, capture: &Path) -> bool; // tiered
    fn model_alias(&self, raw: &str) -> String;
    fn preamble_extra(&self, task: &Path) -> String;
    // new, optional
    fn capabilities(&self) -> Caps;                     // streaming, resume, input
    fn parse_event(&self, line: &str) -> Option<Event>; // normalised chat events
    fn resume(&self, session: &str, message: &str, workdir: &Path) -> RunRequest;
}
```

- Providers are compiled in (`claude`, `grok`, `codex`), **plus a shell
  provider**: a runner with no compiled provider but a
  `providers/<runner>.sh` file in `providers_dir` is loaded through the
  six-function bash contract (each call is one `bash -c 'source lib-shim;
  source <file>; <fn> …'`). That keeps "drop in a file to add a runner",
  which the bash tool documents, and lets the tests' `providers/stub.sh` keep
  working. Shell providers get no streaming or takeover.
- Streaming: Claude via `--output-format stream-json`, Codex via
  `codex exec --json` (already JSONL). Grok: to check. A provider without
  streaming still runs; the chat shows only the final report.
- **Takeover**: the human presses Take over. The run stops the agent at the
  next safe point, the timeout is suspended, and the chat input becomes
  active. Each human message resumes the same agent session with that
  message (Claude `--resume <session-id>`; Codex resume to check). **Hand
  back** sends the task to grading exactly as a normal finish would. The run
  holds the project lock throughout. A taken-over attempt is recorded in the
  task file's history like any other attempt, plus a `taken over` line in the
  result record so it is visible in `DONE.md`.
- Shown with AI Elements components (`Conversation`, `Message`, `Reasoning`,
  `Tool`, `CodeBlock`, `PromptInput`), fed from the normalised events over
  Reverb broadcasting. Reverb runs as a loopback-only child process
  supervised by the app. These components expect the Vercel AI SDK message
  shape; we map our events to their props and do not adopt the AI SDK
  runtime.

### 5.4 Worktrees and the branch sidebar

The bash tool already has `## Isolation: worktree` (one worktree and branch
`ai/<key>` per brief). The port keeps it as is. The app:

- turns it on by default for projects **created in the app** (writes
  `## Isolation: worktree` into the new project file); existing project files
  are not touched;
- shows, per project, its `ai/*` branches with `+added -removed` against the
  recorded base (`branch.ai/<key>.aiBase`), last activity, and state
  (running, waiting on sibling, needs merge, merged). Merged means
  patch-equivalent, as in the bash tool;
- keeps one branch per **brief**, not per task (the bash tool moved to that
  after per-task branches refactored the same code divergently);
- never merges. A "Open in…" action (editor, terminal, GitHub compare) is the
  user's path to merge.

The project lock still serializes one project's tasks: worktrees isolate
files, not the database or ports. Parallel tasks within a project is a later,
separate feature.

### 5.5 UI

Inertia + React + shadcn/ui + AI Elements, in a Tauri window. Dark,
dense, keyboard-first. The layout takes its cue from super.engineering (a
native agent control plane; the user pointed at it as the reference), adapted
to this pipeline's concepts. Inspired by, not a copy of, its look.

```
┌─ ◧ ⌕ ⟳   ‹ ›   ✓ Queue is clear      $4.73   ⚠ grok paused   ▶ Sweep ▾ ─┐
│ [Tasks] [Bots]     │ ✳ Billing CSV export (brief)  ⏱ ⚑ │ Changes 6 Review │
│ To review      3 ● │                                    │ Checks  Files    │
│ Needs you      1 ● │  You: Export invoices as CSV…      │ All Turns Commits│
│ Running            │  claude · Opus: decomposed into 3  │ A export.rs  +40 │
│  billing-csv-02 6m │  ┌ billing-csv-01  ✓ done        ┐ │ M routes.rs  +3-1│
│ Pinned             │  │ claude · ai/billing-csv       │ │                  │
│ Projects           │  ┌ billing-csv-02  ● running 6m  ┐ │ Setup Run Term.  │
│  oryn-admin      + │  │ [open live chat] [take over]  │ │ > composer test  │
│   ★ main           │  ┌ billing-csv-03  waits on 02   ┐ │                  │
│   ai/billing-csv   │  ┌ Ask / write a brief… ⌘L ──────┐ │                  │
│     +205 -22  14m  │  │ claude · Opus 5.5        ↑    │ │                  │
│  TechPlanr       › │  └───────────────────────────────┘ │                  │
│ ⚙ 📁               │ ⑂ ai/billing-csv  +205 -22   Criteria 4/4 ✓ [Merge ▾]│
└────────────────────┴────────────────────────────────────┴──────────────────┘
```

Top bar
- Queue status: "Queue is clear" / "3 queued, 1 running" / per-runner auth
  cooldown ("grok paused until 14:30"), blocked chains, preconditions
  waiting. Click opens the inbox (below).
- Cost: spend today, summed from each result's `## Token Usage`; click for
  per-project / per-runner breakdown.
- Sweep now (runs `task:sweep`), scheduler on/off, host picker (phase 6).

Left sidebar (Tasks tab)
- Attention sections: **To review** (agent-generated tasks in
  `backlog-for-review/`, waiting for the human gate), **Needs you**
  (`review/`, takeovers waiting, proposals ready), **Running**, **Pinned**.
  Unread dot when something changed since last viewed.
- **Projects**, each expanding to its main checkout (★) and its `ai/*`
  branches with `+added -removed`, age and state. `+` on a project = new
  brief.
- Bottom: settings, open tasks folder in Finder.

Center: one thread per brief
- A brief is the conversation: the user's brief text, then the
  decomposition, then one card per task ("Handed to claude · Opus ·
  ai/<key>") with its state (to review / queued / running / waits on X /
  done / needs review). This mirrors how super.engineering shows a request
  fanned out to agents.
- A task card opens the task's own tab: live chat (AI Elements) with the
  run's events, the task file (rendered, editable), evaluator verdict per
  attempt, proposal diff.
- Each tab can switch between **Chat view** and **Terminal view**. Terminal
  view is a real PTY in the worktree (xterm.js over the PTY bridge's own
  loopback websocket listener, since Laravel Rust has no raw websocket
  routes), running
  the user's login shell (`$SHELL -l`, not a hardcoded `bash`). Takeover
  can happen in either: in chat (resume the session message by message) or
  in terminal (the provider's own interactive CLI resumed on the same
  session).
- Composer at the bottom: write a brief or ask (runner, model picker, `@`
  to mention a file of the project). A brief written here is saved to
  `briefs/` like one written in an editor.
- Splits and tabs: several task chats side by side.

Right panel (per selected brief/branch)
- **Changes**: files changed on the branch vs its recorded base, grouped
  All / by **task** (our equivalent of "Turns": the commit each task made)
  / by commit, with an Unviewed counter.
- **Review**: acceptance criteria with the evaluator's verdict per
  criterion, criteria-lint warnings, the human gate buttons (Approve to
  inbox, Edit, Discard), and for `review/` tasks: feedback, proposal,
  Apply, Unblock.
- **Checks**: output of the task's `## Test Command` runs per attempt.
- **Files**: browse the worktree.
- **Setup / Run / Terminal**: the project's `## Worktree Setup`, named run
  targets (new optional `## Run` section in the project file, ignored by
  the bash tool), and a terminal.

Bottom bar (per branch)
- Branch, `+/-`, criteria passed, and one adaptive **Git action**: Open
  PR, View PR, Merge ▾ (strategies allowed by the repo), Delete worktree.
  These are human clicks only: the engine itself still never merges, as in
  the bash tool. Commit stays the engine's job (one commit per passed task).
  Forge: GitHub first (`gh`), others later.

Inbox (⌘I)
- Running / Ready / Needs you lists of notifications: task done, needs
  review, auth failure, precondition waiting, routine signal. Peek and act
  without leaving the current view. Native macOS notifications with
  Always / When not focused / Never.

Bots tab (same frame)
- Left: agents (from `agents_root`) with their routines; a dot when a
  routine is overdue or signalled.
- Center: an agent's charter (domain, sources, ceiling), its routines
  (kind, schedule, permission, last run, next due), the memory ledger as a
  timeline, monitor reports, and an **Ask** composer (`agent:ask`).
- Right: routine file editor with live **Validate**, and **Publish**, which
  shows the exact copy into `scheduled/` and needs a click. A permission
  above the ceiling is an error, never auto-raised.

Keyboard: ⌘K command palette, ⌘L focus composer, ⌘I inbox, ⌘N new brief,
⌘T terminal, ⌘E right panel, ⌘⇧E left sidebar, ⌘G git action, ⌘1/⌘2 Tasks /
Bots. Configurable later.

Native notifications (Tauri) replace `notify-send` on the Mac;
`notify-send` is still used on headless Linux.

### 5.6 Remote hosts (phase 6, designed now, built later)

- A host is the same `ai` binary running headless (`ai` with no command, plus
  `queue:work`/scheduler) on a VPS, with its own tasks tree and its own
  provider CLIs logged in.
- Pairing: the VPS prints a one-time code; the Mac stores the host URL and a
  token in SQLite. Transport: HTTPS, or an SSH tunnel the app opens.
- The Mac UI talks to every host through the same JSON API it uses locally;
  "local" is just host #1. The host picker in the top bar switches or merges
  views.
- **Delegate**: send a task file (and its brief) to a host. The host owns it
  from then on; the Mac keeps a read-only mirror. The project must be defined
  on the host (its project file points at a checkout there).
- Locks never span machines: a project runs on one host at a time, enforced
  by the owning host's project lock.

What this means for phases 1–5: the UI only goes through the JSON API (no
direct file access from the frontend), every API response carries a host id,
and runs are addressed by `(host, task)`.

## 6. Phases

0. **Spike (throwaway).** Laravel Rust app with: one custom command with a
   `u8` exit code; command run with only an SQLite DB; cold-start time of a
   command; an Inertia page with one AI Elements component; inside Tauri as a
   sidecar with `public/` and `resources/views/` bundled as resources
   (`APP_BASE_PATH`); one detached child process writing events and a socket.
   Outcome: go / adjustments to this design.
1. **Core port + CLI parity, macOS and Linux.** `crates/core` and the console commands, the
   shims, the bash tool's tests running against the shims, prompt renders
   compared byte-for-byte with the bash tool on fixtures, a mixed run
   (bash `ai-task` and new `ai task:sweep` on one throwaway tree).
2. **Server + Tasks tab** (read views first, then actions: approve, unblock,
   decompose, propose/apply).
3. **Live chat and takeover.**
4. **Bots tab.**
5. **Worktree default and branch sidebar.**
6. **Remote hosts.**

The desktop shell's children (server, Reverb, PTY bridge) exit when the
shell does, even on a signal (spike, Task 5).

## 7. Testing

- Parity: the bash tool's tests fall in two groups. Black-box tests (they run
  a script and check files, exit codes, output) run unchanged against the
  shims. White-box tests (they source `lib.sh` and call internal functions,
  cut a function out of a script, or compare with `git show HEAD:dtask`) are
  rewritten as Rust tests over `core`, keeping every scenario and fixture.
  Phase 1 starts by tagging each test into one group; that list is the
  parity bar, and phase 2 starts only when all of it passes.
- Stub runner: the tests' `providers/stub.sh` works through the shell
  provider; a Rust `stub` provider exists for `core` unit tests.
- Prompt goldens: render every prompt in both implementations for a fixture
  tree, `cmp` them.
- G0 scenarios as end-to-end tests with a stub runner: unattended sweep
  through a dependency chain, FAIL then retry with feedback then PASS, retries
  spent to `review/`, auth failure pauses one runner only and the queue
  resumes after the cooldown, usage limit pauses until the reset time,
  grader down then grade-only resume, `dtask` output for each state.
- CI matrix: macOS and Linux for every test.
- Interop: bash and Rust claiming from one tree, locks respected.
- `core` unit tests per module, especially every gotcha in §3.
- Never run against a live `~/tasks/`; tests use temporary trees.

## 8. Calls made by Claude (open to correction)

- New repository `ai-utils-app`, separate from the bash tool; the bash tool
  is read-only reference.
- Binary name `ai`, command names in §5.1.
- Agent runs are detached processes, not Laravel queue jobs (they must
  outlive the app); queues only for short app jobs.
- Config moves to `~/.config/ai-utils/config`, same format.
- Worktree on by default only for projects created in the app.
- Takeover ends in normal grading on hand-back.
- Mixed runs guarantee claim and lock safety, not correct bash `dtask` labels
  (§5.2).
- Bash provider files stay loadable through a shell provider (§5.3).
- Parity bar: black-box tests unchanged, white-box tests ported (§7).

- The Mac app starts with its own tasks folder (user's choice A): projects
  point at checkouts on the Mac. The existing Linux tree keeps running under
  the bash tool and becomes reachable as a remote host in phase 6. First
  launch imports the bash tool's `config` and the project files the user
  picks (working directories to be re-pointed), nothing else. Phase 1
  builds and tests on macOS and Linux; the headless scheduler (launchd on
  Mac, cron/systemd timer on Linux) ships with phase 2. The mixed-run
  interop test runs on Linux CI, where the bash tool works.
- UI inspired by super.engineering (§5.5). Merge / PR are human-clicked git
  actions in the UI; the engine never merges.
- Takeover available in chat and in a real terminal (§5.5).
- New optional project section `## Run` for run targets; the bash tool
  ignores unknown sections.

## 9. Left to the builder

- Crate choices (flock: `rustix`/`fs4`; process spawn; socket protocol).
- Exact event schema for the chat stream.
- Exact module boundaries inside `core`.
