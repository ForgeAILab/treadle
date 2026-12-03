# Changelog

All notable changes to Treadle are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-11-27

The first release. Treadle is a macOS workbench for running several CLI coding
agents on one repository, each in its own git worktree and its own native
terminal. Everything below is new.

### Install

- `Treadle.app` for Apple Silicon Macs (macOS 13+), bundling stripped
  `treadle-workbench`, `treadle` CLI, and `treadle-pty-host` binaries. The app
  is signed but not notarized; see
  [Install a release](README.md#install-a-release) to open it the first time.
- The iPhone and iPad companion ships as source. Build and install it with a
  free Apple ID, as [ios/README.md](ios/README.md) describes.

### Projects and workspaces

- Open folders and Git projects in one window. Default is the main checkout;
  each workspace is a git worktree on its own `treadle/<name>` branch.
- Start a workspace with a shell, an agent, or a written request. Agents plan
  requests in 2–6 steps before editing, and optional plan approval (`approve-plan`)
  gates both request workspaces and spec-defined tasks before work starts.
- Default's Home and Overview show every workspace's status, live progress, and
  which ones need you; Go to Workspace (`Cmd-P`) jumps across open projects.
- Skeleton loading views appear across the sidebar, status bar, Specs, Changes,
  and panes while connecting to the server.
- `.worktreeinclude` copies selected ignored files (such as `.env` or a code
  index) with APFS copy-on-write clones, and `worktree_setup` runs a command
  before the agent starts.
- Overlap detection shows when two workspaces have conflicting edits, and a
  workspace can wait for its peer to finish before resuming.
- One detached machine server hosts every open project with a dedicated
  `treadle-pty-host` process. Compatible agents and shells survive server
  upgrades via live PTY handoff. Normal app quit pauses agents and stops the
  server; after a crash or disconnect, busy projects hold the server open and
  idle projects wait 10 minutes (600 seconds by default) before stopping.

### Agents and profiles

- Claude Code, Codex, Smith, pi, and Grok Build run unmodified in real
  terminals, alongside plain shells and custom adapters. Treadle finds agents
  on PATH, tracks available updates, and marks missing ones as not installed.
- Profiles combine an agent, model, approval policy, and description. Profiles
  layer globally and per project, and native Smith and Codex profiles are
  imported automatically.
- Each agent reports working, idle, waiting (needs you), or stuck status from
  hooks, `OSC 7501` status sequences, and terminal activity.
- Agents survive app restarts and server handoffs. Hibernated agents keep their
  session and last screen; waking or typing into one resumes the conversation.
  Idle agents auto-hibernate after 60 minutes.

### Plans, specs, and files

- The board reads modules from the repository's spec graph (compatible with
  ThinkRail's Markdown frontmatter). Tasks sit under modules, steps check off
  as agents report them, and progress rolls up to the goal.
- Plan work in local `.treadle/tasks/*.md` specs with steps, acceptance
  criteria, and optional plan approval, then import them automatically or via
  `treadle task create --spec`.
- The Specs and Changes inspectors show the spec tree with Markdown preview,
  file and image viewers, and side-by-side or unified diffs for each workspace.

### Review and merge

- An optional review gate assigns a chosen profile to review each finished
  branch, rule on every acceptance criterion, and send findings back to the
  worker (two automatic fix rounds by default).
- Workspace reports record steps, review rounds, evidence, commits, and changed
  files, and survive worktree settlement and cleanup.
- The Merge tab and `treadle merge` run configured checks and land workspaces
  into the base branch one at a time.
- `treadle settle` and `treadle prune` clean up finished worktrees and merged
  branches while keeping their saved reports.

### Terminals

- Native GPUI terminals backed by Ghostty VT, with reorderable tabs, splits,
  Kitty graphics protocol inline images, and bounded memory/disk scrollback.
- Settings › Treadle › Terminal configures colors, font, line height,
  scrollback, cursor, and terminal environment across all projects.
- Attach to any agent from your own terminal with `treadle attach`, or inspect
  and drive it with `treadle peek`, `treadle send`, and `treadle watch`.

### Notifications

- macOS notifications when an agent needs you, gets stuck, has a plan to
  approve, finishes, or has a review or merge result. Notifications defer while
  you are typing in Treadle, and clicking one opens the workspace.

### Memory

- Project and user notes that you and your agents add, search, edit, retire,
  and promote. Task briefs recall relevant notes automatically. Project notes
  stay local unless git tracking is enabled.

### Agent workflow

- `treadle help agent` prints guides for setting up a project, planning tasks,
  and driving them, with no server running.
- `treadle skills install` installs matching skills into Claude Code and Codex
  where supported.
- Agents drive the board through the same CLI and private Unix socket API as
  the desktop workbench.

### Computer use

- `treadle cua` lets agents launch apps, capture windows, read accessibility
  trees, and send clicks and keys after granting Screen Recording and
  Accessibility in Settings › Permissions. Claude and Codex profiles can also
  expose these tools over `treadle mcp`.

### iPhone and iPad companion

- A SwiftUI companion app for iOS / iPadOS 18 and later with a unified
  workspace list (Needs you and active work), search, Inbox, Merge, photo and
  screenshot attachments, on-device voice dictation, a terminal key row,
  full-screen terminals on iPhone, and side-by-side split view on iPad.
- Connects directly to your Mac over Tailscale using HTTPS/WSS with a
  QR-pinned self-signed certificate.

### Known limitations

- Gatekeeper blocks the first launch until you clear the app's quarantine.
- Server updates without a shared PTY handoff capability require an explicit
  restart, which pauses agents and stops shell commands (screens and sessions
  survive, and working agents resume).
- Only Claude Code reports status via hooks; other agents use `OSC 7501` where
  supported and screen activity otherwise.
- The first agent run in a repository may ask for folder trust. It shows as
  waiting; answer it in the terminal.

[0.1.0]: https://github.com/ForgeAILab/treadle/releases/tag/v0.1.0
