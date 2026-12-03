# treadle

A plan tree of tasks where each task is a real CLI agent (Claude Code, Codex,
Smith, pi, Grok Build, or a plain shell) running in its own git worktree. You watch progress at
two levels — the whole goal, then each module down to its tasks and their steps —
and drop into any agent's live terminal when you want detail.

Agent launchers list installed built-in and configured adapters from the
daemon's PATH: Claude, Codex, Smith, other agents alphabetically, then Shell.
New workspace offers agents and profiles; the profile editor also shows missing
adapters marked “not installed”. Custom adapters live in `agents.<name>` in
global or project config. pi requires `allow_yolo:true` because it has no
approval layer. Grok supports ask, auto and yolo; its read-only reviewer tier
is unsupported. See [the adapter contract](docs/contract.md#agent-adapters).

```
┌ Plan ───────────────┬ t2 Rotate refresh tokens ──────────────┬ Diff ──────┐
│ Goal  ▓▓▓▓░░ 62%    │ treadle/t2 · codex · 12m · working      │ +84 −12    │
│ ▾ Auth    ▓▓▓░ 3/4  │ ✓ 1 Add refresh endpoint                │ api.rs     │
│   ✓ t1 Login        │ ● 2 Rotate token on use                 │ auth.rs    │
│   ● t2 Refresh      │ ○ 3 Expire old sessions                 │            │
│ ▾ Billing ░░░░ 0/3  │ ─────── live terminal (the real CLI) ── │            │
└─────────────────────┴─────────────────────────────────────────┴────────────┘
```

## Agent memory

Memory keeps learned facts, decisions and conventions beside the project in
`.treadle/memory/`. User preferences and machine facts live in
`$TREADLE_HOME/memory/` and are shared across projects. The daemon indexes both;
agents can search a read-only worktree mirror even inside a sandbox without
daemon access.

```sh
treadle memory search "toolchain" --scope all
treadle memory add --kind fact --area general --title "Toolchain workaround" --body -
treadle memory add --user --kind preference --title "Review style" --body "Show the diff first."
treadle memory edit <id> --body "Updated knowledge"
treadle memory retire <id>
treadle memory promote <id> --to AGENTS.md
treadle help agent memory
```

The Memory inspector has Project and User tabs, search and Add note. Notes open
in center tabs with Edit, Retire and Promote. Promotion creates a request
workspace for review and merge; only then is the note retired. Briefs recall
up to eight relevant notes within an 800-token bound. Project notes stay local
unless **Settings › Memory › Track memory in git** is enabled. User notes,
indexes and mirrors remain local.

## Install a release

Download `Treadle-0.1.0-macos-arm64.zip` from the
[GitHub releases](https://github.com/ForgeAILab/treadle/releases). It runs on
Apple Silicon Macs with macOS 13 or later.

1. Unzip it and move `Treadle.app` to `/Applications`.
2. The app is signed but not notarized, so Gatekeeper blocks its first launch.
   Clear the quarantine flag in Terminal:

   ```sh
   xattr -dr com.apple.quarantine /Applications/Treadle.app
   ```

   Or try to open the app once, then choose **Open Anyway** in
   System Settings › Privacy & Security.
3. Install the agent CLIs you want to use (Claude Code, Codex, …) separately.
   Treadle finds them on PATH.

The iPhone and iPad companion app isn't part of the release. Build and install it
from source with your own Apple ID, as [ios/README.md](ios/README.md) describes.

## Run it

The macOS workbench opens folders and Git projects in one window. The Projects
header's **+** opens a folder; each Git project's **+** creates a workspace.
Plain folders offer Git initialization or Open without git. Agents can work in
Default without Git; workspaces need a repository with a first commit.
It reuses or starts one detached machine server, without a fresh root agent.
Closing a project hibernates that tenant. Normal app quit pauses all agents and
stops the server; after an app crash or disconnect, busy projects hold the
server open and idle projects allow 10 minutes (600 seconds by default) for a
relaunch before stopping.
Settings › Projects controls the grace period, quit confirmation and automatic
resume of working agents. Idle agents remain hibernated. The list and last
selection are saved in `~/Library/Application Support/Treadle/projects.json`.
`TREADLE_SOCKET` or `attach --socket <path>` adds a temporary socket attachment. The bundle script includes
the CLI; unbundled runs can use `TREADLE_BIN`.
See [the project design](app/docs/projects.md).

The native workbench is the `treadle-app` crate in `app/`. Build and bundle it
from the repository root. `app/rust-toolchain.toml` selects Rust 1.99.1 with
clippy and rustfmt through rustup. Both the CLI/daemon and app use Ghostty VT
0.8 and require Zig 0.17.x on PATH (`brew install zig`), or `ZIG` set to its
executable. This also applies when building only the root CLI crate.
Python 3.12 or newer prepares the shared Ghostty build cache.

```sh
rustup toolchain install 1.99.1 --component clippy --component rustfmt
zig version   # must report 0.17.x
cargo fetch
(cd app && cargo fetch)
python3 scripts/pty-host-upgrade-fixture.py --repo . --prepare-cache
bash app/scripts/bundle-macos.sh
```

The bundle script checks Zig before building. A custom installation can use
`ZIG=/path/to/zig bash app/scripts/bundle-macos.sh`. Cargo builds run offline
after the fetches above; Ghostty downloads its source on the first build, which
still needs network access for a plain `cargo build`. The preparation command
verifies the pinned source archive and caches Zig's lazy packages once in
`$TREADLE_HOME/tools` (default `~/.treadle/tools`), outside any worktree. The
upgrade fixture and bundle share that cache and a Zig global cache; their
Ghostty builds disable package fetching. Run preparation again when the pinned
source changes. The fixture also prepares a missing cache before invoking
Cargo; a failed download reports its path and the command to fill it. Both
crates pin Rust 1.99.1.

The bundle is `app/target/release/Treadle.app`. It includes the workbench as
`Contents/MacOS/treadle-workbench`, the CLI as `Contents/MacOS/treadle`, and
the terminal host as `Contents/MacOS/treadle-pty-host`.

After installing an updated bundle, open your projects normally. The app checks
the machine server's build on connection and polling. A shared handoff capability
lets compatible agents keep running while the server updates; active checks
and incompatible or unknown terminal hosts block the update. The app reports
completion after verified reattachment.
If the server shares no handoff capability, the banner says “Restart the server
to update; this pauses N agents”, with Restart now and Later. That explicit
restart interrupts agents; working sessions resume with a restart nudge unless
“Resume working agents on launch” is off. A failed update shows an error for retry.

```sh
cargo test --offline
bash app/scripts/test.sh
# CPU comparison of the previous vt100 parser and Ghostty on 50 MB:
bash scripts/bench-terminal.sh
```

Cargo defaults to four concurrent tests so PTY fixtures keep their wall-clock
deadlines during parallel task builds; `RUST_TEST_THREADS` can override this.
The app runner builds the matching CLI, uses the app's pinned toolchain, and
checks for leaked test daemons even if a test fails. Run it twice when changing
process ownership. Its check is
`pgrep -fl '[t]readle (serve|server).*--repo .*/treadle-projects-'`, followed by
`lsof` log-owner inspection so projectless machine servers are checked too.
A process-list permission error fails the runner instead of reporting success.
Test project guards stop their daemons before deleting the temporary folders,
including during panic unwinding and when startup or restart returns an error.

## Development

To run the server during development:

```sh
cargo build
target/debug/treadle server --no-lease --repo /path/to/repo   # headless; private socket
```

The socket is `$TREADLE_HOME/run/treadle.sock` (`TREADLE_HOME` defaults
to `~/.treadle`); its directory is 0700 and the socket is 0600. The CLI looks at
`--socket`, then `TREADLE_SOCKET`, then the project's `.treadle/daemon.json`.
Workers inherit `TREADLE_SOCKET`. Requests send their project ID in
`X-Treadle-Project`; the CLI derives it from cwd. `/api/projects` opens and closes
tenants on the shared server. Long home paths automatically use the private
`/tmp/treadle-<uid>-<home-hash>/treadle.sock` directory; its directory and socket retain the
same permissions. The marker records the selected path. TCP mode stores its token in a 0600 `.token` file beside
the socket and in the private marker. API clients send `Authorization: Bearer
<token>`; websocket clients can use `Sec-WebSocket-Protocol: treadle.<token>` or
`?token=<token>`. Foreign Origins get 403; missing or wrong tokens get 401.
See [the transport contract](docs/contract.md).

Then, from the repo (or let any agent run these):

```sh
treadle task create "Login form" --module module-auth --profile codex --step "Add form" --step "Wire submit" --prompt "…"
treadle dispatch t1 --profile codex           # choose a recipe; extra agent args after --
treadle profiles                             # cached Treadle, Smith and Codex recipes
treadle agents versions                      # installed adapters and latest versions
treadle agents update grok                   # explicit update, with busy-agent protection
treadle dispatch t1 --profile codex:coder     # override the task's profile
treadle workspace new "Try an idea"           # a new worktree with a login shell and no steps
treadle workspace new "Investigate" --agent codex
treadle workspace new "Fix login" --request "Find and fix the flaky login test" --profile codex
treadle workspace new "Fix login" --request - < request.md
treadle plan approve t2                      # when Ask me before starting is on
treadle plan send-back t2 --note "Keep the assertions"
treadle status [--all]                        # goal → modules → tasks → current step; --all includes settled tasks
treadle show t1 [--json]                      # spec, steps and verification, acceptance rulings, review
treadle watch [--task t1] [--json]            # one line per change; feed it to an agent's monitor
treadle peek t1                               # the agent's screen as text
treadle send t1 "also add a test"             # type into the agent
treadle diff t1 [--stat]                      # vs the task's base commit, untracked files included
treadle attach t1                             # the PTY in your own terminal; Ctrl-] detaches
treadle kill t1
treadle merge t1                              # land and settle; --keep retains the workspace
treadle settle t1                             # save its report; remove clean worktree and merged branch
treadle settle t1 --undo                      # restore branch/worktree; dispatch again when ready
treadle prune --dry-run                       # preview settled cleanup and estimated space
treadle prune                                 # clean up already-settled tasks
treadle hibernate t1                          # pause an idle agent, or close its native session
treadle wake t1                               # continue the same conversation, with no kickoff
```

The UI and the CLI are both clients of the server, so any agent in any terminal
can drive the same board you watch. Read `treadle help agent drive` for setup,
planning and monitoring. It needs no running server. Opening a project starts
no agent. The main checkout is Default for shells; explicitly run
`treadle dispatch root --profile <name>` to start an agent there without a task
brief or kickoff. Legacy `--no-root`, `orchestrator` and `root_role` input is
accepted and ignored.

For planned work, write `.treadle/tasks/login-form.md` in the main checkout:

```markdown
---
id: login-form
type: task-spec
title: Login form
parent: module-auth
status: draft
profile: codex
---
## Request
Add the form and its submit behavior.

## Acceptance
- AC1: Invalid credentials show an error.
- AC2: Valid credentials open the account page.

## Steps
1. Add the form and validate its input
2. Wire submission and verify both outcomes
```

Run `treadle task create --spec .treadle/tasks/login-form.md`. The file supplies
the title, module, profile, prose, steps and acceptance; its stem supplies the
branch name unless `--name` overrides it. The parent must already exist in the
spec graph. After the human sets `status: active`, dispatch the returned task
id. Dispatch re-reads approval edits once; later dispatches use the board's
saved copy even if the file changes or is deleted. Workers report progress
through the CLI; they do not edit task-spec checkboxes. These files stay local
under git-excluded `.treadle/`, and settlement archives them under `settled/`.

## Let agents use app windows

`treadle cua` launches apps, lists windows, captures one window, reads its
accessibility tree and sends clicks, scrolling, drags, text and shortcuts.
The daemon performs native work outside the worker sandbox. For example:

```sh
app_pid=$(treadle cua launch "$PWD/app/target/release/treadle-app" -- --fixture /tmp/my-existing-fixture-dir)
treadle cua screenshot --pid "$app_pid"
treadle cua screenshot --pid "$app_pid" --show # also display the PNG in this terminal
treadle cua key 'cmd+,' --pid "$app_pid"
```

Open **Settings › Treadle › Permissions › Allow…** in Treadle. Screen Recording allows
window screenshots; Accessibility allows reading controls, clicking and typing.
Allow… requests the grant and opens the matching macOS pane. Treadle never
changes a setting. Reopen Treadle applies Screen Recording while project
agents keep running during the app crash grace period. Setup appears once on first launch and on
the first missing-grant failure per app session; Not now dismisses it.

All windows are available without a Treadle prompt. Screenshots and AX do not
take focus. Input temporarily raises its target and restores the previous app;
the agent row and status bar identify who is controlling it. Task-launched
apps are killed when the task stops or settles. Screenshots stay under that
task's `.treadle/cua/`.

Set `"computer_use": true` on a Claude or Codex profile to attach the same tools
through `treadle mcp`. It is off by default; the CLI works either way. Read
`treadle help agent computer-use` for coordinates, target selection and commands,
or the [manual acceptance checks](docs/computer-use-checks.md).

## Prepare new worktrees

Commit a `.worktreeinclude` file at the repo root to share selected ignored or
untracked files from the main checkout with each new worktree. It uses gitignore
syntax: patterns include files, `#` starts a comment, and `!` excludes a match.
For example:

```gitignore
.env
.codegraph/
.cache/
!.cache/private/
```

Tracked files keep their checkout contents. Git and Treadle metadata are never
copied. Parent paths and symlinks outside the repo are refused; internal symlinks
point into the new worktree. Files use APFS copy-on-write clones when available,
with an ordinary copy on other filesystems.

Set a shell command in the main checkout's `.treadle/config.json` to run after
copying and before the agent starts:

```json
{
  "worktree_setup": "npm ci",
  "worktree_setup_timeout": 600
}
```

The timeout is in seconds and defaults to ten minutes. Output and errors go to
the new worktree's `.treadle/setup.log`. The workspace, `treadle status` and
`treadle watch` show **Setting up…** while preparation runs. On **Setup failed**,
the agent stays stopped and the workspace shows the error and log tail. **Retry**
tries preparation again; **Start anyway** skips it. The CLI equivalents are
`treadle dispatch t1` and `treadle dispatch t1 --skip-setup`. The bypass skips
both copying and the command, including on the first dispatch. A normal
redispatch into an already prepared worktree skips both automatically.

### Give workers a code index

Build a CodeGraph index in the main checkout, keep `.codegraph/` git-ignored,
and list `.codegraph/` in `.worktreeinclude` (as this repo does). Set:

```json
{
  "worktree_setup": "codegraph sync ."
}
```

With CodeGraph 1.6.2, an APFS clone of this repo's populated `.codegraph/` was
verified in a linked worktree at a different path: `codegraph status .` opened
it, `codegraph sync .` updated changed files, and `codegraph explore copy_included`
returned the worktree's source. Check these commands in a new worktree when
upgrading CodeGraph. If an index cannot be relocated, remove it from
`.worktreeinclude` and use `"worktree_setup": "codegraph init -i"` to build one
there instead. The command must be on the daemon's PATH.

Workers whose worktree has `.codegraph/` get a brief hint to run
`codegraph explore "<symbols or question>"` before opening whole files. This
works from any agent's shell and does not change agent configuration.

## Start a project with an agent

The binary contains the workflow. These commands print it without a daemon:

```sh
treadle help agent                # topic index and built-in workflow guides
treadle help agent setup          # inspect evidence, choose a setup route, write specs
treadle help agent plan           # module tasks, profiles, steps and dependencies
treadle help agent drive          # dispatch, follow progress and review the result
```

Install three small skills so Claude Code or Codex can find the workflow when
you ask it to “set up this project”, “plan the work into tasks”, or “dispatch
and follow Treadle tasks”:

```sh
treadle skills install                  # every agent with a confirmed skills location
treadle skills install --claude         # Claude Code only
treadle skills install --codex          # Codex only, when its installed docs confirm support
treadle skills status                   # per-agent state and unsupported reasons
treadle skills uninstall                # remove only files marked as owned by Treadle
treadle skills install --dir /tmp/demo  # isolated home root, also used by tests
```

Use your binary's absolute path if `treadle` is not on PATH. The macOS bundle
ships `/Applications/Treadle.app/Contents/MacOS/treadle`. Installed skills record
the installing binary's absolute path and run `help agent <topic>` each time;
the workflow text stays in the binary. Reinstall after moving that binary.

Claude Code receives `treadle-setup`, `treadle-plan` and `treadle-drive` in
`~/.claude/skills/<name>/SKILL.md`. Codex receives the same files in
`$CODEX_HOME/skills` (default `~/.codex/skills`) only when its bundled system-skill
docs and installer confirm the location and frontmatter format. If those are
missing or changed, Treadle reports Codex as unsupported with the reason and
still installs Claude Code skills. Smith is skipped because its skills location
has not been confirmed. `--dir` overrides the home root for every agent and
ignores `CODEX_HOME`.

Settings uses the running daemon's environment. An app-started daemon does not
read shell startup files, so a `CODEX_HOME` set only in your shell can differ
from Settings' default `~/.codex`. Run `treadle skills install --codex` from
that shell to install in its custom location.

Install is repeatable and refreshes only marked files. An unmarked collision is
an error; uninstall preserves unmarked files and removes only empty skill
folders. Settings › Treadle › Agent skills shows each agent's state and offers
Install/Reinstall and Uninstall. Those actions apply immediately through the
same installer as the CLI; opening Settings only reads state.

## How it works

- **Modules** come from the repo's spec graph in ThinkRail's format: markdown
  with frontmatter `id`, `type`, `title`, `parent`. `module-design` and
  `submodule-design` specs become modules, nested by `parent`; the
  `goal-and-requirements` title names the board. A task whose `--module` matches
  no spec gets its own top-level group.
- **Dispatch** creates `<repo>/.treadle/worktrees/<task>` on branch
  `treadle/<task>`, copies selected local files and runs any setup command,
  then writes `.treadle/TASK.md` (excluded via the repo's
  `info/exclude`, so it never shows in diffs), and starts the agent in a PTY the
  terminal host owns. The kickoff ("read .treadle/TASK.md") is typed once the TUI
  settles. Codex is the exception: it gets the kickoff as an argument, because
  without one it opens a session picker.
  Set `worktree_dir` in `.treadle/config.json` to an absolute path, a `~/` path,
  or a folder relative to the repo. The next new worktree uses it without a
  restart. Settings › Workspaces › Worktree folder can change, reset or reveal
  the folder. Existing tasks keep their recorded folders; nothing is moved.
  Main-checkout scans skip `.treadle/`, including nested worktrees and builds.
- **Parallel workspace members**: `treadle dispatch <task> --workspace <owner>`
  and `treadle workspace add <owner> --profile <profile>` start an agent
  alongside the agents already there. Declare each member's owned and shared
  paths. Use plain `treadle dispatch <task>` for a separate workspace when the
  work cannot share a tree or must land separately. Use
  `treadle workspace wait <task> --after <peer>` for an explicit dependency
  between idle coding agents in different workspaces.
- **Check-offs**: agents run `treadle step start|done|add`, which appends to
  `.treadle/events.jsonl` in the worktree. It works inside codex's no-network
  sandbox, and the daemon tails the file. TASK.md names the binary by absolute
  path because agents' login shells rebuild PATH.
- **Manual workspaces**: `treadle workspace new` creates and dispatches a task
  under the "Manual" group, using a shell by default. Each dispatched task and
  the main worktree can also have extra login shells through the API. They use
  the same environment and terminal replay as agents; their output does not
  affect task status or activity. Closed shells disappear from the task.
- **Request workspaces**: `workspace new --request <text|->` starts automatic
  work. The worker plans 2–6 steps before editing; `--profile`, `--branch` and
  `--module` choose its profile, branch slug and spec. The app defaults to
  Request mode and remembers the last request profile. Ask me before starting
  resolves workspace, profile, then project preferences; pending plans and
  their approval/editing actions stay in Specs. Review and merge work as usual.
- **Terminal colors**: the terminal host answers foreground, background, cursor and
  ANSI palette color queries for agents and shells as soon as they start,
  even with no window open. It shares the app's theme defaults (`#dce0e5` on
  `#0c0f14`) and drops duplicate viewer color replies. This lets tools such as
  Codex paint their input background before their tab is first opened.
  `COLORFGBG=15;0` also hints at a dark background; `TERM_PROGRAM` stays unset.
  Colors and terminal environment defaults live in one `TerminalSettings`
  value held by the daemon; PTY responders read its current colors and new
  processes inherit its current terminal environment values.
- **Terminal settings**: Settings › Treadle › Terminal applies to every project.
  Change background, foreground, cursor and the 16 ANSI colors; select an installed
  monospace font, size and line height; set scrollback, cursor shape/blink and
  Option as Meta. Appearance changes apply to open terminals, including a PTY
  grid resize for font changes. Each row has Reset to default after an edit.
  TERM, COLORTERM truecolor and COLORFGBG apply to agents and shells started
  afterwards. TERM requires an installed matching terminfo entry. COLORFGBG can
  derive a dark/light hint from the background or stay unset.
  Values live in the global `terminal` section of `~/.treadle/config.json`
  (`$TREADLE_HOME/config.json` when set). Project overrides do not change them.
  The app observes that file; each daemon uses the colors at its next config
  reload, including when no viewer is attached. Missing or malformed sections
  use the existing defaults; unknown keys survive edits.
- **Status** per task: Claude Code hooks (passed with `--settings`) report
  working, idle and waiting. Other agents are judged by output activity. A
  dialog on screen (folder trust, a codex approval, y/n) shows as **waiting**,
  which is the state that needs you.
- **Profiles** in `~/.treadle/config.json` are reusable across projects.
  Configuration layers built-in defaults, the global file, then each project's
  `.treadle/config.json`. `TREADLE_HOME` overrides the global `.treadle` folder.
  A same-name project profile overrides only the fields it supplies; new names
  stay project-only. Existing files are never migrated on load. Both files
  reload without restarting the daemon; errors keep the last good layer.
  Settings › Treadle › Profiles edits global recipes. Project › Profiles shows
  the effective list, with Override for this project, Move to Treadle (global),
  and field or whole-profile resets. Review and dispatch pick from that list.
  Recipes contain agent, optional
  model, args, approval, description and optional `computer_use` (default false). Built-in profiles provide `claude` for
  planning/specs/docs and `codex` for implementation/tests.
  Use `task create --profile <name>` or `dispatch --profile <name>`. Native Smith
  and Codex profiles are imported as `smith:<name>` and `codex:<name>`, with a
  cache refreshed alongside config every 10 seconds. `allow_yolo` defaults to
  false, downgrading yolo recipes to auto. Smith has no sandboxed auto mode and
  retains interactive approvals for auto.
  `disabled_profiles` disables native or custom recipes without deleting them;
  disabled recipes cannot be resolved. `/api/models` provides cached model
  suggestions; free-text ids remain allowed, without whitespace or control characters.
- **Live overlaps**: active workspaces are compared using their own committed
  and dirty edits. Treadle test-merges each pair automatically. Only overlapping
  hunks or a Git three-way conflict add an amber icon at the row's right edge.
  Clean overlaps have no icon or extra row text. Clicking the icon opens
  `Overlap: <peer>` with the paths, functions where known and diffs; right-click
  keeps Open overlap, Resolve and Ignore. Report mentions and overlap
  notifications select that same tab.
  The main status stays Working, Idle or its other verified state. Rows and
  report context use the shortest unambiguous path suffix; `treadle show`
  and agent messages retain full repo-relative paths. The icon tooltip is
  `Merge conflict`. Pending
  and unavailable checks keep their uncertainty visible. Observations are
  cached; status reads do not run Git. See the
  [native evidence](docs/fixtures/collision-radar/README.md).
- **Collision configuration**: Settings → Workspaces exposes Collision radar
  and Ignored paths for Project and All projects. `collisions.mode` accepts
  `off` and `show` (default). The removed `tell` mode is rejected.
  `collisions.ignore` is a list of relative path globs using the
  same syntax as path ownership. Defaults exclude lockfiles (`Cargo.lock`,
  `package-lock.json`, `pnpm-lock.yaml`, `yarn.lock`, `bun.lock`, `bun.lockb`),
  `target/`, `dist/` and `*.generated.*` at any depth. The section layers from
  global to project config; a project ignore array replaces the global list,
  and `[]` includes paths excluded by those defaults. Removing an override
  restores inheritance. Invalid modes, unknown section keys and invalid globs
  are rejected; file reloads keep the last good layer.
  Show adds context; Off stops radar work. Detection never messages agents.
  The user presses **Tell agent** on the Overlap tab, or the root lead runs
  `treadle overlap tell <task> --peer <peer>`. It sends one verified message
  listing every overlapping file and the risk, and refuses repeats until the
  paths, functions or risk change. Workers coordinate through commits and ask
  the lead in their own terminal; `tell` and `send` refuse worker messages to
  another task. User, root, app and iPhone messaging remain available.
- **Wait for a peer**: run `treadle workspace wait <task> --after <peer>`. The command
  accepts idle coding agents with resumable sessions and empty composers;
  busy work is refused. It preserves the task's branch, dirty files and
  session, then resumes the agents it paused after the peer finishes its
  required work/review. The handoff names the peer's commit and changed files.
  Use Cancel wait, `treadle workspace wait <task> --cancel`, or
  `treadle start <task>` to override it. Waiting always requires an explicit
  action. The Merge tab continues to describe the landing queue.
- **Progress and sleep**: `stuck` means working without a hook, step event or
  digit-normalized screen change for 10 minutes. Compaction suppresses this
  check. `hibernate` chooses `pause` (default: instant resume, memory retained),
  `close` (saved text preview, memory freed), or `off` (no automatic sleep).
  Manual Hibernate still closes in off mode. Completed, idle
  agents auto-hibernate after 60 minutes, past the prompt-cache TTL. Waiting agents never auto-hibernate;
  root requires `hibernate_root = true` for automatic sleep. Both timers are
  configurable (`stuck_after_min`, `hibernate_after_min`); zero disables them.
  Input on a hibernated terminal also wakes it, including root. HTTP and viewer
  input continue paused groups immediately. Closed sessions share a 4 KB queue
  and one resume; queued keys are delivered once the
  new screen settles. Settled tasks ignore viewer input and reject HTTP input
  with a clear 409 response. Resize does not wake an agent.
- **Review gate**: `review: {"enabled": true, "profile": "codex"}` requests a
  read-only reviewer after a dispatched task's steps complete and its agent is
  idle or exited. The reviewer joins the same workspace and returns exactly one
  `treadle review pass --summary "…"` or `treadle review changes --summary "…"`
  through its local file channel. The task records reviewer, verdict, summary,
  and acceptance rulings. For tasks with acceptance, reviewers append exactly
  one `--pass AC1` or `--fail "AC2: reason"` per criterion; a pass cannot include
  failures. Both CLI and daemon validate the checklist. Failed criteria appear
  above the summary in the existing findings message to the worker. Summaries
  contain a verdict sentence, numbered findings marked blocking or non-blocking,
  and a final `Verified:` line. The task also records
  step count and timestamps. A stopped reviewer without a verdict reports
  failed. The same step count is not auto-reviewed twice; newly completed steps
  can trigger a new review. Manual `POST /api/tasks/:id/review` accepts an
  optional profile even when the automatic gate is off. Clients should announce
  ready or review-found-issues when review finishes, rather than announcing step
  completion early. Review is off by default and respects worker capacity.
  Finished reviewers stay listed as **Review** with a readable conversation:
  project hibernation pauses them or keeps a closed snapshot; off leaves them
  running. Paused reviewers use no worker slot. Type to resume, or close the
  tab with ×. Settings → Review → **Close reviewers after their verdict**
  (`review.close_after_verdict`, default `false`) instead closes and removes
  them automatically. Each new round replaces the previous reviewer with a
  fresh agent so late verdicts cannot affect the new round; old records remain
  in workspace reports. Clicking Review in Specs selects its listed reviewer,
  including hibernated screens; after close it opens the workspace report with
  the full summary. Close report or Escape returns to terminals.
- **Settle**: `treadle settle <task>` stops its agent and every extra shell,
  waits for their exits, and saves the report's files, counts, commits and branch
  tip. By default it removes a clean worktree, including ignored build output,
  and safely deletes its branch when merged into the main checkout's branch.
  Dirty worktrees require `--force` to settle and are always kept; the response
  and report explain why. Unmerged branches, including those with no task
  commits, are kept. Set
  `"settle_cleanup": "keep"` in `.treadle/config.json` to keep worktrees and
  branches. Reports survive cleanup. Settled tasks read as `done` when all steps
  are done, otherwise `exited`. `--undo` restores a removed branch from its saved
  tip and recreates the worktree, without starting an agent.
  Default (`root`) cannot be settled.
- **Prune**: `treadle prune --dry-run` lists eligible settled worktrees, merged
  branches and estimated space in bytes/GiB without changing anything.
  `treadle prune` applies the same cleanup policy to older settled tasks, saving
  their report facts first. Active tasks and the main checkout are protected.
- **Terminal memory**: hosts share a 64 MiB history budget across generations.
  Agents retain at most about 1 MiB each in memory; older shell and Run tab
  history moves to compressed files capped at 100 MiB per shell. Live screens
  are never trimmed, and memory never limits agent or terminal creation. Only
  visible terminal tabs render. Worker capacity is configurable in Monitor.

Native terminal tabs render the [Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/):
inline RGB, RGBA and PNG images, cropping, scaling and layers above or below
text. Tools include `kitten icat --transfer-mode=stream image.png`,
`chafa --format kitty image.png`, `timg` and `viu` when configured to emit Kitty
inline transfers. File paths, temporary-file and shared-memory transfers are
disabled. Image storage is capped at 64 MiB per terminal (32 MiB per screen).
Unicode placeholder placements and Sixel are currently unsupported.
`peek --json` lists placements; hibernate snapshots retain text, and the
resumed program redraws its images.

Contract between daemon and clients: [docs/contract.md](docs/contract.md).

## Known gaps (deliberately deferred)

- **First run asks for folder trust.** In testing, Claude and codex each asked
  once per repo, not once per worktree. It shows as *waiting*; answer it in the
  terminal and the kickoff follows.
- **Updates need a shared handoff capability.** Compatible agents and shell
  commands survive a server handoff. Without a shared capability, the explicit
  restart pauses agents and stops shell commands. Screens and session IDs
  survive; working/waiting agents resume with a nudge unless the app preference
  is off, and idle agents stay hibernated.
- Codex's shared app-server may keep a hibernated thread loaded. Treadle never
  stops that daemon or archives the user's sessions; the installed CLI has no
  standalone unload operation for only one thread.
- Codex, Smith, pi and Grok report status from screen activity and output quietness.
- The Specs pane is read only; agents can author specs using
  the setup guide.
- Local clients use a private Unix socket. `snap` still needs native Screen Recording access; sandboxed agents can capture fixtures through `cua screenshot`.

## License

Treadle is released under the MIT License; see [LICENSE](LICENSE). The app
bundle includes third-party notices in
`Treadle.app/Contents/Resources/THIRD_PARTY_NOTICES.md`.
