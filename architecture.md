---
id: architecture
type: architecture-design
title: treadle architecture
parent: goal
status: draft
---

## Compatibility before release

Treadle has not shipped its first release. Do not add compatibility shims,
config migrations, old record translations or fallback file formats. Keep one
current format and report unsupported input as an ordinary error. One-time
machine conversions stay outside the product. Malformed-file recovery remains
error handling. The `root` API id names the Default workspace, and
`hibernate_root` remains a current setting. Legacy `orchestrator`, `root_role`
and `--no-root` input is accepted and ignored.

## Modules and dependencies

Ownership follows the current code maps in [Core](src/SPEC.md) and
[App's design](app/DESIGN.md). The native App is the desktop client.
Parent modules own only their listed shared files, not their children's files.

| Module / spec ID | Spec | Uses |
| --- | --- | --- |
| Core / `module-core` | [Overview](src/SPEC.md) | Composes its ten features below |
| Board / `core-board` | [Board](src/daemon/board.md) | Agent lifecycle/measurements, terminal observations, API persistence helpers |
| Merge queue and checks / `core-merge` | [Merge](src/daemon/merges/SPEC.md) | Board/git records, current reviews, check terminals and repair workers |
| Review / `core-review` | [Review](src/daemon/review/SPEC.md) | Board acceptance/evidence, prepared trees, reviewer lifecycle and guarded sends |
| Memory / `core-memory` | [Memory](src/memory/SPEC.md) | Board spec ancestry, brief recall and scoped note stores |
| Computer use / `core-cua` | [Computer use](src/cua/SPEC.md) | Native window/input/capture APIs and permission observations |
| Machine server / `core-machine` | [Machine server](src/daemon/machine/SPEC.md) | Tenant routers, transport, app lease and session preservation |
| Agents and sessions / `sessions-and-profiles` | [Agents and sessions](src/daemon/agents-and-sessions.md) | Board records, PTYs/snapshots, CLI guide |
| Terminals / `core-terminals` | [Terminals](docs/modules/terminals.md) | Session wake/locking, Board records, CLI client |
| HTTP API / `core-http-api` | [HTTP API](src/daemon/SPEC.md) | Board, session and terminal handlers; CLI skills installer |
| CLI / `core-cli` | [CLI](docs/modules/cli.md) | API client, Board scan/watch, terminal commands, session hooks |
| App / `module-app` | [Overview](app/SPEC.md) | Core's HTTP/WebSocket contract; common native transport/layout/menus |
| Windows and projects / `app-projects` | [Projects](app/src/ui/project_window/SPEC.md) | App context/transport, workspace grouping, Sessions, Settings, notification clicks |
| Workspaces sidebar / `app-workspaces` | [Workspaces](docs/modules/app-workspaces.md) | App transport/rows, project selection, terminal tabs and reports |
| Terminals / `app-terminals` | [Terminals](docs/modules/app-terminals.md) | Core terminal streams/snapshots, preferences and workspace selection |
| Workspace report and Merge tab / `app-report` | [Reports](app/src/workspace_report/SPEC.md) | Core reports/reviews/checks, App evidence and file/image viewers |
| Specs and Changes / `app-specs-and-changes` | [Inspector](app/src/ui/specs/SPEC.md) | App rows/transport, project polling, workspace selection, Core specs/diffs |
| Settings / `app-settings` | [Settings](app/src/settings/SPEC.md) | App window/context, Core config/profiles/skills, notification delivery |
| Sessions / `app-sessions` | [Sessions](app/src/monitor/SPEC.md) | Project entities, App transport, Settings, Notifications |
| Notifications / `app-notifications` | [Notifications](app/src/notifications/SPEC.md) | Polled task/review views, Settings preferences, project selection |
| iPhone / `module-ios` | [iPhone](ios/SPEC.md) | Core Remote v1 HTTPS/WebSocket contract; shared mobile fixtures |

These are ownership boundaries inside the existing crates, not new crates.
The one extra process, the PTY host, is a second Core binary owned by
Terminals. Daemon areas share `App`; native panels share the root view and
transport. App's snapshot reader also compiles Core's `snapshot_format.rs` by
path; Core Terminals remains its sole owner.

### Spec locations and task placement

A feature owns one folder and its `SPEC.md`; its owned-file list may include
related sibling files. When its tasks keep touching unrelated folders, or it
passes about 50 recorded steps, split it by feature. Specs for flat code may
stay in `docs/modules/`. Board, Agents and sessions, CLI, HTTP API and Core
Terminals keep their existing IDs and locations.

There are two ownership levels: modules (Core, App and iPhone), then features.
Anything smaller is a task, not another spec level. Specs tree rows show only
names; paths belong in tooltips, accessible labels and the preview header.

Each module/submodule lists its exclusive owned files and owns its own spec.
Tests stay with the file they exercise. The former Sessions and profiles node
is folded into Agents and sessions, keeping `sessions-and-profiles`; its old
document remains a detailed reference without a second graph node.

Keep existing module and feature IDs stable, including `core-board` and
`app-workspaces`. Re-parent only draft and active task-specs in `.treadle/tasks/`
to the feature owning the change. Leave settled history and memory note areas
alone; new notes may use the new IDs. Write no migration code. Native review-tree
presentation belongs to `app-specs-and-changes`; scheduling/verdict policy
belongs to `core-review`, and report/human-review screens to `app-report`.

## Processes today

| Process | Lifetime | Owns |
| --- | --- | --- |
| **server** (`treadle server`) | One per machine, owned by the app lease; `--no-lease` for headless use. | Board, specs, profiles, git/worktrees, agent events, launch/session/wake policy, check PTYs and runners, and the canonical status and update observation. Serves HTTP and WebSocket to clients. |
| **PTY host** (`treadle-pty-host`) | One per machine per host generation: normally one, at most two while an old generation drains. Started by the server; outlives a server update. | Agent, shell and Run tab PTYs and their children, headless Ghostty models and query replies, retained history, input receipts and orphan idle-close checkpoints. Speaks only to the server, over a private Unix socket. |
| **App** (`treadle-app`) | Native app windows. | GPUI workbench, Ghostty-backed terminal viewers, projects, Settings, notifications and menu bar. Shipped as `Treadle.app`. |
| **CLI** (`treadle`) | One per command. | The human's and any agent's interface (HTTP), and the agents' file channel. |

The app starts the server with `setsid` and holds a heartbeat WebSocket lease.
Normal quit releases it and hibernates every tenant before process groups end.
Losing the app lease keeps the server running while any tenant has active work,
including user needs, checks, merges, reviews and starts. Once every tenant is
idle, it stops after the configured idle grace (600 seconds by default). Busy
work restarts that countdown; reconnect cancels expiry. Headless
`server --no-lease` ignores it.
Each tenant retains its own `.treadle/`, config and git failures. Global config
edits notify tenants in-process. One private machine socket serves HTTP and
WebSocket requests, routed by `X-Treadle-Project`; the app opens/closes tenants
through `/api/projects`. See [the contract](docs/contract.md).
Opening a tenant starts no new agent and writes no `ROOT.md`. The main checkout
is Default for shells; `dispatch root --profile <name>` explicitly starts an
agent there without a brief or kickoff. Any agent can drive the board with
`help agent drive`, `watch` and the board commands.

Agents (Default, task, guest and reviewer runs), shells and workspace Run
tabs run in the PTY host. Checks stay direct server-owned PTYs. The server
keeps adapter policy, known sessions, wake queues, check runners and the one
canonical status. The host's private wire contract is in
[protocol.md](src/pty_host/protocol.md); the approved design, its evidence and
its measurements are in [the PTY host research](docs/research/pty-host.md).

A new app build still requires a new server binary. A server that reports the
`pty-host-handoff-v1` in its update capabilities updates by handoff: it prepares a cut,
detaches without stopping any child, and the replacement attaches every live
host generation before restoring or automating anything. Compatible busy
agents keep their PIDs, sessions, screens and background tools; only active
checks and incompatible or unknown hosts block. The app reports completion
only after the replacement acknowledges reattachment.

**First release:** v0.1.0 servers announce their `build_id` and a `capabilities`
list containing `pty-host-handoff-v1`. The build ID, capability list, update
phase names and handoff routes form the stable update contract, so later apps
can update a v0.1.0 server. Live update requires a handoff both sides implement.
When builds differ and no handoff is shared, the only update path is explicit
“Restart now”, which warns that it pauses running agents. Shutdown saves screens
and session IDs; working/waiting agents resume with a restart nudge unless the
app setting is off, and idle agents stay hibernated.

Quit, project close and lease expiry still close every tenant: agents
close-hibernate and shells and Run tabs stop. If the server crashes or is
killed, hosted terminals keep running. While no server is connected, each
terminal closes only after 60 minutes without PTY output, saving its last
screen to disk; output resets that timer. Agents then wake explicitly in their
known conversation, and quiet shells and Run tabs are closed when idle, not
lost. Checks do not survive an update (they block it), and a host crash loses
that generation's terminals. Terminals still checkpoint every 30 seconds and
on idle transitions.

The terminal's owning backend alone answers terminal queries: the host for
agents, shells and Run tabs, including while no server is connected, and the
server for direct checks. App viewer engines write no query replies, while
retaining clipboard, bell, title, cwd and notification effects, including when
hidden. The server also rejects viewer reply input.

## Workbench

`.treadle/` in the main worktree is git-excluded. It holds:
- `config.json`: profiles (agent, model, approval, description), the review gate
  and policy;
- `state.json`: the board;
- `daemon.json`: how clients find the daemon;
- `tasks/<slug>.md`: local ThinkRail task-specs, archived under `tasks/settled/`;
- Default's `events.jsonl` and `root.json` session record.

Each task worktree has its own `.treadle/` with `task.json`, `TASK.md` and
`events.jsonl` for the task that owns it. A guest agent in the same worktree
gets `TASK-<id>.md` and `events-<id>.jsonl`. Open question: should
`config.json` be committed, so a team shares one profile setup, while the board
stays local?

## Channels

- **Agents to the daemon:** they append JSON lines to their own events file in
  their worktree, via `treadle step …` and agent hooks. This works inside any
  sandbox (codex blocks network) and survives daemon restarts. The daemon tails
  it.
- **Agents, CLI and UI to the daemon:** HTTP over `$TREADLE_HOME/run/treadle.sock`. TCP is opt-in and authenticated. Terminals use
  a WebSocket: the first frame is a checkpoint exported from the terminal's
  model, then output streams live, with `input` and `resize` going the other
  way. The server and hosts talk over private, authenticated Unix sockets,
  never TCP.

## Agent adapters

Each CLI agent gets one adapter, and every agent difference lives there:

- **Launch:** binary lookup, using PATH without cmux shims, and env without the
  parent session's markers (`CLAUDE_CODE_CHILD_SESSION` and similar).
- **Kickoff:** automatic sessions type it once the TUI settles and no dialog is
  up (Claude, Smith), or pass it as an argument (Codex). Manual workspace creation
  and prompt-less added agents persist `manual:true`: no kickoff, argv prompt or
  injected brief, including after wake. Environment and Claude status hooks stay.
  Treadle launches manual Codex without a prompt or `resume` subcommand. On
  2026-11-09, Codex 0.167.0 was verified through Treadle's adapter and dispatch
  path with a disposable repository, `TREADLE_HOME` and private
  `server --no-lease`. After Treadle handled folder trust, the composer was empty;
  nothing was typed before the human's first message, which received
  `FIRST_TURN_OK`. Default pause-mode hibernate/wake kept the same process and
  conversation. Close-mode hibernate exited cleanly; wake launched
  `codex resume <id>` in a new process with the same conversation, which recalled
  `MARIGOLD-794` on the next human message. Both wakes left an empty composer
  with no kickoff or injected brief. The earlier startup failure
  (`could not create PATH aliases: Operation not permitted`) came from the
  agent sandbox, not Treadle; the successful probe ran outside that sandbox.
  No picker is typed into and the shared app-server is never stopped or restarted.
- **Status:** hooks where the agent has them (Claude Code via `--settings`),
  otherwise output activity. A dialog on screen (trust, approval, y/n) always
  means needs-you.
- **Stop:** interrupt the turn, then quit, then close the PTY. Codex ≥0.165 keeps
  its sessions alive in a shared app-server daemon, so closing its PTY alone
  leaves the agent working.
- **Resume:** record the agent's session id at launch and resume it after a
  crash. Claude supports `--session-id` and `--resume`, codex `resume`, smith
  `--resume`.
- **Hibernate:** stop the process but keep its session id and last screen.
  Waking it, or typing into it, resumes the same session; typed input waits in
  a bounded queue until the resumed agent is ready.
- **Brief:** TASK.md names the treadle binary by absolute path, because agents'
  login shells rebuild PATH.

## Specs and the board

The spec graph is read from frontmatter in the main worktree. Its `parent`
links give the structure view: goal, architecture, modules and submodules.
Tasks attach to a spec by id and own their steps, and progress rolls up through
every ancestor. Specs describe the program; the board describes the work.

One level below a module, planned work is a local `task-spec` imported with
`task create --spec`. The shared parser in `specs.rs` extracts frontmatter,
strict Acceptance and Steps lists, and verbatim prose. The daemon loads the
file at creation and refreshes it before the first dispatch, which requires
human approval through `status: active`. That first dispatch fixes the board's
copy. Worker briefs render from the board thereafter, including added steps,
so worktrees never need the original local spec file.

Review briefs embed the stored acceptance checklist. The CLI and daemon both
require one typed ruling per AC and reject a pass with failures. Review-wake
includes failed ids and notes above its existing findings summary. Detailed
task views project the latest rulings; `show` returns the spec, steps,
verification and review together. Task sequencing belongs to the board driver;
there is no task dependency graph and worker-spawned helpers stay outside it.

## Invariants

- One workspace is one worktree on one branch. Several agents can share it (the
  owner task and guests, such as a reviewer), each with its own task, terminal,
  brief and events file. The agent driving the board declares owned and shared
  paths to keep their edits apart.
- With the review gate on, a task is announced ready on its reviewer's verdict,
  not when its work steps complete. Merging happens only by command
  (`treadle merge`), run by the user or their agent. Merge settles the workspace
  by default; `--keep` keeps it after landing.
- Worktree tasks run in their recorded workspace. Default agents and shells
  run in the main project folder.
- Task-spec files define planned work; the board owns progress and fixes the
  definition after first dispatch. Agents' own todo lists are not mirrored.
- Only terminals on screen are rendered; the host (or the server, for checks)
  keeps everything else as headless terminal models and bounded history.
- Live terminal connections begin with a model-derived checkpoint at an atomic
  cut, then stream output after it; a lagging viewer gets a fresh checkpoint.
  Closed agents expose saved previews; the native viewer fits a local snapshot
  at its recorded grid before restoring its screen. Input filters distinguish
  typing from protocol/focus/mouse replies before waking a frozen agent.
- Retained in-memory terminal history shares one 64 MiB machine-wide budget
  across host generations. Every agent always starts; with more terminals each
  keeps less old scrollback. Agents keep at most about 1 MiB each, in memory
  only. Older shell and Run tab history moves to a compressed per-shell file of
  at most 100 MiB, still reachable by scrolling up. Live screens are never
  trimmed, and memory never refuses or limits an agent or terminal.

## PTY host invariants

These hold for hosted agents, shells and Run tabs. The
[research record](docs/research/pty-host.md#b8-reconciliation-2026-11-11)
maps each to its code and tests.

- The host owns each PTY's terminal model and is the only thing that answers
  terminal queries (DA, DSR, XTVERSION, kitty keyboard, OSC 10/11), including
  queries split across a server disconnection. Viewers never answer. Raw
  replay made every attach re-answer old queries: zsh ran a stale `>|ghostty`
  reply as a redirect, and a replayed OSC 52 read leaked the clipboard into a
  shell.
- On attach, a viewer gets a checkpoint of the screen and scrollback, fitted to
  its own size from the canonical grid, not raw history. Raw bytes drawn at
  another width garble TUIs such as Codex until they redraw. A passive viewer
  never resizes the child.
- Clipboard reads (OSC 52) from agents are denied. Bell, clipboard-write and
  notification effects are live only and never replayed from a checkpoint.
- One server controls a host at a time. Controller epochs fence stale
  connections, input and callbacks; repeated input operation IDs never write
  twice. No input is replayed automatically after a reattach.
- Host identity and terminal associations are durable before kickoff and are
  authenticated before cold restoration. A socket, authentication or version
  error never authorizes a duplicate launch, and no pre-host process is adopted.

## Borrowed pieces

- **From Forge** (MIT, same owner): git worktree and merge plumbing (`src/git.rs`),
  plus the review flow, CI gate and conflict-handling design for requirement 6.
- **Compatibility with ThinkRail**: Treadle is an independent implementation
  inspired by ThinkRail's spec-first workflow and reads ThinkRail-compatible
  Markdown frontmatter (`id`, `type`, `title`, `parent`) in `src/specs.rs`.
