---
id: core-terminals
type: submodule-design
title: Terminals
parent: module-core
paths: ["src/pty.rs", "src/pty_host/", "src/program_status.rs", "src/terminal_screen.rs", "src/terminal_history.rs", "src/snapshot.rs", "src/snapshot_format.rs", "src/interaction.rs", "src/terminal_colors.rs", "src/terminal_replies.rs", "src/terminal_modes.rs", "src/terminal_images.rs", "src/snap.rs", "src/shell_ports.rs", "src/shell_ports.c", "src/terminals.rs", "src/daemon/input.rs", "src/daemon/shells.rs"]
status: active
---

## Responsibility

Own PTYs, screen models, bounded history/replay, snapshot encoding, shell tabs
and terminal transport. Own the shared terminal namespace and the
`terminals`, `shell`, `peek`, `send` and `wait` command implementations.
Agent launch recipes and lifecycle policy belong to Agents and sessions.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/pty.rs`, `src/terminal_screen.rs`, `src/terminal_history.rs`,
  `src/snapshot.rs`, `src/snapshot_format.rs`: terminal engine, screen/history and snapshot format.
- `src/pty_host/`: private protocol, PTY/headless-model runtime, bounded input
  receipts and orphan checkpoint lifecycle. Its wire contract is in
  [protocol.md](../../src/pty_host/protocol.md). Program-report parsing is shared
  through observations.rs; the server wrapper binds its board run identity.
  The dedicated host executable exposes private authenticated discovery and
  reconnect. Its signed immutable launch copies survive bundle replacement and
  remain until confirmed retirement and exit acknowledgement. `facade.rs` owns
  the synchronous terminal API over an authenticated connection actor. Agents,
  shells and Run tabs use it; direct checks do not.
  `disk_history.rs` stores bounded compressed shell overflow; shell integration
  resources are configured by the owning host executable.
- `src/program_status.rs`: bounded OSC 7501 observation and live per-ID records,
  and the sanitized OSC 0/2 title, compiled as `pty::program_status`.
- `src/interaction.rs`: bounded wake-input queue and input filtering.
- `src/terminal_colors.rs`, `src/terminal_replies.rs`: shared app/daemon colors,
  streaming color queries and duplicate-reply filtering.
- `src/terminal_modes.rs`, `src/terminal_images.rs`, `src/snap.rs`: terminal
  mode handling, image support and screen export.
- `src/shell_ports.rs`, `src/shell_ports.c`: shell listener discovery.
- `src/terminals.rs`: shared HTTP/CLI namespace and terminal commands;
  compiled as `daemon::terminals` through a path declaration.
- `src/daemon/input.rs`, `src/daemon/shells.rs`: input, screen queries,
  WebSockets, frozen previews, resizing and shell allocation/closing.

## Interfaces

Agents and sessions spawns/stops PTYs, persists snapshots and handles wake
under its lifecycle lock. Board consumes terminal observations for derived
status. HTTP API wires the handlers and defines payloads; CLI wires command
parsing and supplies its HTTP client. App and Web consume terminal streams.

## Invariants

- Viewers render on demand; hosted PTYs and authoritative screens stay in the
  host. Agents, shells and Run tabs are hosted. Direct checks retain their
  server-owned logging, cancellation and final reader drain.
  Protocol replies and focus/mouse events do not wake frozen agents.
- Only `spawn_check` creates a direct terminal in production; test-only spawns
  support plain PTY fixtures. Check tabs retain screen handoff between commands,
  sizing, mode resets, quiet time and the shared shell routes' foreground and
  port observations. Program reports, chat titles, session binding, input
  generations and suspension are hosted features. Checks expose no reports,
  title or binding, keep generation zero and reject pause/resume.
- The terminal's owning backend answers OSC 10/11/12 queries (foreground, background, cursor) and
  OSC 4 palette queries for indexes 0–15 for every agent and shell PTY, even
  before a viewer connects. Queries can span PTY reads; replies preserve BEL or
  ST termination. Saved output is never processed as a new query.
- App and daemon share terminal defaults: foreground/cursor `#dce0e5`,
  background `#0c0f14` and Ghostty's base16 palette. Agent and shell environments
  include `COLORFGBG=15;0`, `TERM=xterm-256color` and `COLORTERM=truecolor`;
  `TERM_PROGRAM` is omitted.
- `TerminalSettings::DEFAULT` in `src/terminal_colors.rs` owns all color and
  terminal environment, font and behavior defaults. Global config's `terminal`
  section supplies overrides; project sections do not. The daemon reloads the
  section at startup and config reload/save, and holds one replaceable value in
  `App::terminal_settings` (`Arc<RwLock<TerminalSettings>>`). Agent, resumed
  agent and shell PTY responders share that handle and read its current colors;
  launch and setup environments copy its current TERM/COLORTERM/COLORFGBG values.
  Replacing the value updates replies from existing direct PTYs at once,
  including pending split queries. A host, and so its hosted PTYs' replies,
  receives the new value when it next creates a terminal or accepts input. Environment changes take effect on subsequent process launches.
  COLORTERM and COLORFGBG can be omitted; auto COLORFGBG follows background
  lightness. History reads respect the configured scrollback line limit.
- Viewer CSI/DCS and OSC 10/11/12/4 replies are discarded before PTY input.
  The owning backend alone answers DA/DSR, XTVERSION, kitty and color queries,
  including split queries across a server disconnection. OSC 52 reads remain
  denied; clipboard replies from viewers are discarded too. Bracketed paste
  preserves literal OSC text. A lone Escape key is forwarded after 20 ms.
- Agent and shell IDs resolve through one terminal namespace. Frozen agents
  expose their own saved screen; a missing snapshot is explicit.
- Every live agent/shell output stream accepts OSC 7501 with BEL or ST across
  read boundaries, without modifying screen bytes. The Ghostty 0.8.0 Rust API
  lacks a report event, so the daemon observes these sequences separately.
  Reports replace records by hierarchical ID; clear removes a subtree or the
  entire terminal set. App names inherit from ancestors. Invalid reports are
  ignored. Protocol size limits bound parsing and storage to 256 records;
  decoded messages reject controls and are capped at 240 Unicode characters.
- Records belong to a live process, not a snapshot or screen. Full reset clears
  them; prompt start drops working/blocked records. Process exit drops every
  record, and a new agent run/session clears old records. Initial session
  discovery keeps records from the same process. Terminal list/CLI JSON exposes
  the current `program_status` array, including shell records for tooltip use.
- The same observer keeps each terminal's last OSC 0/2 title (BEL or ST,
  split reads; OSC 1 is ignored). It is sanitized on receipt: controls become
  spaces, leading spinner/status glyphs go, whitespace collapses and it is
  capped at 80 characters. An empty title clears it; one cut short by another
  escape is ignored. Exit, full reset and a new agent run/session clear it, a
  previous process's title never answers for a newer run, and snapshots never
  restore it. `/api/state` and terminal list/CLI JSON expose it as
  `chat_title`; it is a display label, never a command, path or identity.
- Human input can wake a resumable agent once, with a bounded ordered queue.
  Resize does not wake; settled tasks reject input.
- Replay/history are bounded. Snapshot encoding includes its saved grid;
  resizing and replay must preserve terminal content and ordering.

## Hosted terminal contract and change C

Upgrade fixtures and macOS bundles share checksum-pinned Ghostty source, offline Zig packages and a global Zig cache under `$TREADLE_HOME/tools` (default `~/.treadle/tools`); prepare with `python3 scripts/pty-host-upgrade-fixture.py --repo . --prepare-cache`.

`Host::create_info` accepts a durable creation nonce and returns the host's
terminal/run target. Persist that association before `Host::reattach`; the
latter attaches a presentation checkpoint and observes the same process without
typing or resizing. Shell records verify host identity, tenant, workspace,
nonce and target before registration. A socket/authentication failure does not
authorize a cold restart. Confirmed dead hosts can supply private durable exit
receipts/checkpoints. `closed_when_idle` retains a readable tab and never wakes
it implicitly. `transport_error` projects lost control without inventing an exit.

Attachment orders a presentation checkpoint at cut S before tail S+1. Existing
viewers receive the same replacement cut; bounded transport lag requests another
checkpoint. Presentation contains both screen buffers, styles, modes, images and
parser continuation, with no old bell, clipboard or notification effects. Display
fitting parses at the saved grid and discards generated events. A passive fit
never changes the PTY; only the existing controller's resize path does so.
Cold snapshots retain their separate sanitization of input modes.
Their `TREADLE2` envelope stores the saved grid, portable VT screen bytes,
native model and plaintext history. Header bytes 16..20 hold a little-endian
native model format number. Format 0 remains ghostty-vt 0.8.0, including files
written before the tag was named. Keep writing 0 until the native format changes:
older PTY hosts can outlive server updates and reject nonzero tags.
An unknown tag or an undecodable model leaves the screen and history readable.
Restore rebuilds from VT at the saved columns and rows, logs one line with the
fallback reason, and applies the same cold-snapshot sanitization. Saving again
captures a native model in this build's format. This also covers archive.db
`@snapshot` blobs, their previews and `settle --undo`. Invalid envelope lengths,
grid sizes and history JSON still fail decode.
The current host's durable `<terminal>.checkpoint` uses the separate
`TREADLE-HOST-CHECKPOINT-1` presentation format; its native model decodes clone
only models created in the same process. Neither checkpoint nor wire protocol
changes with the cold-snapshot tag.
Image replay preserves the child's saved cursor, origin mode, margins and
pending wrap. Exporting a hidden primary buffer restores its saved cursor;
mode 47 would instead copy the alternate cursor into that buffer.
Exit seals the output sequence. Late mode resets or settings changes are
no-ops after exit, so the saved checkpoint and exit ACK still name the final
cut. A pause or resize that races with exit cannot append another model event.

The shared 64 MiB allocator covers retained in-memory history across host
generations. Agents receive at most 1 MiB each and never create history files.
Their durable exit checkpoints and cold previews save the live grids only;
memory scrollback is not persisted as terminal history.
Shells and Run tabs divide the remaining memory fairly. Oldest shell rows evicted
from memory move to independent zstd records in `<terminal>.history.zst`, with
a fixed 100 MiB compressed-file cap and oldest-record eviction. The disk index
is scanned rather than retained in RSS. Both live screens, cursor, modes and
current images remain outside eviction. Storage errors are explicit in host
history observations; they do not refuse a terminal or trim a live screen.

`GET /api/terminals/{target}/history?before=0&lines=200` returns plain-text rows,
an absolute `before` cursor and `has_more`. Continue with the returned cursor;
new output does not shift it. Pages accept 1–1000 lines and stay subject to the
wire response cap. Host `read_history` serves memory plus disk, including a
closed shell's archive. Normal screen reads keep their configured line limit;
initial checkpoints include retained memory rather than replaying the disk file.
Removing a tab or settling its task persists association removal before exit ACK
deletes the host's record, checkpoint and spill file. Server detach is not ACK.

Agent launches (`src/daemon/dispatch.rs`) and Run tabs
(`src/daemon/workspace_run.rs`) go through the facade. They persist the creation
nonce and target before kickoff and reconcile known sessions before cold
restoration. Terminal settings reach the host through `Host::configure` at
creation and before each input write; a reload alone sends nothing. Machine server owns the update
transaction and host generation policy. The native app pages earlier history
when a shell/Run pane scrolls past memory, fits passive panes from the
canonical grid and renders `closed_when_idle` and `lost_control`
([App](../../app/SPEC.md)).

The change-C measurements are recorded alongside the host probe under
`src/pty_host/measurements-change-c.json`. They measure dedicated debug hosts and
fake children, separate from the integrated server measurements recorded by
B7. The user approved the recorded B2 measurements on 2026-11-10, reported by
the workspace lead: memory history/disk history/noisy host RSS in MiB were
0.98/0/10.94 for one agent, 13.29/0/25.70 for one shell, 42.80/0/64.02 for six
mixed terminals, 62.98/8.87/107.41 for 24 mixed terminals, and
62.98/8.87/114.23 for 24 across two host generations. This approval covers
those dedicated-host fixtures. The user separately approved B7's integrated
1/6/24-terminal measurements on 2026-11-11; they are published in the
[PTY host research](../research/pty-host.md#b7-post-fix-measurements-2026-11-11).

Hosted transport coverage includes controller takeover with the same paused
PID, title, grid and input generation; rejected stale input and callbacks;
recovery of a lagged viewer from a fresh checkpoint; Unicode and images across
alternate/primary buffers and passive grids; and reading/acknowledging an orphan
idle-close receipt after the host incarnation is gone. The same configured
Core/App checks also exercise query ownership, clipboard denial, stopped input,
fair history allocation, compressed overflow and cold-preview sanitization.
