# treadle daemon ↔ clients contract

Workspace presentation reads `workspace_status` in task responses, `/api/state`
and `/api/merges` items. The daemon computes it once, including workspace members,
with merge failures and holds ahead of completed work. The shared status table
defines names, colour roles, glyphs and meanings. Clients do not infer display
status or merge readiness from progress, review results, or the compatibility
`status` and `phase` fields. `/api/merges` uses the same function as `/api/state`.
`source_task` identifies the member whose status won the workspace aggregate,
so attention totals count an inherited request once. Activity counts continue
to describe each agent’s process, independently of workspace merge readiness.

`main_failing` is the workspace and merge key for a merge stopped because the
base branch's own commit fails the same check the same way; the item is held
and out of the queue. Its canonical name is `Main is failing checks`; it uses
the same amber marks as `held` and takes precedence over ready work. Clients
read this key, never the raw merge stage. It carries a `blocked` need whose
reason, also the status detail, is the merge record's `main_note`: the command,
main's first error line and the item's failing tests (or first error line).
`check_failed` carries the same kind of need when `main_note` is set, because
main failed differently or main's check checkout could not be prepared; the
note then leads the detail, followed by the item's own failure.

`queue_stopped` is the workspace and merge key for every queued item while the
project's merge queue has failed the same way on three passes in a row. Its
canonical name is `Merge queue stopped`, the merge `detail` is the error's first
line, and it uses the same marks as `main_failing`. It lives in daemon memory,
not in task records, and clears on the next pass that succeeds. An item's own
conflicts, failed checks, `main_failing` and holds take precedence. An item's
readiness, changed-file or overlap error stays in its own `merge.error` and
does not stop other items. Requeue and a new attempt clear that error. A task
without a branch or commits waits with `Waiting for the task to start`.
Git timeout errors name the command; the default limit is 120 seconds, with
explicit overrides supported, and the timed-out process group is killed.

Live collisions add a default-empty `workspace_status.context` list. They do
not change the primary name, gate, need, activity colour, glyph or merge state.
Context is derived from cached daemon observations and is never stored in a
task record. Status/report/tooltip reads do not start Git scans. Live observations
drop settled or merged peers and mode `off` on the next status read; an explicit
pending resolve can retain report evidence after the peer lands.

Each context supplies `text` (row), `summary` (report context and compact CLI),
`full` (show heading), `detail` (detailed evidence), `tooltip` (full-path badge
description), a colour
role, optional peer ID and nullable `peer_name` (the sidebar display name; null
when there is no peer to name). Clients use `peer` for actions and `peer_name` for labels. All user-facing daemon details and reasons use the label, branch slug or title; structured task references retain ids. Collision contexts never attach wait actions.
`conflict` is true only when Git's test merge reports a conflict;
clean, pending and unavailable contexts have no row mark or menu.
`told_at` is the Unix-ms timestamp of a verified collision notice delivered to
this workspace about this peer, or null before delivery. Default-null
`fingerprint` identifies the sorted paths/functions and risk; default-null
`told_fingerprint` records the last explicit request in this direction.
Tell agent is disabled while these fingerprints match, including pending or
uncertain attempts. `tell` is retained as an always-false compatibility field
and no longer selects a mode. Default-empty `paths` retains the distinct repo-relative files for
peer grouping and file counts; default-empty `location` is the shared short
path and verified line for the icon tooltip. Default-false `ignored`, `resolve_pending` and
`peer_landed` expose persisted choices and the peer's recorded merge state.
Desktop rows show a trailing amber icon only for non-ignored conflicts.
Shared-part progress does not create a conflict when the pair merges cleanly;
its cancellation and check details remain available on the open Overlap tab.
Detailed evidence stays in the Overlap tab and report.
The icon tooltip says `Merge conflict`, including while a shared part resolves.
Paths, line numbers and notice times stay in the Overlap tab and report.
The icon opens `Overlap: <peer name>` on left-click, choosing the first conflicting peer when several exist. Right-click offers Open overlap, Resolve and Ignore; multiple peers use disabled `With <workspace name>` headings. Report mentions, recap overlap entries and Mac overlap notification targets open the same per-pair tab. The tab offers `Land <workspace name>'s part first` and `Land this workspace's part first`. Workspace right-click menus have no overlap
items. All overlap evidence remains in the workspace report, including ignored,
clean and unverified observations. Report context uses the file name, adding the shortest parent-folder suffix
needed to distinguish overlapping paths: `views.rs`, or `daemon/views.rs` and
`app/views.rs`. Repeated references to one path do not require expansion. The
daemon/shared formatter computes both forms; badge tooltips, `treadle show`
and message evidence retain full repo-relative paths. Clients render these
forms and do not shorten paths or derive conflict risk themselves.

`POST /api/tasks/{id}/overlaps/{peer}/resolve` and
`POST /api/tasks/{id}/overlaps/{peer}/ignore` take no body and return the updated
task view. Both require a cached conflicting pair. Resolve accepts optional
`?base=<task>` to flip its base side. A declared owner whose peer shares the
overlapping files takes precedence; otherwise committed overlapping changes,
completed steps and earlier dispatch choose the base. Treadle reads its branch
head, never dirty edits, and automatically commits only the overlapping files
onto a branch from main named `treadle/shared/<tA>-<tB>` (IDs sorted), titled
`Part of tX: <files>`. It runs the applicable project checks in a temporary
detached worktree, removes that worktree, and never merges the part into main
or requests a separate review. Each workspace's normal review covers the part.

Passing checks queue one durable tell per side: merge the shared branch into
your branch now and build on the base side's version of the listed files. No
cross-branch merge between the workspaces is requested. Failed checks retain
the shared ref in `needs_hand`, its summary and log. A running root coding agent
gets the failure and chooses whether to ask the base agent for a self-contained
commit, dispatch help, or ask the user. Without a running root coding agent,
the base agent gets the self-contained-commit request directly.

`treadle land-part <sha> [--task <task>] [--branch <shared-branch>]` posts
`{task, sha, branch?}` to `/api/land-part`. It selects a part needing a hand,
rejects merge commits and changes outside the overlapping files, cherry-picks
the commit onto current main in an isolated worktree, atomically replaces the
shared ref, and rechecks it. A cherry-pick conflict returns 409 with the reason
and preserves the previous ref. Multiple matching parts require `--branch`.
`POST /api/tasks/{id}/shared-part/cancel` with `{branch}` cancels the part,
invalidates pending tells and restores the plain conflict presentation.
Cancellation deletes only the ref matching the record's commit. Interrupted
cleanup resumes on restart or the next Resolve, which starts a new delivery
generation for the pair; a manually changed ref is preserved for inspection.

`.treadle/shared-parts.json`, beside the collision journal, is written atomically.
Each record has `branch`, `commit`, `base_task`, `peer_task`, `files`, `created_at`,
`state` (`checking|ready|needs_hand|done|cancelled`), `check` (`passed,summary,log`),
`merged_by`, `landed_by`, and `delivered_tell_ids`. Git ancestry fills consumption
and landing receipts even for manual merges. Restart reloads the records and
reruns interrupted checks; verified, reserved and uncertain tell attempts are
never automatically pasted again. A live missing or changed shared ref reads
`Shared part lost`; it is never silently recreated. Settle and prune protect live
shared refs. Normal completion cleanup deletes the ref only after both sides
consumed the shared commit, or a remaining workspace lands after its peer was cancelled, then records
`done`. Main acquires the shared commit only through normal workspace landing.
The report and `treadle show` expose each member's shared parts and their state.
The active labels are `Resolving: checking shared part`, `Shared part ready: merge it`
and `Shared part needs a hand`. Resolve also works in Show mode and leaves the
normal merge-time fix and review path available when nobody presses Resolve.
Ignore records the current region identities and risk for this host/peer only.
New regions or higher risk clear that ignore; HEAD and line-number changes do
not. Both choices survive restart with additive defaulted journal fields and
no migration. Shared-part evidence stays in the report across daemon restarts.

Merge-readiness action hints use the shared primary
description (name and detail). Full descriptions append context for wrapping
tooltips and detailed surfaces; they are not single-line row labels.
View callers snapshot task records and release the store guard before deriving
live metadata, since peer validation can read the task store.

The radar compares each workspace's own delta from its merge base, including
a private snapshot of dirty files. Inherited base changes are not attributed
to the peer. One background worker polls/debounces and caches snapshots and
pair results. Missing refs, stale generations, limits and Git failures produce
pending/unavailable context. The bounds and measured operation counts are in
the [implementation evidence](fixtures/collision-radar/README.md).

Mode `show` is the default; the other mode is `off`. Detection test-merges pairs
and never messages agents. Clean overlaps have no row icon or muted line.
Only the user or root lead may request
`POST /api/tasks/{id}/overlaps/{peer}/tell` with `{sender?: "root"}` or the CLI
`treadle overlap tell <task> --peer <peer>`. A worker sender is refused, including
when targeting its own workspace. The app omits sender. The action returns the
updated task view, reserves one message per directed pair, and refuses another
request until the sorted paths/functions or risk fingerprint changes. It names
the peer, every overlapping file and known function, and `Will conflict` or
`Merges cleanly`. The top-right Tell agent button shares that action and shows
muted `Told <relative time>` only after verified delivery.
Delivery uses the existing verified lifecycle without waking a sleeping agent.
`.treadle/collision-receipts.json` reserves before paste and retains fingerprints,
verified delivery times and ambiguous attempts across restart. Unverified or
reserved attempts are never automatically pasted again. Pending legacy
automatic notices are cancelled. Off hides context and cancels unsent work;
existing receipts survive. Detection never creates a wait.
`workspace_status.agents[].status` is the agent's own presentation (the same
status payload with an empty `agents` list), including its name, detail, glyph
key and colour. Agent rows and agent tabs render that entry, never the workspace's
merge state. Worker checks show Checking there; a real question shows Needs you.
Merge warnings belong to the workspace branch and count once in attention totals.
Sidebar agent marks use Reply and Stuck needs, plus the agent-error states
described below. Paused and Hibernated agents
use dimmed names and state tooltips; idle and finished agents have no trailing
mark. A paused session keeps the `hibernated` key and presents the name Paused.
`workspace_status.check_slot_wait` is the daemon's observed pending check-slot
fact (absent means false). Existing Check rows and tabs use it for the waiting
state. Check badges use muted for waiting, accent for running, green for passed
and red for failed; they retain the Terminal icon. Shell badges use green while
a foreground command runs and muted while idle; Run retains Play.
The workspace keeps its branch icon until `merge_icon()` reports a completed
merge; unattended conflicts, failed checks and holds tint the branch amber.

A conflict with an open `merge.resolve_step` and a working, starting or checking
resolver is ordinary work. The conflict record and its changed files remain
available in Merge detail. A resolver question keeps Needs you. No open resolve
step, an exited, stuck or hibernated resolver, a hold, or elapsed
`merge.resolve_timeout` restores amber Conflicts with the base branch name.
Waiting workspace guests also show the host's unattended open repair as
Conflicts with the base branch name or Checks failed, with `source_task`
pointing to the host. This replaces a generic review-preparation wait while
preserving the guest's own agent row, active work and questions. Completing
the host's repair step stops this inherited status.

Omitting a separate “Resolving conflicts” label/key is **by design per the user
(lead-approved)**. The user said “i think we dont need that show? and even if we
show it should be on branch not agent”; this supersedes the original task text.
The existing Working, Starting or Checking presentation applies during repair.
The Merge inspector tab uses the selected pending branch's `needs_you()` for
its dot: accent during active repair, amber for an unattended conflict. With no
pending branch selected, its dot summarizes the queue. Its waiting/needs-you
tooltip counts always summarize the queue, so a neighboring unattended conflict
can affect the count without turning the active repair's dot amber.

`PATCH /api/tasks/{id}` accepts `{"label":"Login repair"}`. Labels are trimmed,
must contain 1–32 Unicode characters, and cannot contain control characters.
`treadle label <text> [--task <id>]` sets this field; inside its own task worktree
it appends a `{"type":"label","text":"..."}` event to the local event channel.
Display names use the label, then the branch without `treadle/`, then the title.
The full title remains available in tooltips and reports. Request plans ask for
a 2–4 word label before `plan ready`.

`treadle server` is one detached process per machine (per isolated
`TREADLE_HOME` in tests). It hosts every open project as an isolated tenant:
board, config, git operations, sessions and snapshots stay in that project's
`.treadle/`. Opening a broken project returns an error without closing the
others. Global config edits notify all tenants in-process.

A bare `server` starts without an implicit cwd project. `--repo <path>` opens
an initial tenant; restarts also reopen registered tenants.

The app, CLI and iPhone app are clients. JSON is `snake_case`;
times are Unix milliseconds. Local HTTP and WebSocket traffic uses one socket:
`$TREADLE_HOME/run/treadle.sock`, with a 0700 directory and 0600 socket.
`TREADLE_HOME` defaults to `~/.treadle`. If a long home exceeds Darwin's socket
pathname limit, the socket is in `/tmp/treadle-<uid>-<home-hash>/treadle.sock`,
with the same ownership and permissions. Different fixture homes stay isolated.
The machine lock is `$TREADLE_HOME/run/server.lock`; stale sockets can be
replaced, live listeners cannot. `run/server.json` records the server and
`run/projects.json` records its open tenants for update restarts.

On start the server raises its soft open-file limit (`RLIMIT_NOFILE`) to the
hard limit, capped at `kern.maxfilesperproc` on macOS, and logs the old and new
values once; a failed raise is logged and the start continues. Every exit
writes one stderr line, `treadle: server exit: <reason> (pid <pid>, uptime
<uptime>)`, and the same record to `run/last-exit.json` as `{pid, build_id,
reason, at_ms}`. Reasons are `no app for <grace> and nothing running` (for
example `no app for 10 min and nothing running`), `app quit` (a
lease `shutdown_now`), `signal SIGTERM` or `signal SIGINT`, and `serve error:
<error>`; a serve error still takes the normal shutdown path first. A panic
uses reason `panic`, flushes the default panic and exit log lines, and exits
with status 101. The app's single automatic restart reopens the saved board;
hosted terminals survive and running checks are reported as interrupted.
A hard kill writes nothing, so no
record then matches the dead pid in `run/server.json`.

When its stderr is a regular file (the app sends it to `run/server.log`; a
per-project `server --repo` start sends it to `.treadle/daemon.log`), the
server routes stderr, and stdout when it is the same file, through one writer.
Every line starts with a local ISO-8601 time such as
`2026-11-05T21:26:35.123+01:00`. Tenant lines in `.treadle/daemon.log` (slow
requests and tick stages) carry the same prefix. Both logs rotate before a line
would take them past 10 MB and keep three files: the log, `.1` and `.2`.
A config file that cannot be read (for example `Too many open files`) is
reported as `couldn't read <path>: <error>` and keeps the last good layer; only
unparseable or invalid contents are reported as an error on a line with a
restorable last good copy.

Project routing uses **`X-Treadle-Project: <id>`** on each project HTTP request
and WebSocket upgrade. The id is the 16-hex FNV-1a hash of the canonical main
project folder. `POST /api/projects {"repo":"/absolute/folder",
"resume_working":true}` opens a tenant and returns its `id`, `repo`, `socket`,
`pid` and `build_id`. `GET /api/projects` lists tenants; `DELETE
/api/projects/<id>` snapshots, hibernates and closes that tenant. These machine
routes and the lease do not require a project header. The app's project list
drives open/close calls. A directory inside Git resolves to its main worktree.
Plain folders support Default and isolated folder workspace copies.

`GET /api/server` is read only and needs no project header. It returns `pid`,
`build_id`, `started_at` (Unix milliseconds), `socket`, `busy_agents` across all
tenants and `lease_state`: `starting` before acquisition, `connected` while the
lease is held, `reconnecting` after disconnect during idle grace, `held: <reason>`
while busy (for example `held: 3 agents working`), and `unreachable` after idle
expiry. It does not acquire or renew a lease. The app's connection tag
comes from its own lease, not from this field (see below).
`GET /api/projects` also returns `name`, `busy_agents` and `state` for each tenant.
State is `needs_you` for waiting or stuck busy agents, `working` for other busy
agents and `open` otherwise. These summaries use the same runtime activity as
the machine restart gate, excluding paused/hibernated agents and shells. Tenant
array order is unspecified; the app preserves its own project order.

The CLI derives the project from cwd, the Git common directory or a task's
`.treadle/task.json`. Socket discovery checks `--socket`, `TREADLE_SOCKET`, then
the project's `.treadle/daemon.json`. Workers inherit `TREADLE_SOCKET`,
`TREADLE_TASK` and `TREADLE_WORKTREE`. Agent step events remain file-backed.
Project markers include `socket`, `project`, `pid` and `build_id`.

Agents, shells and checks inherit the server's environment except parent-session
markers (`CMUX*`, `CLAUDECODE`, Claude Code session variables, inherited
`TREADLE_*` and the like), cmux PATH shims, and names that look like secrets:
`*_API_KEY`, `*_APIKEY`, `*_SECRET`, `*_SECRET_*`, `*_TOKEN`, `*_PASSWORD`,
`*_ACCESS_KEY*`, `*_PRIVATE_KEY*` and `*_ANON_KEY`, matched case-insensitively.
Other shell variables, such as `SSH_AUTH_SOCK`, `RUSTC_WRAPPER`, `ZDOTDIR` and
`XDG_*`, pass. An agent also keeps its adapter's `pass_env` credential names, such
as `OPENAI_API_KEY` for codex and `ANTHROPIC_API_KEY` for claude; no other child
receives them. `agent_env.block` adds name patterns to remove and
`agent_env.allow` keeps names a block pattern would remove; `allow` wins, and a
project's lists add to the global ones. Entries are names or `*` globs, never
values, and nothing brings back a parent-session marker. For example,
`{"agent_env":{"allow":["GITHUB_TOKEN"],"block":["FORGE_*"]}}`. Checks get the
same environment without the task variables and `GIT_*`, plus `CI=true` unless
set, `TREADLE_CHECK_LEASE`, `TREADLE_CHECK_KIND`, `TREADLE_CHECK_BASE` and
`TREADLE_CHANGED_FILES`.
When the socket does not answer and the `run/server.json` for that socket names
a dead pid, commands print `treadle: the server stopped at 21:27 (no app for
10 min and nothing running); start it from the app` and exit non-zero. The local
time and reason come from `run/last-exit.json` only when its pid matches.
Without a matching record, or with no marker,
the message is `treadle: the server isn't running; start it from the app`.
A live marker pid keeps the transport error.

The app starts the bundled `server --repo <path>` with `setsid` if
none is available, waits up to 10 seconds for readiness, and holds one long-lived
WebSocket at `/api/lease`. Heartbeats arrive every two seconds on a dedicated
thread/socket. The grace preference is loaded before that thread starts and
published to its atomic cache after successful saves, with no preference file
read on each beat. Sixty seconds without a message disconnects the server's
lease; sixty seconds without an acknowledgement makes the app reconnect.
After an established connection drops, the app retries immediately before
probing the marker or waiting. Repeated failed attempts back off 200 ms.
Timeout and transport diagnostics identify subsequent drops. The server's first
lease message, `{"lease":<n>,"headless":<bool>,"projects":[<repo>…]}`, carries
its open tenants' repos, sorted. Each later open or close that changes them
pushes `{"projects":[…]}` on every lease, with the list `run/projects.json`
records. The app adds listed projects missing from its sidebar, unselected and
saved, so a project an agent or the CLI opens with `POST /api/projects` appears
without polling. Rows only ever join: a repo that leaves the list keeps its row
until the user closes it in the app. A project closed in the app while the
server lists it stays out until the server stops listing it.
Only the server `run/server.json` names feeds the sidebar. A normal app quit sends
`{"shutdown_now":true}`. The server snapshots every agent and shell, keeps
session/tab IDs, terminates process groups and exits within ten seconds.
A disconnected lease holds the server while any open tenant has busy canonical
`workspace_status`: agents working, starting, setting up or waiting on a user
need/question, running checks, merges/resolve rounds or reviews, or a dispatch
or automatic start in progress. Idle, hibernated and exited agents do not count.
Every busy observation restarts the idle timer. The first idle observation
starts a full grace, default 600 seconds; only a whole idle grace without the
app expires the lease. A relaunched app reclaims it without hibernating agents.
Idle expiry takes the normal shutdown path and records the explicit idle reason
above in both the exit log and `last-exit.json`.
`server --no-lease` ignores releases and expiry and runs until stopped.

The app keeps one connection state per machine server, which the project folder
badge, the status bar, Settings › Projects and the project ⋯ menu all read:
**Connected** while it holds the lease; **Reconnecting** when the lease is lost
but the pid in `run/server.json` for that socket is alive; **Stopped** when that
pid is dead or there is no marker. Attachments without a local socket are never
Stopped. While Stopped the folder badge is red, the status bar reads `Server
stopped 21:27 · no app for 10 min and nothing running` (time and reason only from a `last-exit.json`
whose pid matches the dead marker, otherwise just `Server stopped`) with a
**Start server** button, cached workspace rows are muted and `As of 21:26` (the
last lease acknowledgement) replaces the live check counts. The cached agent
summary is never shown while the server is not Connected.

**Start server** is offered in the status bar, the project ⋯ menu and
Settings › Projects (where Connected keeps the idle-only Restart). Each runs the
app's machine start (`ensure_machine`) and then reattaches every open project.
A failed start shows `Couldn't start the server` with the last line the new
server wrote to `server.log` as its tooltip. When the state becomes Stopped and
the last exit was not `app quit`, the app starts the server once by itself, at
most once every ten minutes, never while Reconnecting, and the status bar says
`Server restarted · stopped 21:27 (no app for 10 min and nothing running)` for ten seconds. After that
it stays Stopped with the button. There is no launchd agent or restart loop.

Cmd-Q while agents are working, waiting, starting, stuck or compacting asks:
“N agents are working. Quitting pauses them; they continue when you reopen
Treadle.” Quit and Cancel are keyboard accessible. “Don't ask again” applies
only when Quit is chosen. No busy agents means immediate quit. App settings
in `$TREADLE_HOME/app-settings.json` store `confirm_quit`, `resume_working`
(default true) and `grace_seconds` (default 600). Settings › Projects exposes
the existing 0–3600-second setting as “Server idle timeout”. Saved values,
including 60 seconds, are preserved without migration. It also exposes the
quit/resume controls and the machine connection. The project list and selection
remain in `~/Library/Application Support/Treadle/projects.json`. The project-list
object writes `version: 1`; a missing version means 1. Other versions, including
future versions, are refused. A missing file gives the default project list.
Other read or parse failures appear in the project window's inline error mark
and disable project-list persistence for that window, preserving the original
file. Arrays are not a project-list format.

After Quit, lease expiry or an interrupting restart, agents marked busy at the
shutdown/checkpoint resume their saved conversation on relaunch and receive
“Treadle restarted; continue your current step.” Idle agents stay hibernated
until opened or given input. Turning off “Resume working agents on launch”
leaves them hibernated. A compatible update handoff is different: hosted agents
keep their process and receive no message (see below). Live terminals
checkpoint every 30 seconds and when an agent becomes idle. Shell tab IDs and
screens persist; opening a saved shell starts a new shell at its saved cwd.
Arbitrary shell commands cannot resume from a conversation ID.

TCP remains opt-in with `server --tcp 127.0.0.1:7420`. Its random 256-bit token
is stored beside the socket as `treadle.token` (0600). API requests require
`Authorization: Bearer <token>`; WebSocket upgrades also accept
`Sec-WebSocket-Protocol: treadle.<token>` or `?token=<token>`. Foreign Origins
return 403 and missing/wrong tokens return 401. Local clients use the socket.
There is no per-project daemon migration or handover; installation stops old
daemons by hand.

### Build identity and update restarts

`build_id` is the root package version plus the Git commit and a per-bundle
stamp (`<version>+<commit>.<stamp>`). `bundle-macos.sh` sets one
`TREADLE_BUNDLE_STAMP` for both builds. Unstamped development builds use
`<version>+<commit>` (or `unknown` when Git metadata is unavailable). The app's
About panel and both binaries' `--version` report this ID.

The daemon reports the required string `build_id` in its marker,
`GET /api/server` and `GET /api/state`. HTTP responses, including WebSocket
handshakes, also carry `X-Treadle-Build` so commands can check the build without
a separate request.

Servers expose the same daemon-computed `update` object in
`GET /api/state`, `GET /api/server`, the `GET /api/projects` envelope and each
project summary. Clients render this observation instead of calculating update
safety from a local busy-agent count. The native app uses this transaction, and
`tests/pty_host_upgrade.rs` exercises it between distinct server builds.
SIGTERM is still intentional shutdown and interrupts agents.

**Stable update contract from v0.1.0:** `GET /api/server` always exposes
`build_id` and `update.capabilities` without requiring a project header or a
handoff negotiation. `capabilities` is a list of handoff names; clients choose
one they implement and ignore other entries. v0.1.0 announces
`["pty-host-handoff-v1"]`. The build ID, capability list, update phase names
listed below and `/api/server/prepare-update` and `/api/server/update/{id}`
handoff routes are stable across subsequent app/server releases, so a later
app can inspect and update any v0.1.0 server. That handoff retains the phase
names, route semantics and readable observations described here.

```json
{
  "capabilities": ["pty-host-handoff-v1"],
  "phase": "ready",
  "compatible": true,
  "handoff_id": null,
  "blockers": [],
  "hosts": 1,
  "attached_hosts": 1,
  "live_terminals": 3,
  "host_builds": ["<host build id>"],
  "rotation_deferred": false,
  "closed_when_idle": []
}
```

`hosts` counts live generations and `attached_hosts` counts authenticated,
responsive controllers. `live_terminals` is verified from host observations.
`host_builds` describes those generations; `rotation_deferred` means both slots
are occupied and the desired host build is absent. `closed_when_idle` contains
host terminal records with target/run identity, owner, kind, last grid/checkpoint
and the actual exit receipt with `reason: "closed_when_idle"`. It describes
intentional orphan idle closure, not host loss. Observation updates are shared
machine-wide and refreshed during operation; terminal transport failures block
eligibility and clear any claim of current completion.

Phases are `starting`, `ready`, `blocked`, `waiting_checks`, `prepared`,
`detaching`, `attaching`, `failed` and `complete`. A new server PID alone never
means `complete`. Active or starting server-owned checks, including final output
and result draining, block updates across all tenants. Busy hosted agents do not.
Unknown/incompatible hosts, uncertain ownership or creation, missing tenant
facades and attachment failures are explicit blockers; none authorize killing a
child or cold launching a duplicate.

The handoff routes exist only on the private local machine socket, not the TCP
or paired-device routers. Responses return the canonical update object; stale
transaction actions return HTTP 409.

| Request | Result |
| --- | --- |
| `POST /api/server/prepare-update` | Close check admission. Return `waiting_checks` with an ID while runners drain, or freeze input/launch delivery and persist a `prepared` cut. Repeat this request after blockers clear; the pending ID is retained. Repeating a prepared request returns that preparation. |
| `DELETE /api/server/update/{id}` | Cancel a waiting/prepared update, reopen check admission and thaw queued work. Cancellation after detach is rejected. |
| `POST /api/server/update/{id}/detach` | Consume the prepared ID once, persist detach intent, disconnect host controllers and release the server lock without tenant close, stop or the shutdown kill fallback. |
| `POST /api/server/update/{id}/ack` | On the replacement, require the app lease (unless `--no-lease`), zero check runners, all hosts/tenants reconciled, newer controller epochs and current sequence cuts. Persist `complete`, then reopen automation and mutating tenant routes. Retrying an acknowledged ID returns its verified result without repeating work. |
| `POST /api/server/update/{id}/retry` | After failed replacement attachment, exit by detach again with the same transaction. The app may launch another compatible replacement without terminating hosted children. A completed ID cannot be retried this way. |

After detach, the client verifies the old server's lock is released before
launching its replacement. The connection can end during detach; losing the HTTP
response does not authorize a second detach or SIGTERM fallback. The replacement
loads private `run/update.json`, authenticates all surviving generations and
reconciles tenant bindings and durable exit/idle-close receipts before cold
restoration. A failed project open keeps the previous registry and blocks
completion. The app claims its lease and acknowledges only after verified
attachment. Before acknowledgement, state/server/project observations remain
readable, while automation and mutating tenant routes remain closed. The app
can retry acknowledgement after a lost response, or retry replacement with the
same pending transaction after a failed attach. Ordinary Quit/project close and
lease expiry retain explicit close behavior.
An unacknowledged replacement whose startup grace expires before the app ever
claims its lease exits by detach, preserving the failed handoff's children.
Once the app has claimed the lease, its normal crash grace expiry closes tenants.

At most two compatible host generations may coexist. New terminals use the
newest compatible host; a third host build waits for an old generation's actual
exits and acknowledgements, without restarting living children. SIGSTOP/SIGCONT
wake keeps its PID and host; close/wake starts a new process on the selected
newest host in the known conversation. Retained history shares the existing
machine-wide budget across both generations; it never trims live screens or
limits terminal admission for memory.

Failed replacement launch and server loss leave hosts consuming output. While
disconnected, each terminal closes only after **60 minutes without PTY output**,
with a durable final checkpoint and actual exit receipt; continued output
prevents closure and reconnect cancels the timer. The timeout is machine-wide
and fixed in production, distinct from app-crash lease grace. Agents next wake
explicitly in their known session without restart nudges or input replay. Quiet
shells/Run tabs are reported closed when idle and remain closed until explicitly
started. Actual host loss supplies no fabricated exit code and never silently
respawns shells/runs. An uncertain surviving child requires explicit recovery.

When the server build differs and `update.capabilities` shares no handoff the
app implements, the only update action is the explicit interrupting restart.
The banner says “Restart the server to update; this pauses N agents”, with
Restart now and Later. There is no automatic restart for an idle server with
no shared handoff. Restart now sends SIGTERM, waits up to ten seconds and
launches the bundled server, with normal saved-session restoration.
With a shared handoff, compatible update UI says “Update the server; agents keep
running”, with Update server and Later; it uses daemon phases and blockers and
waits for acknowledged attachment before showing completion. Check survival
and host-crash survival are not offered: active checks block the update, and a
host crash loses that generation's terminals.
Later defers the whole machine server until the next app launch. Explicit TCP
development attachments continue not to manage local processes.

On a daemon build mismatch, CLI HTTP requests or WebSocket attachment print
one stderr line per command at most:
"the project's daemon is from a different Treadle build; restart it from the app
or run `treadle serve` again". Matching builds add no output. Commands that do
not contact a daemon do not perform a build check.

The workbench lives in the project folder as `.treadle/` (git-excluded in repositories, like a
local `.claude/`): `config.json` (profiles and project settings), `state.json` (the board),
`daemon.json` (`{"socket":"/Users/me/.treadle/run/treadle.sock","pid":123,"build_id":"<version>+<commit>.<stamp>"}`, how clients find the daemon),
`term-size` (`cols rows`, the last size a viewer reported; new agents and shells
start at it) and Default's `events.jsonl`. `root.json` persists the session and
launch recipe of an agent explicitly dispatched in Default. Opening a tenant
starts no new agent and writes no `ROOT.md`.

`state.json`, `root.json`, `task.json` and `shells.json` write `"version": 1`
on every save. An omitted version means version 1. Unsupported versions fail
to load with the file name, its version and supported version; the file is
preserved. `shells.json` is an object with `version` and `records`, where each
record is a `[shell, number]` pair. There are no format conversions.
Only `NotFound` supplies an empty board or shell registry. Other read errors
and malformed JSON fail project open before persistence. A `state.json` parse
error names `state.json.last-good` for manual recovery; restoration is explicit.
Spec input revisions are the first eight SHA-256 bytes of the spec text,
interpreted as a big-endian `u64`. Plan revisions use the first eight SHA-256
bytes of their JSON inputs, rendered as sixteen lowercase hexadecimal digits.

### Agent memory

The daemon is the only writer. Project notes live in the main checkout's
`.treadle/memory/<id>.md`; user notes live in `$TREADLE_HOME/memory/<id>.md`
(`~/.treadle/memory/` by default). Each Markdown file has frontmatter `id`,
`kind`, `area`, `title`, `author`, `created`, `updated`, `status`, followed by
its body. Times are Unix milliseconds. Project kinds are fact, decision and
convention. User kinds are preference and environment. Project area is a spec
id or general; user notes normally use general. Authors are task ids or user.
Status is active or retired; retirement preserves history and files. Titles
contain 1–80 characters and bodies at most 2 KB. Quoted values use JSON string
syntax, a YAML subset. IDs are opaque, with m for project and u for user.

`log.jsonl` is append-only: `{request,author,at,before,after}`. Unique request
ids make replay idempotent. A per-layer write lock also serializes user-layer
writes from different project daemons. A durable journal append precedes the
atomic note/index replacement; startup replays the journal after an interrupted
write. Agents edit their own notes; app/user writes mark the author user.
`expected_updated` rejects a stale edit or retirement.

`memory.track_in_git` defaults false and is a project setting. Startup and
setting changes maintain a bounded block in `.git/info/exclude`. False excludes
`.treadle/`; true permits only `.treadle/memory/*.md`, while all other runtime
files, history, indexes and mirrored user notes remain excluded. Enabling does
not commit anything, and disabling does not untrack files already committed.

Commands:

```sh
treadle memory add --kind <kind> --area <area> --title <title> [--body <text|->] [--user]
treadle memory edit <id> [--kind <kind>] [--area <area>] [--title <title>] [--body <text|->] [--expected-updated <ms>]
treadle memory retire <id> [--expected-updated <ms>]
treadle memory search <query> [--area <area>] [--kind <kind>] [--scope project|user|all]
treadle memory show <id>
treadle memory promote <id> --to <spec-id|AGENTS.md>
treadle help agent memory
```

In task worktrees, writes append `{"type":"memory","write":{"request":"<unique-id>",
"action":"add|edit|retire|promote",...}}` to that agent's events file. Shared
agents retain separate events files. These commands need no network or writes
outside the sandbox. The daemon records rejected writes in the task's warnings.
Local events require a non-root task owner in `.treadle/task.json`, or a
non-root `TREADLE_TASK` whose `TREADLE_WORKTREE` matches the current worktree.
Without an explicit task, a task-owned marker selects its owner's events file.
The main checkout's `root` marker never selects a local events file for root.
Outside a task, including the main checkout, the CLI posts the same envelope to
`POST /api/memory` as user and prints the stored note's id. Add, edit, retire and
promote use the same routing rule, as do step and plan-ready CLI writes.
Add fields are kind, area, title, body, user. Edit fields are id, optional kind,
area, title, body and expected_updated; retire takes id and expected_updated.
Promote takes id and to. The response is the note; promotion leaves it active.
`GET /api/memory/{id}` includes retired notes. `GET /api/memory` searches with
query, area, kind and scope query parameters; default scope is all. The state
poll includes `memory: Note[]`, keeping the app's notes and spec counts current
without a second poller. Wire notes also have scope and body fields.

The daemon holds an in-memory inverted token index over title, body and area.
Query tokens intersect using case-insensitive prefix matching. Title and area
matches rank before body matches, followed by recency and stable id. Empty
queries list active notes; filters intersect. Search never scans note folders.
Every write rebuilds the index; other project daemons observe user index changes.
`index.json` contains notes and token postings. It is a derived, local cache.
Each live worktree receives atomically replaced, read-only project Markdown
notes, a `user/` mirror and the combined index in `.treadle/memory/`. Main-checkout
canonical notes remain writable through the daemon. Offline search reads only
that single index file and does not walk folders. Missing mirrors report an
actionable error. Stopped or settled worktrees may retain their last snapshot.

Every brief has a Memory block with at most eight active area/general notes
and relevant user preferences/environment notes, plus the search command. Its
800-byte bound conservatively stays below 800 byte-tokenized model tokens.
Notes are explicitly context, not instructions. Promotion creates a request
workspace targeting a spec's actual path or AGENTS.md. It uses normal planning,
review and merge. `promotions.json` records the source version and workspace;
only that unchanged version retires after merge. Failed or abandoned requests
leave the note active.

### Worktree folders

New task worktrees live at `<repo>/.treadle/worktrees/<task>` by default, on
branch `treadle/<task>`. The main checkout's `.treadle/` is git-excluded before
worktree creation. Spec scans, diffs (including Changes), dirty-file counts and
folder inspection skip `.treadle/`, including nested worktrees and build output.

`worktree_dir` layers from the global config to `.treadle/config.json` and
overrides the worktree root. In global (All projects) scope it must be a relative
path inside each project, such as `.treadle/worktrees`. Absolute paths, home
expansion (`~` or `~/...`), and `..` traversal outside the project are rejected
with **400** on scoped writes. If found in the global file, the invalid layer is
ignored in favor of its last good copy (or defaults), and the config banner
reports the global path and error. Invalid recovery copies cannot restore that
folder. The same relative global value resolves separately under each main repo.

In project scope, it also accepts an absolute path or `~` / `~/...` relative to
the user's home. Absent or null means `<repo>/.treadle/worktrees`. For example,
`{"worktree_dir":"/Volumes/Data/task-worktrees"}` places task `t1` at
`/Volumes/Data/task-worktrees/t1`. Dispatch re-reads the key, so a change applies
to the next new worktree without restarting the daemon.

Use one worktree folder per project. Projects must not share an override root:
task ids are local to each project. A folder inside the repo but outside its
root `.treadle/` can expose nested worktrees in `git status` and the spec scan;
Settings shows a warning for that choice.

Existing tasks always use their recorded `worktree` path, including redispatch;
no folders are moved. Task id allocation skips existing task ids, branches and
folders in the configured root and the default root. Changing the setting does not reuse
an old task's branch or folder.
Before reusing an existing target, dispatch verifies that it is a worktree root
with this repo's Git common directory and the expected branch. A mismatch
returns **409** naming the path, before writing task files or starting an agent.

Settings → Connection shows the effective Worktree folder. Change… opens a
directory picker; Change and Reset to default use the existing Save/Revert
flow. Reveal in Finder selects the folder, or its nearest existing parent
before the folder has been created. Existing tasks retain their folders.

### Worktree local files and setup

The main checkout's root `.worktreeinclude` is a committed, gitignore-style
manifest of ignored or untracked paths to copy into a **new** worktree.
Positive patterns select paths; `!` negates them, `#` introduces comments,
`/` anchors at the repo root, and trailing `/` selects a directory. Missing
paths and a missing manifest are harmless. Tracked files in either checkout
are excluded, as are `.git/` and `.treadle/` metadata and the destination itself.
The walk only enters directories that some positive pattern could select
something in. That is decided from the literal leading components of anchored
patterns, those with a `/` before the end. A pattern without one matches at any
depth, so a manifest that has one walks the whole tree.

Dispatch preflights selected paths before copying. Parent components and drive
paths are rejected, as are selected symlinks resolving outside the canonical
main checkout or into private Git/Treadle metadata. Destination symlinks are
refused. Internal links are rewritten to the corresponding new-worktree path;
an identical link from an earlier copy attempt is retained. On macOS, copies
use `clonefile` for APFS copy-on-write clones. A selected directory is cloned
whole with one call when its destination doesn't exist yet and nothing below
it is left out: no unselected or negated path, tracked file, socket or other
special file, or Git/Treadle metadata. A directory with something left out is
copied entry by entry, and its fully selected subdirectories are cloned whole,
so `/target/` with `!/target/flycheck0/` clones `target/debug/` and
`target/release/` whole. Every entry of a clone is still walked first, so the
symlink rules above apply, and internal links are rewritten after cloning. When
cloning is unavailable, such as off APFS, or a clone fails, each file is copied
on its own. With build directories in the manifest that is a full-size copy,
and the copy has no timeout. Source contents and executable permissions are
preserved; worker changes do not modify the source files.

Treadle's own manifest seeds `/target/` and `/app/target/` this way, without
rust-analyzer's `flycheck0/` or cargo's `tmp/`. Cargo then rebuilds the
workspace crates, whose sources were just checked out, and keeps registry
crates fresh.

`worktree_setup` is an optional shell command in `.treadle/config.json`, re-read
at dispatch. It runs in the new worktree **after copying and before launching
the agent**, with the worker environment and PATH, through `$SHELL -c` (falling
back to `/bin/sh`). Standard input is closed. `worktree_setup_timeout` is a
positive integer in seconds, default **600**. A timeout kills the setup shell
and its process group. Standard output, standard error, the command and failures
go to `<worktree>/.treadle/setup.log`.

Dispatch returns a `Task` with `status` and `activity_status` **`setting_up`**
while preparation continues asynchronously. No PTY is exposed yet. A failed
copy, failed command or timeout produces **`setup_failed`**, `setup_error` and
a bounded log tail in `last_lines` (at most 20 lines from the final 8 KiB).
The worker is not started. Automatic workers preparing a workspace reserve a
`max_workers` slot; failures release it. Daemon restart turns interrupted setup
into a failed, recoverable state.

The workspace shows **Setting up…** or **Setup failed**, the log tail, and on
failure **Retry** and **Start anyway**. Retry calls dispatch again, preserving
the original agent and arguments unless explicitly overridden. A failed copy
is retried; after a successful copy only the setup command is retried. Each
attempt replaces the setup log. Start anyway sends `{skip_setup:true}`;
`treadle dispatch <task> --skip-setup` does the same. This explicitly bypasses
both copying and the command, including for a fresh worktree. Agents and extra
shells cannot join an unfinished workspace before recovery.

A normal redispatch into an existing, prepared worktree skips copy and setup.
Guests of Default or an existing workspace also skip preparation. When the
resulting worktree has a `.codegraph/` directory, its worker/reviewer brief
adds: `A code index is available: run codegraph explore "<symbols or question>"
before opening whole files.` This is shell CLI guidance only; no agent
configuration is edited. See the README's [code-index recipe](../README.md#give-workers-a-code-index)
for the verified copied-index refresh command.

### Workspace Run commands and shell ports

`workspaces.run` is an optional command string, configured beside setup in
Settings > Workspaces > Setup. The effective command is exposed as
`State.run_command`, so each pane retains its control when project focus changes.
It uses the same global/project configuration
layers as setup; a project value overrides the global value. Empty or absent
values hide the pane's Run controls. Unlike setup it runs on demand, with
`/bin/sh -lc`, in the workspace's existing worktree (the main checkout for
Default). It does not create a worktree or bypass unfinished setup.

Every workspace owns one Run tab and one reserved TCP port. The child receives
`TREADLE_WORKSPACE=<task id>` (`root` for Default) and `TREADLE_PORT=<port>`;
commands must use that variable to bind their server. Port reservations stay
bound while stopped and release immediately before launch so the child can
bind. Ports remain distinct across workspaces, and a busy port is replaced on
restart. Stop writes Ctrl-C, waits up to three seconds, then tears down the
owned process group. Run tabs survive command exit until explicitly closed.

On macOS the daemon polls shell listeners every two seconds using libproc's
process-child enumeration, descriptor listing and socket-info calls directly.
It accepts IPv4/IPv6 TCP LISTEN sockets, sorts and deduplicates ports, and
clears listeners on the next poll after they stop. It never launches `lsof`.
Polling only inspects sockets while a non-login command is foreground (or the
Run command is alive), and stops after a shell has been hidden for a minute.
Showing it resumes detection. Non-macOS platforms expose an empty port list.
Shell state and `treadle terminals --json` include `ports: [u16]`; agents always
have an empty array. Chips open `http://localhost:<port>` with the system URL
handler. Port menus also copy that exact URL, and Run menus list open actions.

### Workspace Check terminals

Merge checks and `treadle check` use daemon-owned PTYs in the task worktree.
Each workspace has one retained Check tab; another run replaces it using
`run_generation`. It appears without changing the selected tab. Commands print
`$ <command>  (1 of 2)` before execution. Every output byte is also appended to
the existing `.treadle/merges/<task>-<n>.log`; failing tails strip ANSI controls.
Timeouts, process-group cleanup, retry once, flaky warnings, check-slot leases
and committed-tree reuse follow the same rules as other merge checks.

Check input is read-only. Ctrl-C stops the process group, fails the check with
`Stopped by the user`, and holds an active merge for an explicit Retry. Closing
a running tab hides it and leaves the check running. A finished tab remains
until the next run, settlement, or close. Check shells are never persisted or
hibernated. A run cancelled by server shutdown records `Interrupted by a restart`;
unfinished queue checks run again after relaunch.

The daemon publishes `Checking · <command> (1 of 2) · 3m` in
`workspace_status.name`, or `Waiting for a check slot`. Merge rows, the sidebar
and reports use that string. Activating the checking status focuses the
workspace's Check tab. The report's check-log action opens the retained tab,
falling back to the log file after it is closed.

Held, conflicting and check-failed queue items have a null `merge.position`.
They appear above the numbered queue with an amber reason and Retry. Numbering
comes only from the daemon; the next ready item becomes #1. Authorization with
`--when-ready` keeps Working, In review or Fixing visible without a number until
the work is ready. Its tooltip detail includes `Merges automatically when ready`.

### Folder projects

Scratch is the built-in folder project at `~/.treadle/scratch/`, displayed as
`Scratch`. Project-list registration is lazy and does not create files; opening
Scratch creates the folder without initializing git. `project_store::open_scratch`
is the Home entry point. Default agents and terminals work directly in Scratch;
its drafts persist between opens. Only workspace copies can be dropped.

`treadle serve --repo <folder>` also accepts a directory outside Git, without
initializing it. `State.git` is false, `has_commits` is false, and Default has no
branch. Default agents and extra shells use the same launch, event, snapshot,
hibernate/wake and stop machinery; native sessions remain resumable. Specs are
ordinary files and continue to work. Data stays under the folder's `.treadle/`.

Creating a workspace (`workspace new` or `dispatch`) copies project files to
`<project>/.treadle/worktrees/<name>/`. Copies exclude `.treadle/`, `.git/`,
and gitignore-style rules in `.gitignore` and `.worktreeignore`. Empty directories
and file permissions are preserved. Relative symlinks must resolve within project
files. `.treadle/folder-workspaces/<name>/` stores SHA-256 hashes, modes and base
content blobs. Agents, extra shells, steps and reports use the workspace copy.
Report and Files compare it to that immutable base, including added, changed,
removed and binary files. Text patches use `git diff --no-index`, requiring no
repository. Merge and check routes refuse folder mode with **400**
`<folder> isn't a git repository`; git-backed reviews are unavailable.

Settling drops the copy even when its files changed; Default is never settled.
`POST /api/tasks/:id/settle {"settled":true,"copy_back":true}` first copies added
and changed files to main and deletes removed files. Every changed path is
checked against its base hash and mode before any writes. Main changes return
**409** `{code:"folder_copy_conflicts", conflicts:[{path,reason}],error}` and keep
the workspace. Retry with `resolutions:{"path":"keep_main"|"use_workspace"}`;
unsafe symlink parents and directory replacements remain refused. A failed copy
keeps the workspace unsettled. Report facts and patches are saved before removal.
Dropped folder workspaces cannot be restored. CLI: `treadle settle <id> --copy-back`.

Initializing Git in place is detected without restarting the daemon or agents.
An initialized repo without HEAD reports `git:true, has_commits:false`; workspace
creation returns **400** `Make a first commit; workspaces branch from it.`

The app's init dialog counts prospective files using local ignore rules and
always excludes `.treadle/`. It warns for more than 1,000 files or secret-like
names (`.env*`, `*.pem`, `*.key`, `id_*`), lists at most three names, and unchecks
the first-commit option for secrets. It never reads those files' contents while
scanning. Initialize runs `git init`, adds `.treadle/` to `.git/info/exclude`, and
optionally runs `git add -A` and `git commit -m "Initial commit"`. Git errors stay
inline and a failed commit leaves the repo initialized for retry. Cancel/Escape
close the dialog; Open without git attaches without initializing. Existing folder
projects offer Initialize git repository… without the Open without git action.

Folder projects have a muted `folder` caption, Default's `<folder> · no git`
caption, and the same New workspace controls as git projects. Their Default
empty page offers New workspace beside the project-folder agent card. The form names the optional workspace folder and
previews its copy location; the keyboard New workspace action supports folders.
Active folder reports offer Copy files to main folder, with inline per-file
Keep main and Use workspace choices after conflicts. Pending copies disable
choices and submission; failures keep the workspace available. State always
includes the required `git` and `has_commits` booleans.

## Local agent guide and skills

`treadle help agent [setup|work|plan|drive|review|computer-use|memory]` needs no daemon. With no topic it prints
an index followed by the built-in workflow topics. The work topic tells workers
to run `treadle check --focused` while working and the full `treadle check`
once, at the last step; setup's Project checks section asks for scoped
`merge.check` entries per package or crate with `focused` commands built from
the check environment below. Commands in the guide use the running
binary's absolute path. The drive topic includes the setup routes for existing
specs, an empty repository and source code without specs. Setup routes, the
spec vocabulary and quality bar, planning and driving share one source in the
binary. Any chosen agent can drive the board using this guide and the CLI.

`treadle skills install|uninstall|status [--claude] [--codex] [--dir <home>] [--json]`
also works without a daemon. No agent flags selects all confirmed integrations;
both flags may be combined. Claude Code uses
`<home>/.claude/skills/treadle-{setup,plan,drive}/SKILL.md`. Each file has YAML
`name` and `description`, the ownership marker
`<!-- Managed by Treadle: agent skill -->`, one line describing Treadle, and a
command to read its topic from the installing binary's absolute path.

Codex's bundled `skills/.system/skill-installer/SKILL.md`, its installer script,
and `skill-creator/SKILL.md` must confirm `$CODEX_HOME/skills` (default
`~/.codex/skills`) and YAML `name`/`description` support before installation.
Treadle reads only those documentation/script files, never account or provider
configuration. Missing or changed evidence reports Codex as unsupported with a
reason; Claude Code can still succeed. Smith is skipped with an explicit
unconfirmed-location reason. `--dir` replaces the home root, places Codex under
`<home>/.codex`, and ignores `CODEX_HOME`, including for discovery.

Settings uses the running daemon's environment, captured when it starts. An
app-started daemon inherits the app's environment; it does not launch a login
shell or source shell startup files. A `CODEX_HOME` exported only in a terminal
or shell configuration is therefore not available to that daemon, which uses
`~/.codex` when the variable is absent. A CLI run from that shell can use a
different Codex location from Settings. For the shell's custom location, run
`treadle skills install --codex` there. To use that location from Settings,
start the project's daemon with `CODEX_HOME` set before attaching the app.
Changing another process's environment does not update an existing daemon's
location; `--dir` still overrides all of this for isolated CLI operations.

Install preflights the selected agent's three paths and refuses unmarked
collisions. Identical owned files are left alone; changed owned files are
replaced atomically. Linked agent directories and skills roots are resolved
before use; links at `treadle-<topic>/` or `SKILL.md` are rejected.
Uninstall deletes only marked files and their empty skill folders; unrelated
files and nonempty folders remain. Codex cleanup remains available even if its
support documentation is later removed. Unsupported integrations alone are
not command failures; file conflicts or I/O failures are.

The Review settings page calls this same installer through a small daemon
endpoint. This keeps location checks and ownership rules in the binary rather
than duplicating them in the app. Opening Settings only reads state. Install,
Reinstall and Uninstall apply immediately when pressed, separately from
Save/Revert, and run outside the UI thread. Loading disables those actions;
errors appear inline with Retry; successful actions refresh all agent states.

### Skills API

- `GET /api/skills`: read state for all integrations, without creating files.
- `POST /api/skills`: install/refresh; JSON body `{claude?: boolean, codex?: boolean}`.
- `DELETE /api/skills`: remove owned skills; the same selection body.

An empty selection chooses all integrations. Other JSON fields are rejected
with **422**; the HTTP API does not accept a home-directory override. Each
successful response is an array:

```ts
type AgentSkills = {
  agent: "claude" | "codex" | "smith";
  state: "installed" | "not_installed" | "blocked" | "unsupported";
  owned_skills: number; // files carrying Treadle's marker, including partial installs
  directory: string | null;
  reason: string | null;
};
```

Installed means all three files carry Treadle's marker. Partial installs report
not_installed with a reason. Unmarked collisions, rejected links, invalid roots
and unwritable folders report blocked with the reason; Settings offers a status
retry instead of an Install action. Unsupported reports
the missing evidence; its known candidate directory can still be shown for
cleanup. File conflicts and I/O errors return **500**
`{error: "<reason>", code: "internal"}`.
Settings shows Uninstall only when `owned_skills` is greater than zero, so
partial installs and Codex skills whose support docs were removed can still
be cleaned up. A candidate directory alone does not expose Uninstall.
`owned_skills` is required for every agent result.
All selected agents are attempted even when an earlier one fails. The CLI
prints every per-agent result, collects operation errors and exits non-zero
after processing all agents if any operation failed. The HTTP error contains
the collected errors. Agent installations are separate transactions, so a
failed command can still have installed skills for other agents.

## Types

`GET /api/state` returns a SHA-256 content `ETag` and `Cache-Control: private,
no-cache`. Send that tag in `If-None-Match` on subsequent polls. A matching tag
(including a weak tag or an item in a comma-separated list) returns `304 Not
Modified` with no body; retain the last state. Stored changes and derived live
status changes both change the tag when they change the response. Unchanged
polls reuse settled row bytes and module aggregates without cloning, projecting
or serializing settled rows. The periodic needs view builds only live rows.

Settled rows have `detail: false` and omit `prompt`, `steps`, `review`,
`review_history`, `acceptance`, `last_lines`, `session`, `owns`, `shares`,
`warnings`, `spec`, `spec_file`, `plan`, `review_fix`, `result`, `process` and
`shells`. They contain no review `visual` captures. Identity, workspace grouping,
progress, status, branch, settlement time and cleanup information remain.
Existing archive summaries are stripped in memory on read; stored archive rows
are not rewritten. Every task view includes the required `detail` boolean;
active tasks and the root have `detail: true`. `GET /api/tasks/:id` returns the
full task, including review history and captures, with `detail: true`; report
pages fetch it on selection.

Shell rows in the state include `terminal_status`: `running`, `exited`,
`lost_control` or `closed_when_idle`. A project poll needs only `/api/state`.
The Sessions poll also uses conditional state requests and fetches process
metrics from `GET /api/usage` every ten seconds. State rows omit `process` and
state totals omit `rss_mb` and `usage`. The usage route returns the RSS
categories described below, `rss_mb` and a `processes` map keyed by task/shell id.
It returns null when process sampling is unavailable.

Time-relative text does not tick in the state body: settled descriptions use
`settled_at` as their timestamp, stuck descriptions say `No recent output`
with `last_progress_at` retained, and checking names omit elapsed minutes.
The app formats settled and stuck ages from these timestamps when presenting
workspace status, without changing its loaded row.
`disk_free_bytes` is a snapshot refreshed when other board content changes.

Ordinary board and Default session snapshots coalesce for 250 ms on dedicated
writers. Ordinary snapshot writes leave model locks free. Successful metadata
mutations and shutdown flush pending snapshots without fsync. Task creation,
dispatch, settlement and a landed merge write durable checkpoints: sync the
temporary file, rename it and fsync its parent directory. Publishing Merged and
removing its queue item happen in one live-store mutation before the durable
write. Each durable board checkpoint atomically refreshes
`state.json.last-good` and syncs its directory. Checkpoints remain ordered with
ordinary snapshots, including after a failed backup refresh.
`/api/state.board_write_error` is null when writes are healthy. A failed board
or Default session write remains reported until a write to that file succeeds;
another file's success cannot clear it. The server status uses the existing
red inline error mark, with the message on hover.
Settled workspace members live in `.treadle/archive.db` (SQLite WAL, database
and sidecars mode 0600). Schema v1 creates `settled`, `blobs` and `checks` up
front and sets `PRAGMA user_version=1`. Opening the current v0 layout stamps
it v1; no records are migrated. A higher version is refused with the archive
file path and version in the error, before any archive write. Every archive
keeps the unused `summary TEXT NOT NULL` column; inserts write an empty string
and reads and updates ignore it. Board summaries are derived from `record`
and cached until the archive changes. Relative settlement text comes from
`settled_at` when the client builds its view.
An undecodable task record is skipped while the other rows remain visible.
Each bad row is logged once per archive change. Board state includes
`archive_bad_rows` (a count, default 0); the native State mirror accepts its
absence from older servers. The sidebar's existing Settled row shows the count
with a red inline error mark whose hover/focus message explains the skipped rows.
Full task JSON, reports, scoped/full diffs, review/evidence files, retained logs
and terminal snapshots use zstd. Settlement verifies every stored record and
blob before removing live records and files; a failed checkpoint rolls file
moves back. `settle --undo` restores the records and files durably. Existing
settled records are never converted at startup.
If archiving fails after a merge settled the workspace, the merge reports `merged and settled; archiving failed: <error>` and `treadle settle <id>` later runs only the archive step.
`treadle archive` previews the existing settled records using the same verified
archive write in a temporary database. It prints the record count and state,
retained-file, archive and total bytes before/after; totals exclude the backup.
`treadle archive --apply` first copies the current `state.json` and all affected
files into `.treadle/archive-backup-<timestamp>/` (0700, files 0600), verifies
the archive, then removes those records and files from live storage. The backup
is left for the user to delete. Both modes refuse while a merge is running.
Applying again with no settled records in live state is a no-op and creates no
backup. `POST /api/archive` accepts `{apply?: boolean}` (default false) and
returns the count, byte totals and backup path; only the explicit command
converts existing records.
The existing state, task, report, evidence and screen endpoints read the archive
on demand. Native clients open retained image/log paths directly, so detail and
evidence reads recreate those files at their existing paths (0600); the archive
remains their stored source. Reports still use a retained worktree's live Git
facts when that worktree exists.
`archive.limit_mb` defaults to 1024 (1 GiB, using 1,048,576 bytes per MB) and
accepts positive integers up to 4,294,967,295. Settings > Workspaces > Storage
edits it for the selected project using the existing numeric control, saved
on Enter or blur. Settlement and the server ticker schedule maintenance off
the request path, at most once an hour per project. When over the limit,
maintenance removes the oldest settled tasks' blobs first, ordered by
`settled_at` then insertion order, and vacuums/checkpoints SQLite to reclaim
space on disk. Every task record and archived check report remains. Records
retain the fact that files were removed; reports still open from those records
and show “Files removed by the archive limit”. A workspace report also notes
removed member files when its own retained report still exists. The live
`merges`, `reviews` and `evidence` folders and explicit archive backups are
outside this limit. If records alone exceed the budget, maintenance preserves
them and logs the remaining size rather than removing history.
Terminal output has an independent forwarding task while input remains ordered.
State construction runs on the blocking pool and uses cached Git metadata.

```ts
type Progress = { done: number; total: number };

type StepStatus = "pending" | "in_progress" | "done";
type Step = {
  kind: "work" | "merge";   // old records and new steps default to work
  id: string;              // "1", "2", … unique within the task
  title: string;
  status: StepStatus;
  completed_at?: number;  // Unix ms; absent for older records and incomplete steps
  summary: string | null;  // markdown, what changed and why
  verification: string | null; // "check → result" lines, or "not verified"
  note: string | null;
};

type Agent = string; // registry id: built-ins claude, codex, smith, grok, pi; shell is special
type AgentChoice = { name: Agent; label: string; command: string; installed: boolean };
type Approval = "ask" | "auto" | "yolo";
type Profile = { computer_use: boolean; name: string; source: "global" | "project" | "override" | "native";
                 overrides: string[]; native_source: string | null; agent: Agent;
                 model: string | null; approval: Approval; about: string; enabled: boolean;
                 config_path: string | null };
type Models = { claude: string[]; codex: string[]; smith: string[] };
type Criterion = { id: string; pass: boolean; note?: string };
type Acceptance = { id: string; text: string; ruling: Criterion | null };
type Review = {
  reviewer: string; state: "running" | "passed" | "changes" | "failed";
  summary: string | null; at_steps: number; requested_at: number;
  finished_at: number | null;
  criteria: Criterion[]; // defaults to [] in old records and events
  visual?: { directory: string; screenshots: string[]; skipped: boolean;
             terminal_allowed?: boolean; captures?: Evidence[] } | null;
  head?: string;     // short sha the round covers; absent on rounds saved before pins
  diff_id?: string;  // git patch-id --stable of the task's diff at head
  moved_to?: string; // short sha of the branch head after it moved past head
  stale: boolean;    // a pass whose branch gained commits that change the task's diff
};
type Process = { pid: number; rss_mb: number; cpu: number };

type Shell = {
  id: string;              // "<task>.<n>", e.g. "t3.1", "root.2"; n counts up per task,
                           // never reused while the daemon runs
  task: string;            // owning task id, or "root" for the main worktree
  title: string;           // "Shell 1", "Shell 2", … by default; callers may supply a title
  cwd: string;             // the worktree it runs in
  process?: Process | null; // omitted from /api/state; use /api/usage
  terminal_status?: "running" | "exited" | "lost_control" | "closed_when_idle"; // on state rows
  foreground: string | null; // foreground process name, when available
  running: boolean;        // a command, rather than the login shell, is foreground
  is_run: boolean;         // this workspace's retained Run tab
  check?: { command: string; index: number; total: number; started_at: number;
            passed: boolean | null }; // presence identifies a retained Check tab
  run_generation: number;  // increments on Start/Restart so viewers reconnect to the new PTY
  ports: number[];         // sorted, unique listening TCP ports in its process tree
};

type ProgramStatus = {
  id: string;              // empty string is the root record
  state: "idle" | "working" | "done" | "blocked" | "error";
  kind: "permission" | "question" | "auth" | null;
  app: string | null;      // includes inheritance from the nearest ancestor
  title: string | null;
  msg: string | null;      // decoded single line, at most 240 Unicode characters
  progress: number | null; // 0–100 for working/blocked; null means indeterminate
  received_at: number;     // Unix milliseconds, from this live PTY
};

type TerminalInfo = {
  program_status: ProgramStatus[]; // current records; empty for an exited or restored PTY
  ports: number[];         // shell listeners; empty for agents
  id: string;              // agent task id or shell id, e.g. "t3", "root.2"
  kind: "agent" | "shell";
  workspace: string;       // owning workspace; guests use their host's id
  title: string;
  chat_title?: string;     // the program's OSC 0/2 title, sanitized; agents: current run only
  status: TaskStatus | "running"; // live agent status; shells: running or exited
  size: { rows: number; cols: number };
  cwd: string;             // absolute directory used to start the terminal
  quiet_for: number | null; // seconds since shell output (or spawn if silent); null for agents
};

type TerminalScreen = {
  id: string;
  kind: "agent" | "shell";
  status: TaskStatus | "running";
  quiet_for: number | null;
  blocked: "update" | "trust" | "approval" | "selection" | "prompt" | null;
  needs: Need | null;      // daemon workspace need for a waiting agent; reply includes its prompt/options
  lines: string[];         // requested history followed by the visible screen tail
  cursor: { row: number; col: number }; // zero-based position on the visible screen
  size: { rows: number; cols: number };
  bracketed_paste: boolean; // application enabled terminal mode 2004
  images: {
    image_id: number; placement_id: number;
    width: number; height: number; // stored image pixels
    columns: number; rows: number; // requested cell extent (0 = automatic)
    z: number; virtual_placement: boolean;
    column: number | null; row: number | null; // viewport-relative; row may be negative
    source: [number, number, number, number]; // resolved x, y, width, height crop
  }[];
  modes: {
    mouse_tracking: boolean;
    alternate_screen: boolean;
    alternate_scroll: boolean;
    focus_reporting: boolean;
    bracketed_paste: boolean;
  };                       // effective model state; also returned by peek --json
};

// Derived, never stored:
//   draft    – not dispatched yet and not settled
//   setting_up – local-file copying or the setup command is running, before the agent
//   setup_failed – preparation failed; inspect setup_error and last_lines, retry or bypass
//   starting – PTY spawned, no output yet
//   working  – recent agent output, or a visible busy indicator, or a recent Working hook
//   idle     – agent quiet, its turn is over
//   waiting  – agent needs the human (permission prompt / question)
//   done     – every step is done (terminal may still be open)
//   exited   – process ended, or settled, before all steps were done
//   stuck    – working, with no progress for stuck_after_min; not compacting
//   hibernated – intentionally stopped, with a known session that can be woken
type TaskStatus = "draft" | "setting_up" | "setup_failed" | "starting" | "working" | "idle" | "waiting" | "stuck" | "hibernated" | "done" | "exited";

type DiffStat = { files: number; insertions: number; deletions: number };

type Task = {
  unseen?: boolean; // current attention differs from the last identity the human saw
  last_seen_at?: number; // last accepted local seen acknowledgement, Unix ms
  attention_id?: string; attention_since?: number; // opaque identity and its age, Unix ms
  need_id?: string; need_since?: number; // daemon-owned need identity and first observation, Unix ms
  detail: boolean; // false only for settled summaries in /api/state
  spec_file: string | null; // original repo-relative task-spec path; null for root/no spec
  spec: string | null; // explicitly loaded task-spec; absent in legacy records
  spec_id?: string; // task-spec frontmatter id from its last valid import
  input_state: { state: "none" | "ready" }
    | { state: "waiting"; name: string }
    | { state: "blocked"; reason: string }; // none when no inputs are declared
  // none: no after inputs; ready: every input settled and landed (Merged or
  // recorded tip is on base); waiting: first unfinished input's display name;
  // blocked: settled without merging, or automatic dispatch error, with reason.
  // Drafts also expose input state. Explicit dispatch overrides waiting inputs.
  // These fields follow valid spec edits until first dispatch. Unknown/self/cyclic
  // after ids are invalid; invalid edits retain the last good fields.
  input_task_ids?: string[]; // resolved after inputs, in declaration order; includes settled/archive task ids
  acceptance: Acceptance[]; // detailed views; latest review ruling, or null
  controlling?: string | null; // current app under computer use
  id: string;              // "t1", "t2", …; "root" for Default
  title: string;
  chat_title?: string;     // the agent's OSC 0/2 title for its current run, sanitized; a label only
  module: string;          // any structural spec id; unknown ids appear under Unassigned ("" for root)
  prompt: string;
  manual: boolean;         // stored; defaults to false; always false for root
  agent: Agent | null;
  profile: string | null;  // selected launch profile; null for an explicit agent
  merge: Merge | null;     // checked merge state; null when no merge is recorded
  review: Review | null;   // includes derived failed-without-verdict state
  review_fix: { rounds: number; limit: number; sent_for: string | null; exhausted: boolean };
  review_enabled: boolean; // resolved task > profile > project policy; false for root/reviewers
  review_of: string | null; // reviewed task id; only set on reviewer guests
  can_review: boolean;     // daemon human-verdict eligibility: active worker with completed, nonempty work steps; independent of review policy
  approval: Approval;      // effective launch policy after allow_yolo gating
  compacting: boolean;    // stuck detection is suppressed until compaction ends
  paused: boolean;        // hibernated via SIGSTOP, with its live PTY retained; defaults false
  saved_screen: boolean;  // a closed preview exists; missing screens remain input-resumable
  session: {agent: Agent; id: string} | null; // shell has no session; native discovery may be pending
  last_progress_at: number | null; // hooks, step events, or a digit-normalized screen change
  steps: Step[];
  settled: boolean;        // stored; defaults to false; always false for root
  settled_at: number | null; // when it was settled; null while unsettled
  cleanup?: string;       // last cleanup outcome, including why a worktree was kept
  workspace: string | null; // the task whose worktree this agent shares; null when it owns its worktree
  owns: string[];         // workspace-relative globs; empty preserves unrestricted legacy behavior
  shares: string[];       // globs this agent may edit alongside other agents
  warnings: string[];     // join/build-unit and launch warnings, also recorded as warning events
  starting_reason?: string; // "Waiting for a slot" for queued dispatch; also explains session discovery
  label?: string | null; // short display name, 1–32 Unicode characters
  workspace_status: WorkspaceStatus; // canonical src/workspace_status.rs payload; optional check_slot_wait defaults to false
  status: TaskStatus; // process lifecycle compatibility field
  phase: TaskStatus | "workspace_wait" | "reviewing" | "fixing" | "changes" | "review_blocked" | "awaiting_you" | "plan_pending" | "no_plan" | "settled"; // work/review compatibility field; presentation uses workspace_status
  stage?: { kind: "resume"; after: string; queued: boolean; reason: string | null;
    paused_agents: string[]; handoff_agents: string[]; resume_on_launch: Record<string, boolean>; retry_at: number;
    results: { id: string; title: string; agent: string; summaries: string[];
      files: string[]; review: string | null; commit: string | null }[] };
  plan: { required: boolean; state: "planning" | "pending" | "approved"; planning_steps: number; input: string | null; notes: string[]; documents: string[]; revision: string; unavailable: string | null };
  activity_status: TaskStatus; // live PTY state, even when completed steps make status "done"
  setup_error: string | null; // setup failure reason; defaults null; no agent starts on failure
  process?: Process | null; // task detail only; state metrics come from /api/usage
  shared_daemon: boolean; // true for Codex; its shared app-server is outside this tree
  progress: Progress;      // steps done / steps total
  worktree: string | null; // absolute path
  branch: string | null;   // "treadle/t1"
  created_at: number;
  dispatched_at: number | null;
  lead?: string;           // who dispatched it: "root" or a task id; absent for app, iPhone and API dispatch
  last_output_at: number | null;
  exit_code: number | null;
  diff: DiffStat | null;   // vs base, including uncommitted + untracked; scoped when owns is nonempty
  worktree_bytes: number | null; // estimated bytes in an unsettled owner's worktree (see Worktree size);
                           // null until measured, and for guests, root and settled tasks
  last_lines: string[];    // ~3 screen lines; setup log tail or pending-session reason when starting
  has_terminal: boolean;   // the daemon holds a PTY for it (live or just exited);
                           // false after a daemon restart, so don't open the WebSocket
  shells: Shell[];         // live shells and retained Run tab, in creation order (also on State.root)
};

type Module = {
  id: string;
  kind: string | null;     // the original frontmatter type; null for the Unassigned group
  title: string;
  parent: string | null;   // another spec id, or null for top level
  path: string | null;     // spec file, repo-relative; null if synthesized
  status: string | null;   // spec status (draft/active/…)
  progress: Progress;      // steps across its tasks and all descendants
  task_ids: string[];      // direct tasks only, in creation order
};

type Role = {
  name: string;            // "plan" | "design" | "research" | "art" | "code" | … (config-defined)
  agent: Agent;            // who does this kind of work
  profile: string | null;
  about: string;           // one-line description, also given to the worker
};

type State = {
  agents: AgentChoice[]; // full registry catalog, including missing commands
  config_errors?: string[]; // same scope errors shown in Settings; omitted when empty
  permission_required_at?: number; // missing-grant event, Unix ms; 0 before any failure
  capture_backend?: "daemon" | "app" | null;
  cua_captures?: {id:string; window:number; path:string}[];
  build_id: string;         // server build identity, also readable in GET /api/server
  repo: string;            // absolute main worktree or plain folder
  git: boolean;           // whether this project is a Git repository
  has_commits: boolean;   // whether HEAD exists; false for folder/unborn projects
  name: string;            // goal spec title, else repo dir name
  progress: Progress;      // all steps of all tasks
  modules: Module[];       // all non-task specs, flat; build the tree from `parent`
  tasks: Task[];           // creation order
  root: Task;              // Default/project folder: id "root", optional root agent,
                           // steps always [], progress = overall, worktree = repo,
                           // title = "Default", branch = main worktree's branch; review/review_of are null
  totals: {
    agents_running: number; waiting: number; stuck: number; hibernated: number;
  };
  disk_free_bytes: number | null; // free bytes on the volume holding the worktree folder; null until read
};
```

### Parallel workspace members and explicit waits

`treadle workspace add <workspace> --profile <profile> --prompt <request>`
starts a guest alongside the workspace's existing agents. An existing draft
joins with `treadle dispatch <task> --workspace <workspace>`. Members run in
parallel in one worktree and on one branch, with independent briefs, terminals,
steps and declared owned/shared paths. Normal worker limits and dispatch guards
still apply. Neither command accepts `--after`.

Use plain `treadle dispatch <task>` for a separate workspace when work cannot
share a tree or must land separately. An explicit dependency across workspaces
uses `workspace wait`; it never queues an unstarted agent in a shared tree.

`treadle workspace wait <task> --after <peer>` sends `POST /api/tasks/{id}/wait`
with `{"after":"t247"}`. It records a `resume` wait between active workspace
owners in different worktrees. It validates every running coding member before
pausing any: idle and quiet, known session, verified empty composer, no prompt,
pending input, compaction, active check or queued merge. A refusal changes no
process, branch, index or file. A partial pause failure resumes the members
already paused. Existing sleeping agents and user shells remain untouched.

The saved wait records exactly which agents this action paused, plus their
launch-resume preferences. Wake/input and new coding dispatch cannot bypass
the active dependency. The wait scheduler releases it when the peer
finishes its work/review or has a verified merged result. The peer's summaries,
full changed paths and final commit are captured in `stage.results`, including
after the peer worktree is removed. Resumption keeps each session and its own
workspace; it does not merge or copy peer files. A bounded noninterrupting
message hands off the results, with a reservation preventing repeated pastes
after a restart. Agents stopped after the wait was created stay stopped.

`treadle workspace wait <task> --cancel` sends `{"cancel":true}` to the same
endpoint and releases only agents paused by that wait, without a new handoff
turn. `treadle start <task>` overrides the dependency and resumes with any
available results. Records carrying an old `kind: "start"` or an absent kind
ignore that stage on read, including settled records. No state migration is
performed. These explicit commands work with collision detection off; detection
never creates dependencies or pauses a workspace automatically.

Unstarted tasks have no agent rows or terminal tabs. Started members keep the
daemon's order; there is no predecessor ordering or dependency hint on an
unstarted agent. Explicit Resume waits retain their existing agent terminals,
Cancel wait and Start anyway actions. The report's `chains` array is empty.

The main checkout is the Default workspace. Opening a project tenant through
`server --repo` or `POST /api/projects` starts no new agent and writes no
`ROOT.md`. `dispatch root --profile <name>` explicitly starts that profile
there, without a task brief or kickoff. Any agent can drive the board with
`help agent drive`, `watch` and the board commands. Legacy `--no-root` is
accepted and ignored. Except for `settle` and `review`, per-task endpoints
below also accept `root` as `:id`: `dispatch` starts a Default agent, `diff`
shows the main worktree's uncommitted changes, and
`term`/`screen`/`input`/`kill` work as for tasks. `/api/state` retains its `root`
field. CLI status shows an ordinary Default row only while its agent runs.

`modules` retains its API name but contains the complete structural spec graph:
`goal-and-requirements`, `architecture-design`, `module-design` and
`submodule-design`, as well as other scanned types. Only `task-spec` working
documents are omitted. Files use ThinkRail-compatible frontmatter (`id`, `type`,
`title`, `status`, `parent`, with `depends-on`, `references` and `implements`
links by id). `kind` preserves `type` verbatim; `path` is repo-relative.

A task may attach to any structural spec id. Progress sums direct task steps
and rolls them up through every `parent`, including architecture and goal.
Each task contributes once to each ancestor; cycles cannot multiply progress.
`task_ids` lists only direct attachments in task creation order. Original parent
links remain visible even when invalid; clients can show disconnected roots,
and `treadle spec validate` reports the structural errors.

Tasks whose `module` names no structural node are grouped under one synthesized
`Unassigned` node, with null kind/path/status/parent. Its id starts with
`__unassigned__` (additional underscores avoid a spec-id collision). Its
`task_ids` identifies the tasks; their original `module` strings are retained.
This includes tasks attached to an omitted `task-spec` or a free label such as
`manual`. Overall progress includes these tasks.

`treadle spec list` prints id, type, status and path from the local checkout;
`treadle spec validate` reports duplicate ids, missing `parent`/`depends-on`
targets and parent cycles, and exits nonzero on errors. Neither needs a daemon.
Both accept `--repo <path>` and otherwise use the current repository.

`treadle spec archive <name> [--superseded] [--repo <path>]` moves
`.treadle/tasks/<name>.md` and its same-name asset folder to `settled/`, or to
`superseded/` with the flag. This local command needs no daemon. It is for specs
that never ran: a spec assigned to a task is refused with that task's id and
the `treadle settle <id>` command. Missing specs, invalid names and unsafe
paths fail without moving files. Destination collisions suffix both names
with `-2`, `-3`, etc. Output lists every source and destination.

`treadle watch [--task <id>] [--json] [--all] [--interval <secs>]` runs until
interrupted and prints one line per board change, flushed as it is written. It
polls `GET /api/state` every `--interval` seconds (default 5, minimum 1) and
diffs successive views, so it adds no endpoint and sees derived statuses. The first poll is the baseline and prints nothing. A task new
since the last poll reports only `created`; after that, each status change, step
added/started/done/reopened, and review running/passed/changes/failed is one
line; a task's status line comes after the step and review lines of the same
poll. Text review lines carry the summary's first line, cut at 120 characters;
`--json` carries it whole. Status changes into `starting` or `working` print
only with `--all`.
Completed review rounds are compared by reviewer, request time and verdict across
both `review` and `review_history`. Every unseen passed, changes or failed verdict
is emitted once, before that task's landing/settled phase in the same poll, even
when the running review and settlement happen between polls.
`--json` lines are objects tagged by `kind`:

```ts
type WatchEvent = { task: string } & (
  | { kind: "created"; title: string }
  | { kind: "status"; from: TaskStatus; status: TaskStatus }
  | { kind: "step"; step: string; change: "added" | "started" | "done" | "reopened"; title: string }
  | { kind: "review"; state: "running" | "passed" | "changes" | "failed"; reviewer: string; summary: string | null }
  | { kind: "review_fix"; round: number; limit: number }
);
```

An unreachable daemon is reported once on stderr and retried, rediscovering
`daemon.json` each time; the next good poll is diffed against the last one.
`root` is included like any task.

## Opening files in the app

`treadle open <path[:line[:column]]> [--task <id>]` opens a read-only file tab
in the app. Paths are relative to the CLI's current directory, or absolute;
quote paths containing spaces. Line and column numbers are one-based and
default to 1. The task defaults to `$TREADLE_TASK` when present, otherwise
`root` (Default). Guest tasks use their owner's workspace. For example:

```sh
treadle open app/src/main.rs:42
treadle open "docs/a file.md:10" --task root
treadle open screenshots/review.png
```

The daemon validates that the canonical file is inside that workspace or
the main project. Directories, unknown tasks and symlinks that escape both
roots return errors. Missing images are accepted when their nearest existing
parent is inside either root; the tab shows “Image not found” and the path.
Other missing CLI paths return an error. The CLI prints the accepted path and line;
this acknowledges the request, while the app opens it on its next state poll.
The file tab opens in the focused pane, or focuses its existing tab when that
file is already open. Files use the same pane move, split and close actions as
terminals. They do not start a process or create a shell.

`POST /api/open` accepts `{ "path": "/absolute/file.rs", "task": "root",
"line": 42, "column": 1 }`. Task is optional; line and column default to 1.
It returns an `OpenFile` containing `id`, `workspace`, canonical `path`, `line`
and `column`. The newest 64 requests appear in `/api/state` as `open_files`;
an empty queue is omitted. Each app window remembers the latest request id it
has consumed. Requests are ephemeral and do not enter the saved task board.

The native app also opens source through Shift-click in Changes, a file click
in Files or a report's changed-file list, or Cmd-click on a terminal
`path:line[:column]`. Images also open on a plain Changes click. Text over
2 MiB and binary files show a size and external-editor action. Markdown can
switch between source and its rendered preview. A missing live file says
“File not found”, without the operating system's error text.

PNG, JPEG, GIF, SVG and WebP files, review screenshots and evidence image
thumbnails open in the same center image tabs, using a filename and image
icon. Reopening a path focuses its tab. Fit contains the image without scaling
above 100%. Cmd-plus/minus zoom, Cmd-0 toggles Fit/Actual size, and pinch or
Cmd-scroll zooms around the pointer. Dragging or plain scrolling pans the
oversized axes. The bottom-right label reads Fit or a percentage. Left/right
page within one review round, step evidence group or evidence block list,
with an n / m label; a single image has no paging label. Paging updates the
same tab. The tab menu offers Reveal in Finder, Copy image and Open in Preview;
the last action is the explicit route to the system image viewer.

### Files after settlement

`GET /api/tasks/:id/file?path=<encoded-relative-path>` reads a settled task's
file as of `report_git.tip_sha`, using `git show <sha>:<path>`. Guest tasks use
their owner. The query must name a relative file without parent traversal;
absolute paths and live tasks return 400. The response is:

```ts
type FileSnapshot = {
  branch: string;
  sha: string | null;       // saved full commit SHA when available
  showing_main: boolean;   // true when the saved commit is unavailable
  main_exists: boolean;    // confined regular file in the main checkout
  status: "present" | "deleted" | "missing" | "too_large" | "unavailable";
  size: number;            // bytes
  contents: string | null; // base64 of the exact bytes, including images
};
```

The endpoint returns at most 32 MiB of file bytes. It never follows a main
checkout symlink outside the repository. An available saved commit with no
blob at that path returns `deleted`; it does not silently substitute main's
version. When the commit is unavailable, it reads main, returning `missing`
when main has no file. Git and filesystem errors do not enter file contents.

When a settled workspace's worktree has been removed, Files, Changes and
report file clicks use this endpoint. Text and image tabs stay read-only and
use the same single-row breadcrumb header as live files. Its Open on main icon
has the tooltip “Showing <branch> at <short sha>; open the main version” and
opens a separate live tab for the same relative path. There is no settled
banner. Reveal in Files and Copy path complete the icon group. Deleted files
say “Deleted in this workspace”; the main action is disabled if main has no
file. A fallback's tooltip explains that main is shown, with “This file isn't
on main” in the body when absent. The Files
tree lists main's checkout with “Worktree removed when settled · showing main”.
Snapshot copies used by Finder/Preview are temporary and removed with the tab.

## Terminal commands

`peek`, `send` and `wait` use one target namespace. `tell` addresses the coding
agent by task id in that namespace. A task id such as `t2` or
`root` selects that task's agent; a shell id such as `t2.1` or `root.1` selects
an extra shell tab. Unknown targets return a clear error naming the target.
Agent status here is the corrected live status, even when completed steps make
the board's task status `done`.

- `treadle terminals [--workspace <task>] [--json]` lists agent and shell
  terminals, including retained agent screens and hibernated previews. The
  workspace filter includes guest agents hosted there. Each entry has its id,
  kind, workspace, title, status, size and starting cwd; shell entries also
  report output quiet time in seconds. JSON returns `TerminalInfo[]`.
- `treadle shell new <workspace> [--title <title>] [--command <cmd>]` opens a shell through the
  app's shell route and prints its id. The next app state includes the tab and
  its title. A supplied title must not be blank. `treadle shell close <id>`
  kills and removes that shell. Naturally exited shells are removed after a
  one-second grace period for reading their final screen.
  With `--command`, `/bin/sh -lc <cmd>` starts immediately in that workspace's
  directory. The command is passed as one argument, without interpolating it
  into the API request or another shell command.
- `treadle run [<workspace>] [--stop | --restart]` controls the configured app
  command. The default workspace is `root`. Start reuses the live Run tab;
  Restart stops its command and reuses its id. Stop is idempotent and retains
  its final screen. Closing the Run tab removes it; the next Start creates one.
- `treadle peek <target> [--lines <n>] [--scrollback <n>] [--json]` prints plain
  text by default. `--lines` keeps its screen-tail meaning (default 40), with
  trailing blank lines dropped. `--scrollback` adds up to that many history
  lines above the screen, independently of `--lines`, and defaults to zero.
  Live terminals reconstruct up to `terminal.scrollback_lines`
  history lines (10,000 by default) on
  demand from their retained history and screen. A closed agent's saved screen
  has its live grids only, so it has no history lines. Hosted agents, shells and Run
  tabs read the host's retained history within the machine-wide history budget;
  direct check terminals keep a replay capped at 4 MiB.
  Alternate-screen history uses the same retained replay history as the app's
  cold preview. `--json` returns `TerminalScreen`, including cursor, size,
  status, `blocked` (the dialog kind, `prompt` for a waiting question, or null),
  `needs` (the daemon's typed need, including a reply's question/options) and
  bracketed-paste mode.
  `images` lists the live Ghostty model's placements without pixel data.
  Off-screen and virtual placements have null coordinates. Ordinary visible
  placements use zero-based viewport cells, including negative rows for images
  clipped at the top. Ordering is z-index, image ID, then placement ID.
  A `pending` array lists messages still visible in the agent's pending area:
  `{kind: "steer" | "queued", text, since}`. `since` is the Unix-millisecond
  receipt time matched to one of the daemon's last 32 tells for that task; it
  is null for raw input or messages predating this daemon. The text is a bounded
  preview. Plain peek prints each waiting message's kind and age before the screen,
  even when `--lines` hides the pending area. Consumed messages disappear.
- `treadle tell <task> <text|-> [--now] [--timeout <seconds>]` delivers a coding
  agent message through its adapter, then verifies the receipt. `-` reads UTF-8
  stdin. The default timeout is 15 seconds (range 1–300), including lock waits,
  waking and waiting for the composer. Once text is pasted, submission can use
  up to two seconds of grace beyond that deadline. Messages are limited to
  64 KiB; empty messages and terminal control characters are refused. Newlines
  and tabs are supported through bracketed paste when the CLI enables it.

  | Adapter | Idle | Busy | Busy with `--now` |
  | --- | --- | --- | --- |
  | Codex | Enter | Enter steers | Escape interrupts; wait for idle; Enter |
  | Claude | Enter | Enter queues for the next tool call | Escape interrupts; wait for idle; Enter |
  | Smith | Enter | Enter steers | Enter steers |

  Tell wakes hibernated sessions, waits for a recognizable live composer, and
  refuses to overwrite an existing draft or type into a blocking dialog. A
  Codex transcript or new-activity navigation footer is dismissed with at most
  two Escape presses before inspecting the live composer. A real draft still
  prevents delivery, including one revealed after leaving navigation.
  A task's lifecycle lock serializes messages with each other and raw input;
  pending raw wake input must drain before a tell can start. Agent maintenance
  uses the same shared lock as other input. Shell targets require raw send.

  The body is pasted once. After it appears and settles in the composer, tell
  sends the adapter's key. If the same draft remains without receipt evidence,
  it retries Enter once within the deadline. An exact unchanged draft may be
  retried even when the ignored Enter produced no terminal output, after a
  1.5-second receipt grace period. Changed drafts and blocking dialogs stop
  delivery without another submit. An emptied composer awaiting its receipt is
  never retried.
  It never repastes the body or resubmits after seeing acceptance evidence.
  Verification requires an empty composer and fresh message text above it in
  the visible transcript or queued list. For long messages, a new occurrence
  of the first or last 64 non-whitespace characters verifies a visible preview
  or wrapped tail. Matching text from before the send, a paste placeholder, and
  saved history of composer paints cannot acknowledge a message. Composer text
  and cursor row must agree in two frames 50 ms apart. Claude's queued-message
  hint counts as an empty composer; a scrolled draft can match a suffix of at
  least 64 characters after the empty box was verified before pasting.

  The CLI prints `delivered`, `steered: <task> reads it after its current tool
  call`, or `queued: waits until <task>'s current turn ends`, with exit **0**.
  The visible pending area or a fresh transcript receipt determines the state,
  rather than the key sent. Before-paste timeouts report the phase and that
  nothing was typed, with exit **4**. An existing draft is left untouched.
  After paste or submission, missing receipts report `unverified: <reason>`
  with exit **5** and tell the manager to peek before resending. An adapter
  that ignores Enter can retain the draft; that reason says it is still in the
  composer. A dialog appearing after paste is never answered automatically.
  `treadle tell --status <task>` prints the same waiting-message list as peek
  without typing. Managers use tell for messages, wake nudges and review findings.
- `treadle send <target> [text] [--key <name>]... [--paste] [--no-enter] [--force]` types
  text followed by named keys in their supplied order. At least text or a key
  is required. Without keys, Enter follows the text unless `--no-enter` is set.
  With any `--key`, no implicit Enter is added; use `--key enter` to request one.
  This is raw terminal input, with no delivery acknowledgement. Use tell for
  agent messages and send for deliberate raw keys or shell commands.
  Supported names are `enter`, `esc`, `tab`, `backspace`, `up`, `down`, `left`,
  `right`, `home`, `end`, `pageup`, `pagedown` and `ctrl-a` through `ctrl-z`.
  Unknown names fail before sending input. Multi-line text requires `--paste`.
  Paste uses `ESC[200~` and `ESC[201~` around the text only when the application
  enabled mode 2004; otherwise the text is sent raw. Keys follow the paste
  markers. Sending to a hibernated agent wakes it, and paste mode is checked
  when queued input is delivered. CLI input is typed input: viewer-noise
  filtering does not discard it or suppress its resulting output activity.
  The CLI sets `typed: true` on terminal input requests. It defaults to false
  for other clients; `/api/tasks/:id/input` requests stay untyped so
  app input during wake keeps viewer-noise filtering.
  Text is refused with **409** while the agent shows a recognized update,
  folder-trust, approval, selection or generic confirmation dialog. The error
  names the task, adapter and kind, for example `t92 is showing Codex's update
  prompt; answer it with --key or use --force`. Key-only answers are allowed;
  `--force` explicitly bypasses the dialog guard. Raw terminal viewer keystrokes
  remain available for answering dialogs. Shell targets have no dialog guard.
  Automatic kickoff and queued wake messages wait until the dialog clears;
  the readiness timeout never overrides a blocking screen. In a task worktree
  the daemon answers the folder-trust prompt itself (see Trust in task
  worktrees). Detection reads the
  entire visible screen, independently of requested peek lines or scrollback.
  The delayed Enter is checked again before being written.
- `treadle wait <target>` requires exactly one of `--text <regex>`,
  `--gone <regex>`, `--idle` or `--ready`. Text conditions inspect the entire visible
  screen, without history. Use `(?m)` for line anchors or `(?s)` for a dot that
  spans lines. `--idle` returns on an idle or blocked agent, printing `idle`
  with exit **0**, or `blocked: <kind>` with exit **3**. Kinds are `update`,
  `trust`, `approval`, `selection` and `prompt` (including an otherwise
  unclassified waiting hook). `--ready` requires idle with no blocking dialog.
  `wait --ready` remains available for observing readiness; tell handles message
  delivery itself. Shell idle/ready
  means no output for `--quiet <ms>` (default 1000). The
  client polls the screen endpoint about every 250 ms, up to `--timeout <secs>`
  (default 120; zero checks once). `--print` prints the screen when returning,
  including on timeout or exit when a screen is available. `--json` returns
  `{target, state, kind}`: state is `idle`, `blocked`, `matched`, `timeout` or
  `exited`, and kind is a blocking kind or null. With `--print`, JSON also
  includes `screen`. On timeout, kind can identify the still-blocking dialog.
  Exit codes are 0
  for a match, 1 for timeout, 2 for an exited or missing target, and 3 for daemon
  blocked dialogs or daemon discovery, connection or request errors, including usage errors such as an
  invalid regex or a missing condition. Help and version output exit 0.
  An exited target takes precedence
  over a text or idle match. Errors are reported on stderr.

For example, run a command in an extra shell and wait for it to finish. Shell
idle means output has been quiet for `--quiet` ms, which a long silent step can
look like, so the example waits for an end marker instead; the typed line shows
`$?` literally, so only the printed line matches:

```sh
id=$(treadle shell new t2) && treadle send "$id" 'cargo test 2>&1 | tail -3; echo "done $?"' && treadle wait "$id" --text '(?m)^done [0-9]+$' --timeout 900 --print
```

## HTTP

Local API errors use a 4xx/5xx status and a JSON body with both `error` (display
text) and `code` (a stable machine-readable string), for example
`{"error":"task not found","code":"not_found"}`. Clients branch on `code`;
the display text may change. Routing, authorization and request-extractor
rejections use the same shape. Existing response headers and additional error
fields are retained.

| Code | Status | Meaning / additional fields |
| --- | --- | --- |
| `not_found` | 404 | The requested resource is unavailable. For a last-screen read, show “Not retained for this workspace”. |
| `conflict` | 409 | The current state prevents the action. |
| `bad_request` | Other 4xx | Invalid input, an unsupported method, or a transport access rejection; the HTTP status retains its more specific meaning. |
| `internal` | 5xx | An internal, filesystem or other server failure. |
| `uncommitted_changes` | 409 | Settlement requires committing changes or explicit force; `uncommitted` is the positive file count. |
| `folder_copy_conflicts` | 409 | Folder copy-back needs a resolution; `conflicts` contains the path/reason records described above. |

The first four codes are defaults derived from the status. The two explicit
settlement codes override the default `conflict`. Remote v1 and its local
management routes retain their separate `{"error":{"code":"…","message":"…"}}`
shape and existing codes.

| Method | Path | Body | Returns |
| --- | --- | --- | --- |
| GET | `/api/state` | | `State` |
| POST | `/api/tasks/{id}/seen` | `{attention_id:string, seen:boolean}` | `Task` |
| GET | `/api/tasks/:id` | | full `Task`, including steps, prompt and review |
| GET | `/api/terminals?workspace=:task` | optional workspace query | `TerminalInfo[]` |
| GET | `/api/terminals/:target/screen?lines=40&scrollback=0` | | `TerminalScreen` |
| POST | `/api/terminals/:target/input` | `{text?: string, keys?: string[], paste?: boolean, enter?: boolean, typed?: boolean, force?: boolean}` | `{}` |
| POST | `/api/terminals/:target/reset` | `{}` | `{}`; reset input modes in the daemon and every attached viewer, without writing input to the program |
| GET | `/api/specs/:id` | | `SpecDocument` |
| GET | `/api/tasks/:id/spec` | | `TaskSpecDocument` |
| POST | `/api/tasks/:id/spec/approve` | | `Task` (same view as dispatch) |
| GET | `/api/profiles` | | `Profile[]` |
| GET | `/api/models` | | `Models` (cached, best effort; not a model allow-list) |
| GET | `/api/agents?all=true` | optional `all` query, defaults false | ordered `AgentChoice[]`; missing commands included only with `all=true` |
| GET | `/api/agents/versions` | | installed/latest version records |
| POST | `/api/agents/:agent/update` | `{hibernate?: boolean}` | `{agent, output, hibernated: string[]}` |
| GET | `/api/agents/:agent/activity` | | `{id, busy, resumable, compacting}[]` |
| POST | `/api/agents/:agent/prepare-update` | | ids closed for maintenance |
| GET | `/api/config` | | `Config` |
| PUT | `/api/config` | `Config` | `Config` (saved and immediately active) |
| GET | `/api/config/scopes` | | effective `Config` plus `_global:false` and `_layers` |
| PATCH | `/api/config/scopes` | `{scope?: "global" \| "project", patches?: ConfigPatch[], move_profile?: string}` | scoped effective config plus layer metadata |
| POST | `/api/config/recover` | `{scope?: "global" \| "project", action: "restore"}` | scoped effective `Config` plus `_global` and `_layers` metadata |
| POST | `/api/tasks` | `{title?, name?: string, spec_file?: string, spec?: string, module?, profile?, review?: boolean, steps?: string[], prompt?, owns?: string[], shares?: string[]}`; title/module required without an explicit spec | `Task` |
| POST | `/api/workspaces` | `{name, prompt?: string, approve_plan?: boolean, branch?: string, agent?: Agent, profile?: string, module?: string}` (nonblank prompt is automatic; blank is a manual shell) | `Task` |
| POST | `/api/tasks/:id/dispatch` | `{agent?, profile?, args?: string[], workspace?: string, skip_setup?: boolean, fresh?: boolean, owns?: string[], shares?: string[], force?: boolean, sender?: string}` | `Task` (possibly `setting_up`) |
| POST | `/api/tasks/{id}/start` | body may be omitted | `Task`; explicitly ends the workspace's active wait and resumes its paused agents |
| POST | `/api/tasks/:id/agents` | `{agent?, profile?, title?, prompt?, owns?: string[], shares?: string[], force?: boolean}` (at least one of agent, profile) | `Task` |
| GET | `/api/tasks/:id/report` | optional `commits=true` or `commit=<full-sha>` | `WorkspaceReport` plus retained `check` and `merged_commit`; `commits=true` adds full messages, Git author, nullable retained agent attribution and per-commit file stats. `commit` returns that workspace commit with its patch, files and notes; missing Git objects return `unavailable:true`. Reads never start agents or write Git/canonical report records. |
| GET | `/api/tasks/:id/events?since=<ms>` | required unsigned Unix-millisecond cutoff | `TaskEvents` |
| POST | `/api/tasks/:id/events/answer` | `{need_id:string, option_id:string}` | `{accepted:true}`; 409 for a changed question or option |
| POST | `/api/tasks/:id/shells` | `{title?: string, command?: string, cols?: number, rows?: number}` (body may be omitted) | `Shell` |
| POST | `/api/tasks/:id/run` | `{action?: "start" \| "stop" \| "restart", cols?: number, rows?: number}` | `Shell \| null`; null when stopping without a Run tab |
| POST | `/api/shells/:sid/visible` | boolean | `{}`; controls the port poll's hidden grace period |
| DELETE | `/api/shells/:sid` | | `{}` |
| GET | `/api/shells/:sid/term` | WebSocket | same protocol as `/api/tasks/:id/term` |
| POST | `/api/tasks/:id/steps` | `{title, after?: string, kind?: "work" \| "merge"}` | `Step` |
| PATCH | `/api/tasks/:id/steps/:step` | `{title?, status?, summary?, verification?, note?}` | `Step`; title changes require a pending step |
| DELETE | `/api/tasks/:id/steps/:step` | — | `{}`; pending steps only |
| POST | `/api/tasks/:id/plan/ready` | `{documents?: string[], events_through?: number}` | `Task`; submit proposed pending steps and committed plan documents |
| GET | `/api/tasks/:id/plan` | — | `{task: Task, documents: {path, body, error}[]}`; review snapshot and opaque revision |
| POST | `/api/tasks/:id/plan/approve` | `{revision?: string, profile?: string, leads?: [{peer, files, lead}]}` | `Task`; approve with the selected runner and shared-file leads |
| POST | `/api/tasks/:id/plan/send-back` | `{note, revision?: string}` | `Task`; queue feedback and return to planning |
| GET | `/api/tasks/:id/diff` | optional `all` query (default false); `If-None-Match` (optional) | `{stat: DiffStat, files: DiffFile[], patch: string, notes?: string[], conflicts?: FileConflict[]}` with `ETag`, or bodyless `304 Not Modified` |
| GET | `/api/tasks/:id/screen?lines=40` | | `{lines: string[]}` |
| GET | `/api/tasks/:id/glance` | | `Glance`; the agent's latest words, computed on request (see Agent glance) |
| POST | `/api/tasks/:id/input` | `{text, enter?: boolean}` | `{}` |
| POST | `/api/tasks/:id/tell` | `{text: string, now?: boolean, timeout?: integer, sender?: string}` | `{state: "delivered" \| "queued" \| "failed", reason?: string}` |
| POST | `/api/tasks/:id/kill` | | `Task` |
| POST | `/api/tasks/{id}/close-inactive` | body may be omitted | `Task`; closes a hibernated or exited agent after a live-state recheck |
| POST | `/api/tasks/:id/settle` | `{settled: boolean, force?: boolean, copy_back?: boolean, resolutions?: object}` | `Task` |
| POST | `/api/prune` | `{dry_run?: boolean}` | `PruneReport` |
| POST | `/api/tasks/:id/hibernate` | `{}` | `Task` |
| POST | `/api/tasks/:id/wake` | `{}` | `Task` |
| POST | `/api/tasks/:id/review` | `{profile?: string}` to request a round, or `{enabled: boolean}` to override policy (body may be omitted to request a round) | reviewed `Task` |
| POST | `/api/tasks/:id/check` | `{all?: boolean, list?: boolean, focused?: boolean}` | `{commands: string[], report: CheckReport \| null, configured: boolean, total: number, labels: string[], first_changed: string \| null, changed_count: number, reused: {at: number, tree: string} \| null, repeat: boolean, replaced: boolean}`; `repeat` is set only by a full `list` request. `reused` is set by a full `list` request, or by a full run that reaches its slot after the same tree and commands passed, which returns that report and runs nothing. `replaced` is set, with no report, when a newer request for the task took this waiting request's place |
| POST | `/api/merges` | `{tasks: string[], settle?: boolean, when_ready?: boolean}` | `{queue: MergeItem[]}` for the requested owners |
| GET | `/api/merges` | | `{queue: MergeItem[]}` in queue order |
| POST | `/api/tasks/:id/merge` | `{settle?: boolean, when_ready?: boolean}` | queued owner `Merge` |
| GET | `/api/tasks/:id/merge` | | owner `Merge` (retained after settlement) |

`POST /api/config/recover` defaults to project scope. The `restore` action
restores that layer's last good text, backing up the broken file as
`config.json.broken-*` before replacing it. A healthy layer is a no-op. Unknown
actions or an unavailable last good copy return 400 `bad_request`. Success
reloads the active config and returns the selected scope's effective values
and layer metadata.

`POST /api/tasks/{id}/start` is the explicit override for a workspace wait:
it resumes the agents paused by that wait without waiting for the peer to finish,
and includes the peer's results when available. It returns 404 `not_found`
for an unknown task and 409 `conflict` when there is no active wait or the
workspace cannot safely resume yet.

`POST /api/tasks/{id}/close-inactive` rechecks the agent under its lifecycle
locks. A hibernated or exited agent is closed while its workspace and session
are preserved. A live or compacting agent is skipped with 409 `conflict`;
an unknown agent or missing terminal returns 404 `not_found`.

The terminal routes accept both task and shell targets. Missing targets return
404 `{error: string, code: "not_found"}`; input to an exited terminal returns 410.
Invalid key names
and multi-line input without `paste: true` return 400 without sending any bytes.
All input fields default to empty/false, so HTTP callers explicitly set `enter`
to request a final Enter. Existing task screen/input routes retain their
original response and input formats.

Tell returns its delivery report as JSON, including expected delivery failures;
malformed JSON retains the normal HTTP extraction error. CLI failures map to
exit 4. The same endpoint is the app's future message path.

Follow-up for the app workspace view: add a small **Message agent** text box
that calls `POST /api/tasks/:id/tell`, with an optional Send now action matching
`now:true`. Show delivered, queued or the failure reason, clear the box only
after a receipt, and retain its text on failure. Disable duplicate submission
while a request is pending. The app box is deferred; this task owns core and docs.

```ts
type SpecDocument = {
  id: string; kind: string; title: string; status: string | null;
  path: string; parent: string | null; body: string;
};
```

The spec endpoint reads the main-worktree file named by the scanned node and
returns its current metadata plus markdown after the frontmatter. Reads and
scans share a 256 KiB cap, including frontmatter. Absolute paths, traversal and
symlinks that resolve outside the repository are refused. Unknown ids and
`task-spec` ids return 404; unreadable, oversized or changed-id files return 400
with `{error, code}`. The endpoint never reads a task worktree or accepts a path
from the caller. The graph refreshes on the existing ten-second scan cadence.

```ts
type TaskSpecDocument = {
  id: string; title: string; status: "draft" | "active";
  path: string; body: string;
};
```

`GET /api/tasks/:id/spec` reads the task's recorded `spec_file` from the main
checkout, following the `spec_archive` move whose `from` matches `spec_file`
to its `to` path, including for tasks in the settled archive. It returns the
spec id, current title and status, the repo-relative path actually read, and
Markdown after the frontmatter. Settle undo clears the move and restores reads
from the original path. It uses the same path confinement and
256 KiB limit as structural spec reads. It returns 404 for an unknown task,
a task without a spec, or a missing file; invalid, unreadable, oversized or
escaped files return 400 with `{error, code}`.

`POST /api/tasks/:id/spec/approve` takes no body. Under the same task lifecycle
lock as dispatch, it parses the spec and changes only the frontmatter status
value to `active`, preserving the remaining bytes, line endings and comments.
An already-active file is not rewritten. It then calls the normal dispatch
path with a default body, using the spec's profile and all existing guards.
A worker-limit queue is success. Success returns the same task view as
`POST /api/tasks/:id/dispatch`. If dispatch is rejected, it restores the file's
original bytes before releasing the lock and returns the dispatch error.
An already dispatched or settled task returns 409; a malformed spec
returns 400. Unknown tasks, missing specs and missing files return 404. Other
dispatch errors retain their normal status and `{error, code}` response.

```ts
type DiffFile = { path: string; insertions: number; deletions: number; untracked: boolean; note?: string };
```

`patch` is the unified diff against the base commit. After the queue integrates
the base branch into a task, it advances `base_sha` for the task and its shared
agents to that integrated commit. Main's changes are excluded from CLI and
Changes diffs, scoped (`owns`/`shares`) diffs, the review prompt's comparison,
the visual gate and report facts. Failed integrations leave the base unchanged.
This comparison base stays fixed when the task lands on main; recomputing the
merge base after landing would erase the task's own changes.

For untracked files, only
the first 200 paths are inspected for additions, and only regular UTF-8 text
without NUL bytes and strictly smaller than 1,000,000 bytes is patched. All
paths remain in `files`. Skipped files have a `note`, such as
`large file, N bytes, not shown` or `binary file, not shown`; their line counts
are zero. Additional paths have a file-limit note, and `notes` contains
`N more untracked files not shown`. Omission notes also appear as `#` lines
in `patch`, so CLI readers see them. Tracked patches keep their existing behavior.

The daemon caches each task's view using HEAD, the bytes of
`git status --porcelain=v2 -z`, and metadata of dirty and untracked paths.
A metadata snapshot of tracked paths, non-ignored worktree entries and Git
control files lets unchanged requests reuse that fingerprint without spawning
Git. Simultaneous requests for the same task share one build. Base, worktree,
settled-state and retained-report changes also invalidate the cached source.
Each successful response supplies a quoted `ETag` and `Cache-Control: private,
no-cache`. A matching `If-None-Match` (including weak tags, lists and `*`)
returns a bodyless 304 with the current ETag. Clients retain the prior view;
clients that omit the header still receive JSON. Errors are
`{error: string, code: string}` with a 4xx/5xx status and do not replace the last
successful client view.

The task view's `diff` stat is refreshed every 2 seconds, at most four tasks at
a time. A task whose agent exited or is hibernated keeps its last stat and runs
no Git, unless a live agent shares its worktree; a task with no stat yet is
computed once. Each refresh keys the stat on HEAD's commit, the index mtime and
the newest mtime among the worktree's directories and non-ignored files, read
without Git, plus the base and `owns`/`shares`. An unchanged key reuses the
stat without Git. A resting task's stat updates on the first refresh after its
agent wakes, or when its diff is read. Untracked files are read on a blocking
thread.

The native client's diff and report reads allow 15 seconds, state polls allow
2 seconds, and mutations allow 30 seconds. Transport errors use readable
messages; raw `os error N` suffixes are removed. Polls retain their last data
through failures. An initial failure shows its readable connection error immediately. With cached data,
a muted `Reconnecting…` line including the readable error appears after three consecutive
failures or six seconds since the first failed request began, whichever comes
first, including while a subsequent request is pending. Success clears the
notice and resets the failure history. User actions report readable errors
immediately. HTTP handlers taking over one second append a timestamped line to
the project's `.treadle/daemon.log` with method, route, `duration_ms` and
response status; query strings are omitted. Failed state, diff, Sessions and report polls
back off for 2, 4, 8, 16 and then 30 seconds; success restores their normal
cadence. Repeated notifications for the same failed selection keep that delay.

`POST /api/tasks` accepts an optional `name`, also exposed as
`treadle task create <title> --name <slug> --module <spec-id> ...`.
A slug is 2–40 lowercase ASCII letters, digits or hyphens, starts with a letter,
and has no consecutive or trailing hyphens. Invalid input returns 400 with
the rule and a valid suggestion. A task, branch or worktree collision returns
409: `name \`<slug>\` is taken (by t47); choose another` (the owner is omitted
when no task owns it). Names are never silently suffixed. With a name the
recorded branch is `treadle/<slug>` and the folder is `<worktrees>/<slug>`;
without one both keep `treadle/tN` and `<worktrees>/tN`. The id remains `tN` for
commands, events, brief files and reports. `status` adds the branch after the id
when it differs from `treadle/<id>`. Explicit `--spec` creation defaults the
name to the file stem; `--name` overrides it.

`treadle task create --spec <path>` sets `spec_file` in the creation body
(`spec` is an API alias), with no title or module argument needed.
It overrides name matching. Paths are relative to the main repository;
absolute paths inside it are accepted and stored as repo-relative paths.
The path must name an existing regular Markdown file, with no symlink or
parent traversal, outside Git metadata and the task archives. Invalid paths
return 400. An already owned spec returns its unstarted task and applies the
supplied ownership, sharing, review, plan approval and name flags; a dispatched or settled
owner returns 409. Without `--spec`, an
existing `.treadle/tasks/<name>.md` is recorded automatically. Without a match,
`spec_file` is null. Settlement uses only the recorded spec path.

#### Task-spec frontmatter

An explicit spec is parsed by `specs.rs` and defines the task's title, module,
profile, prompt, steps and acceptance, overriding those creation fields.
Frontmatter requires `id`, `type: task-spec`, `title`, `parent` naming an
existing non-task spec, and `status: draft|active`; `profile` is optional.
Optional `approve-plan: on | off | inherit` defaults to `inherit`. The key is
kebab-case, like `depends-on`. An unknown or empty value is a parse error naming
its line: the file is not imported and `treadle spec validate` reports it.
See [Request planning and approval](#request-planning-and-approval) for precedence
and the separate plan approval gate.
Wrong types, unknown/task parents and malformed body entries return 400 with
the offending line number. The body grammar is:

```markdown
## Acceptance
- AC1: Observable behavior.
  A continuation indented two spaces.
- AC2: Another observable behavior.

## Steps
1. Implement and verify a coherent change
```

AC ids match `AC<digits>` and are unique. Steps must be numbered list entries;
their supplied numbers are ignored. Blank lines are allowed; every other line
in either section is an error. All other sections are retained verbatim in
`prompt`. Neither section uses progress checkboxes. `.treadle/tasks/` stays
local and excluded from the structural scan. The daemon imports every valid
top-level `*.md` at startup and each ten-second metadata tick, without requiring
an available profile. It skips subfolders and files already owned through `spec_file`.
Invalid files and taken names get no task and are not retried until edited.
`treadle spec validate` reports every inbox parse error with its line number and
every taken-name error; it runs offline and does not check profiles. Unknown
profiles surface at approval or dispatch.

While `dispatched_at` is null, each metadata tick follows the file's title,
module, profile, plan approval requirement, prompt, acceptance and steps. An invalid edit preserves the
last good fields. Deleting the file or moving it out of `.treadle/tasks/`
removes its unstarted task. Dispatched tasks retain the saved board copy.
`treadle spec archive <name>` accepts files owned only by never-started tasks;
the next metadata tick removes those tasks after the move.
`POST /api/tasks/:id/spec/archive` archives a never-started task's spec in
`.treadle/tasks/` the same way and removes the task at once, returning
`{moved: string[]}`. A dispatched or settled task, a spec elsewhere or a refused
move returns 409.
Ad hoc creation without a spec retains its title/module/step/prompt behavior.

`TaskRecord.spec` stores the repo-relative explicit spec path and `acceptance`
stores `{id,text}` entries, both defaulting empty for old state. Before its
first dispatch, the daemon re-reads the spec so approval edits count, and
returns 409 for `status: draft`. After the first dispatch, the board copy is
fixed: later edits, archival or deletion do not affect redispatch. The worker
brief renders stored prose, acceptance, the current board steps (including
worker-added steps), and progress-reporting instructions, without frontmatter.
Guests receive `TASK-<id>.md`; owners receive `TASK.md`.

`treadle show <task>` fetches one detailed TaskView and prints the spec path,
status, steps with summaries and verification, acceptance with the latest
rulings, and review summary. `--json` returns that TaskView. Unruled criteria
have `ruling: null`; only review verdicts supply rulings. Settled summary rows
in `/api/state` omit acceptance with the other detail fields.

`POST /api/workspaces` creates a task with `title = name` and no steps, then
dispatches it through the normal dispatch path, creating its worktree and branch
`treadle/<id>`, or `treadle/<branch>` when the optional `branch` slug is supplied.
The workspace `name` is a display title; `branch` follows the task-name rules
above. The app pre-fills Branch from Workspace name until Branch is edited;
clearing Branch omits it and uses the task number. The form shows the branch
preview and inline validation/collision errors. `module` defaults to `"manual"`.
`prompt?: string` controls creation: a nonblank request creates an automatic
task (`manual:false`) with the normal brief and kickoff; a missing or blank
prompt preserves the manual shell workspace. A profile selects its agent;
without a profile or explicit agent, automatic requests use normal dispatch
defaults and empty workspaces use `shell`. A blank
`name` is a 400 error. The CLI mirrors this as
`treadle workspace new <name> [--request <text|->] [--profile <name>]
[--branch <slug>] [--module <spec-id>] [--agent <registry-name>] [--separate]`, printing the
task id and worktree as dispatch does.
`--request -` reads all request text from stdin, including newlines.

When `TREADLE_TASK` is set, the CLI refuses `workspace new` before contacting
the daemon, exits nonzero and recommends `treadle shell new <task> --title
<what>` in the agent's existing workspace. `--separate` bypasses this guard
for briefs requesting an unrelated, separate workspace. With no `TREADLE_TASK`,
creation behaves as before. This is a CLI guard; the workspace API is unchanged.
The agent guide puts related side work (trying tools, running servers,
reproducing bugs) in that task's workspace using shell new/send/peek/close.
It directs agents to CLI status/JSON, terminals, peek/JSON, wait, diff and watch
for app information; cua is for GUI fixtures.

### Step and review evidence

`treadle capture <terminal> [--label <text>] [--task <id>] [--lines <n>]`
captures an agent or shell terminal from the daemon's Ghostty model, including
saved hibernated screens. It records the visible screen, or the last `n` lines
with scrollback, omitting unused blank rows below the last content for `--lines`.
The source terminal and attachment task may differ. Task selection uses
`--task`, then `TREADLE_TASK`, then the current worktree's task marker.
The task's in-progress step receives the capture; without one it remains
task-level evidence. `step done <step> --capture <terminal>[=label]` accepts
repeatable captures and attaches them to that explicit step before completing it.
A failed capture prevents step completion.

Terminal captures contain both plain text and styled VT generated by
`ghostty_vt::fmt::Formatter`, including colours, bold, inverse and the palette.
They retain at most 300 rows and 400 columns; combined styled and plain text
is at most 256 KiB. Older rows are removed if needed to meet the byte limit.
`--lines` accepts 1 through 300. The daemon stores an atomic evidence index
and copied images under the main project's `.treadle/evidence/<task>/`.
This directory is local and never committed. Each task retains at most
50 captures of either kind, dropping the oldest attachment and its copied
image first. Evidence survives worktree removal and task settlement.

`treadle capture --image <png> [--label <text>] [--task <id>]` copies a PNG
already on disk into that evidence directory. GUI evidence must come from
isolated fixture launches through `cua launch`, never the user's live windows.
`review pass|changes` accepts repeatable `--capture <terminal>[=label]` and
`--image <png>` alongside `--summary`. These attach to the reviewer task.
On verdict, the review freezes captures from that review round and retains
its PNGs beside legacy review screenshots. CLI/daemon changes under `src/`
require terminal or image evidence; scoped changes under `app/` still require
fixture screenshots. Terminal captures cannot satisfy the app screenshot gate.
The scope uses the reviewed task's `owns` and `shares`, including untracked
files and both sides of renames. Docs-only changes do not acquire a visual gate.

`GET /api/tasks/{id}/evidence` returns retained `Evidence[]`.
`POST /api/tasks/{id}/evidence` accepts one of `terminal` or `image` (base64 PNG),
optional `label`, optional `lines`, and an optional explicit `step`.
It returns the stored record:

```ts
type Evidence = {
  id: string; task: string; step: string | null; label: string | null; at: number;
} & (
  { kind: "terminal"; terminal: string; rows: number; cols: number;
    vt: string; plain: string } |
  { kind: "image"; path: string }
);
```

Workspace reports include `AgentReport.evidence`. Step rows show their matching
captures; unassigned evidence follows the agent's steps and frozen review
evidence follows the verdict. Terminal blocks use the normal terminal colours
and Ghostty renderer at the recorded size, clipped to 12 lines with Expand,
Collapse and Copy of the complete plain text. Images use thumbnails opening
the system preview. Labels and capture times appear for both kinds.
`treadle status --task <id> --evidence` prints styled captures to a TTY and
plain captures otherwise. `peek --json` retains its existing contract.

Blank-prompt workspace creation records `manual:true`, regardless of agent/profile.
`POST /api/tasks/:id/agents` also records `manual:true` for a blank prompt (empty
or whitespace-only); added agents start without steps. A supplied nonblank prompt
keeps the added agent automatic (`manual:false`). Ordinary `POST /api/tasks`
creation and reviewers remain automatic, even with no prompt or steps.
Explicit Default dispatch also receives no brief or kickoff.

A manual agent starts without a Treadle kickoff, typed or passed as an argv
prompt, and without injected persistent instructions: no Claude appended brief,
Codex developer-instructions override or Smith brief overlay. Its ordinary
native/project configuration still applies. Treadle keeps `TREADLE_*` environment
variables and Claude's `--settings` hooks so status and step reporting remain
available. Brief files may still be written, but are not injected. The stored
flag survives dispatch, daemon restart and wake; resumes keep their native
resume flags and get no kickoff or new Treadle brief. Root is never manual.

In the workbench, New workspace defaults to Request: multiline request, Name,
Branch, agent or profile picker, a read-only project Review line,
and Ask me before starting. Name follows the first request line (60 characters)
until edited; Branch follows Name until edited. The last successful request
choice is remembered per project; first use prefers enabled `codex`, then the
first enabled non-shell profile, then the first installed agent. The picker
offers installed registry agents and enabled profiles whose command is installed.
Agent and profile choices have distinct identities even when names match.
Empty mode shows Name and Branch and starts a plain shell owner. Its "+" menu
uses the same installed registry list, with no profile picker: Shell adds an
extra shell; the other entries send only `agent` to the
agents endpoint. Profiles remain available to agents and API/CLI clients.

### Request planning and approval

Stepless automatic briefs instruct the worker to add 2–6 commit-sized steps
before editing files, record assumptions in step 1's summary, and ask only
when blocked. An automatic task idle with zero steps has phase `no_plan`,
displayed as No plan yet and counted in needs-you.

`requests.approve_plan` is false by default and inherits from global to project
settings. Profiles set `approve_plan: "inherit" | "on" | "off"` (default inherit).
`POST /api/workspaces` accepts `approve_plan?: boolean`; resolution is workspace,
then profile, then project. The effective choice is captured in `task.plan.required`.
The form offers Plan approval: Project default / Always / Never. Project default
uses the selected profile's override, then the project. Empty workspaces never gate.

`POST /api/tasks` accepts `approve_plan?: boolean`, mirrored by
`treadle task create --approve-plan on|off`. For a task created from a task-spec,
resolution is the explicit request, then the spec's `approve-plan`, then its
profile's `approve_plan`, then `requests.approve_plan`. Both spec and profile
`inherit` defer to the next layer; with no override or setting, approval stays
off. See [Task-spec frontmatter](#task-spec-frontmatter).

The explicit request is persisted as `TaskRecord.approve_plan` (absent in old
state means no override). If auto-import already created an unstarted task,
`POST /api/tasks {spec_file, approve_plan: true}` or
`treadle task create --spec <path> --approve-plan on` updates that task and keeps
the override through subsequent refreshes and dispatch. The `off`/false choice
is also explicit. Tasks without a spec honor an explicit request; otherwise
they remain ungated. Manual tasks, workspaces, plan-transfer guests, reviewers
and merge resolvers retain their existing behavior.

For spec tasks, `plan.required` is resolved at creation through either POST or
auto-import using the spec's profile, and on every pre-dispatch metadata tick
using the current spec and project configuration. `GET /api/tasks/:id` exposes
the resolved value before dispatch. At first dispatch it is resolved again
using the effective profile (`dispatch --profile` overrides the spec's profile)
and current project configuration. **Approve and dispatch** through
`POST /api/tasks/:id/spec/approve` uses this same dispatch path. After first
dispatch the choice is fixed: redispatch, resume and wake do not re-resolve it
or reset a pending or approved plan. An undispatched task with
`plan.required: true` stays Draft, with no Plan pending status or needs-you entry.

`task.plan` persists `{required, state, planning_steps, input, notes, documents}`. State is `planning`,
`pending` or `approved`; `input` is the pending message or null. With approval
required, the worker adds steps, commits the plan document and runs
`treadle plan ready --doc <repo-relative path>`, repeating `--doc` for several
documents, then stops. The command waits for preceding step events to be read
and reports the daemon's refusal on failure. Outside a task, pass `--task <task>`.
Paths must resolve to files inside the task worktree and match HEAD, with no
staged changes. Absolute paths, traversal, missing files and escaping symlinks
are rejected. Without `--doc`, selection uses the branch's changed Markdown
files under `docs/` relative to its base, then the task's spec file when present.
Plans saved without documents use the same fallback when read; no state repair
is performed. State and show expose `plan.documents`; each report agent includes
the same `plan` object. A task with neither source has an empty document list.
Submitting requires pending steps. Phase becomes `plan_pending`, displayed as
Plan pending with accent ◐. Steps cannot start or complete before approval.
Spec tasks with `## Steps` already have pending steps and can submit before any
step starts; those without steps add them first. Their brief says to run
`plan ready` and stop, and `step start` returns 409 until
`POST /api/tasks/:id/plan/approve` approves the plan.

Pending workspace rows use ListChecks in place of the branch/agent mark and open
the Plan tab. Pending proposals do not add agent rows. Proposed steps retain
Rename and Remove while pending. No separate Approvals section or Merge entry
is created. Pending plans count in needs-you.

`treadle plan approve <task>` queues `Plan approved. Start step 1.` once;
repeated approval returns 409. `treadle plan send-back <task> --note <text>`
records the note in the brief, returns to planning, and queues feedback for
re-planning. Notes must be nonblank, at most 16 KiB each and 64 KiB total, with
no terminal control characters. Messages wait for a live idle agent, no dialog
and no compaction. They survive daemon restart and are removed after typing.
Hibernated agents wake before delivery; raw wake input is allowed to drain first.
Approval accepts `{profile?, revision?, leads?: [{peer, files, lead}]}`. An
omitted profile keeps the proposed runner; a different enabled profile transfers
pending steps to that runner in the same workspace. `GET /api/tasks/:id/plan`
includes `shared_files: [{peer, title, branch, files, lead}]`, computed from
declared owns/shares and open peer workspaces. Leads are workspace task ids;
omitted choices follow the workspace already in progress. Unknown peers, files
or leads return 400 before changing ownership. The selected branch owns those
files and other participants share them. Intersecting ownership globs expand
to retain the other known paths. Task records are saved and affected worktrees'
commit-guard policies and briefs refresh before approval. Phone approval uses
these defaults. Turning project approval off leaves pending plans unchanged.
Pending-step edits rewrite the brief before the approved worker resumes.
Approval records the count of completed work steps as `plan.planning_steps`.
Those planning steps remain in the report but do not trigger automatic review;
implementation work beyond that count is reviewed after its steps finish. This
also applies when the planner continues with the same profile or no profile is
supplied. A new runner starts with no completed planning steps of its own.
The center Plan review tab opens from a pending task row, report heading,
Review plan button or plan-ready notification. It renders a daemon snapshot's
documents as Markdown, with short filename capsule switches and the proposed
steps and owns/shares scope. Runs with picks an enabled profile; Shared files
appears only for overlaps and provides each peer's branch Lead picker. The header
edits the project setting “Plans in <project> need your approval”. Settings →
Workspaces shows the same switch as “Approve coding plans before work starts”,
with enabled profile overrides named below. Its fixed bottom bar offers Approve
and an inline Send back note. Approval closes the tab, including after a phone
or CLI approval. Every tab decision submits the snapshot revision;
the daemon compares steps, plan state, notes, settlement and document contents
under the task lifecycle lock and returns 409 for a changed proposal.
`plan.revision` and `plan.unavailable` are daemon fields computed on each read.
A changed snapshot offers Reload plan. Send-back, settlement or missing pending
steps remove the actions and show the daemon's reason. The mutation response
supplies the result immediately; polling also
updates tabs after decisions elsewhere. No app status derivation is added.
Review, hibernate-on-pass, settlement and merge retain their existing rules.

### Workspaces with several agents

A workspace is a worktree and its branch. The task that created it owns it
(`workspace: null`). More agents can join it, each as a task of its own with
`workspace` set to the owner's id:
- `POST /api/tasks/:id/agents` creates a task in the owner's module and
  dispatches it into the owner's worktree. `:id` may be the owner or any agent
  in the workspace. `title` defaults to the profile or agent name. If
  dispatch fails, the new task is removed.
- `dispatch` with `workspace` does the same for an existing task.
- Joining needs a dispatched, unsettled owner (otherwise 409). A task cannot
  join its own workspace (400).
- **Default/main worktree:** `POST /api/tasks/root/agents` and
  `treadle workspace add root …` join the main checkout with `workspace:"root"`,
  without creating a branch or worktree. Default is available without a
  running agent. A guest records the currently checked-out branch
  (or `HEAD` when detached), and runs in the main worktree. Referring to another
  guest of root resolves to Default as well. Blank-prompt guests are manual and
  bare; a supplied prompt keeps the automatic launch behavior.
- Default guests use `TASK-<id>.md`, `events-<id>.jsonl` and
  `snapshot-<id>.bin` under the main checkout's `.treadle/`; Default's
  events and snapshot remain separate. Treadle creates a root `task.json` marker
  if missing so guest CLI steps and hooks use their local file channel even
  before root starts. Root's own events file is not created or rewritten by
  adding a guest.
- Default guests appear under Default with their own tabs and can hibernate,
  wake, stop and close. Stop/close (`POST …/kill`) immediately releases
  that guest's terminal/snapshot view, retaining its record and native session
  for a later explicit dispatch. It does not stop root or other guests. They
  cannot be settled or unsettled (400); Default cannot be settled. Records and
  resumable sessions survive daemon restart just like other guests.
- Each agent keeps its own status, steps, session and terminal. Its brief is
  `.treadle/TASK-<id>.md` and it reports through `.treadle/events-<id>.jsonl`.
  The owner keeps `TASK.md`, `events.jsonl` and `task.json`.
- Settling the owner settles every agent in the workspace; settling a guest
  settles only that guest.
- A Smith guest reads its own brief file; the worktree's `.smith/config.toml`
  continues to hold the owner's brief.

### Declared paths in a shared workspace

A task stores `owns: string[]` and `shares: string[]`, both defaulting to empty
arrays. They round-trip through the task API, persisted task records and
`treadle status --json`. Repeat `--owns <glob>` and `--shares <glob>` on
`treadle task create`, `treadle workspace add` or `treadle dispatch --workspace`.
Quote globs to prevent shell expansion. Patterns are relative to the workspace;
`src/**` or `src/` covers a directory tree, `src/*.rs` matches direct children,
and `?`, character classes and `{one,two}` alternatives are supported. Absolute
paths and parent traversal are rejected with 400. A task without `owns` retains
its existing unrestricted editing, commit and diff behavior. Dispatch preserves
stored declarations when fields are omitted; explicit API arrays replace them,
including empty arrays to clear them.

For example, a manager can launch two coders sharing a workspace:

```sh
treadle task create "App work" --module app --owns 'app/**' --shares 'docs/contract.md'
treadle dispatch t81 --profile codex
treadle workspace add t81 --profile codex --owns 'src/**' --shares 'docs/contract.md' --prompt 'Implement the core changes and report your steps.'
```

Use the ids actually returned by creation. Each brief (`TASK.md` or
`TASK-<id>.md`) has a Paths section listing its own declarations and each other
unsettled agent's owned and shared paths. Joining refreshes existing agents'
Paths sections. The rules require agents to respect other agents' paths,
stage with `git add <paths>` rather than `-A` or `.`, and wait and retry when a
peer's half-finished edit breaks the build instead of fixing that peer's code.

A join through workspace add or dispatch is refused with **409** if its `owns`
overlaps an unsettled member's `owns`, including patterns covering files that
do not exist yet. The error names both tasks and both overlapping globs.
`--force` (API `force: true`) overrides this ownership conflict. Concurrent
joins are checked serially so neither can bypass the other's declaration.

Different owned files in one build unit produce a warning instead of a refusal.
A build unit is the nearest `Cargo.toml`, `package.json`, `go.mod` or
`pyproject.toml` above a glob's literal prefix. Rust `#[path = "…"]` includes
also put the included file in the importing build unit. Thus a file such as
`src/worktrees.rs` may belong to both the root crate and `app/`. Warnings name
both tasks and the build directory, for example: `t81 and t83 both build app;
a half-finished edit by one breaks the other's build`. Cross-unit warnings
also name the included files. The CLI prints warnings, the returned Task stores
them in `warnings`, and the per-agent event log records
`{"type":"warning","message":"…"}`.

### Commit guard

In a managed worktree with declared ownership, a pre-commit guard reads
`TREADLE_TASK` and rejects every staged path outside that task's `owns` plus
`shares` plus `.treadle/`. It names each rejected path and its owning agent(s),
or says nobody owns it. Both sides of a rename are checked. A commit without
`TREADLE_TASK`, or by an agent without `owns`, passes through unchanged.

The daemon enables Git's `extensions.worktreeConfig` and installs
`core.hooksPath` only for that worktree. The original pre-commit hook still
runs after a successful guard, and other existing hooks are forwarded. The
main checkout and other worktrees retain their hook configuration. Treadle's
internal Git calls that explicitly set `core.hooksPath=/dev/null` continue to
bypass hooks. No guard is installed in Default/the main checkout.

### Scoped diffs and reviews

For a task with `owns`, `treadle diff <id>` and its reviewer's diff include only
`owns` plus `shares`, for committed, staged, unstaged and untracked changes.
The same scope applies to retained diffs after worktree cleanup and to the
task's diff statistics. `treadle diff <id> --all` or
`GET /api/tasks/:id/diff?all=true` shows the entire worktree. Scoped and full
diffs have separate caches and ETags.

`FileConflict` is `{path: string, with: string | null, hunks: ConflictHunk[]}`.
`with: null` means main (the workspace's base branch); otherwise it is a peer
workspace identity, which clients display using the normal workspace naming
rule. `ConflictHunk` is `{line: number, end_line: number, patch: string}`:
inclusive line coordinates in the selected workspace's current file, and the
other side's zero-context unified hunk against the common ancestor. Blocks
are read-only. Binary, rename and delete conflicts may have no text hunks.
Main paths come from structured Git merge-tree output or unmerged index
entries while the merge record is in conflicts. Peer paths come from verified
conflicting workspace context, excluding ignored and clean overlaps; dirty
peer changes are included. Clients never parse resolve messages for paths.
Conflict data participates in the diff ETag, including peer changes and ignore
choices. Settled workspaces have no live conflicts. `all=true` includes conflict
details outside the task's owned paths; scoped responses follow the same path
scope as their file list. Older responses may omit `conflicts`.

The reviewer receives the target's scope, an exact command for its scoped diff,
and a list of other agents in the worktree. It must review only the target's
paths. The visual gate is decided from those paths: another agent's `app/`
changes do not require fixtures for a `src/`-only guest. Shared `app/` paths do
require the visual gate when they change.

### Staggered session discovery

When a new Codex or Smith guest joins a worktree with another Codex or Smith
session still pending discovery, dispatch returns a Task in `starting` with
`starting_reason: "waiting for t81's session"`. The same reason appears in
`last_lines`, CLI dispatch output and `treadle status`. The guest reserves a
worker slot when it is an automatic worker. Its process starts once the
previous session is discovered; queued guests launch serially so discovery can
distinguish their sessions.

Each guest waits at most two minutes, including its time behind other queued
guests. On timeout it starts with a warning in Task.warnings, the event log and
CLI status output. Stopping or settling a queued guest cancels its launch.
Restart clears the pending-start reason; no stale starting state survives.

The CLI mirrors shared workspaces as `treadle workspace add <workspace>
[--agent A | --profile P] [--title T] [--prompt P] [--owns <glob>]...
[--shares <glob>]... [--force]` and `treadle dispatch <task>
--workspace <workspace> [--owns <glob>]... [--shares <glob>]... [--force]`.

The workbench uses the same agent predicate for sidebar rows and agent tabs:
`has_terminal || status == "hibernated" || status == "starting"`. Unstarted
tasks have no agent rows. Earlier reviewers remain listed while
hibernated or woken for follow-up. A finished reviewer stays listed until
closed; its activity comes from `activity_status`, not from
the review's running state. Workspace/project activity aggregates include only
listed agents, plus tasks with phase `changes` even when their terminal is closed;
Progress includes every member; reports omit unstarted agent rows. Reviewers count as running
agents while their processes are active.

A task click in Specs or the sidebar selects its workspace and its own agent
tab. Clicking an owner switches back to the owner's tab. Specs highlights the
selected agent tab, including guests; a selected shell highlights no task.
Tasks without agent tabs retain their workspace selection.

The workbench's Shell/Claude/Codex/Smith add menu works on Default without
a running agent. Workspace creation belongs to the project row:
right-click for New workspace…, Reveal in Finder and Copy path, or use the
row's hover "+". The existing name-only form is anchored to that row. The
Projects header "+" is hidden until project opening is implemented.

### Workspace report

`GET /api/tasks/:id/report` describes the workspace that `:id` belongs to, for
the settled view (it works on live workspaces too):

```ts
type StatusTime = { working_ms: number; waiting_ms: number; idle_ms: number; stuck_ms: number; hibernated_ms: number };
type Usage = { input: number; output: number; cache_read: number; cache_write: number;
               turns: number; model: string | null };
type AgentReport = {
  task: string; title: string; agent: Agent | null;
  profile: string | null; approval: Approval; status: TaskStatus; phase: string;
  progress: Progress; steps: Step[]; sessions: string[];
  time: StatusTime;        // sampled every 5 s while live or hibernated
  peak_rss_mb: number; wakes: number;
  review_rounds: number;   // retained agent and human rounds, across resets
  notes: string[];         // short notes for unanswered Codex questions worked past
  usage: Usage | null;     // null for shells and Smith, or when the log is missing
};
type WorkspaceReport = {
  id: string; title: string; module: string; branch: string | null;
  module_scope?: ModuleScope;
  created_at: number; dispatched_at: number | null; settled_at: number | null;
  elapsed_ms: number;      // first dispatch to settle, or to now
  time: StatusTime;        // summed over agents: agent time, not wall time
  progress: Progress;      // summed over agents
  agents: AgentReport[];   // owner first
  review_rounds: number;   // sum of the agents' review rounds
  usage: Usage | null;     // summed over agents that have it
  diff: DiffStat; files: DiffFile[]; // worktree vs base, uncommitted included
  commits: {sha: string; subject: string; at: number}[]; // base..HEAD, newest first
  merged: boolean;         // has task commits AND tip is in the main checkout's HEAD
  cleanup?: string;        // cleanup outcome, including kept: dirty worktree
};
```

After a Codex turn completes, an unanswered async question is pending only if
no work tool call followed it in that turn. Commands, edits and step updates
count as continued work; messages, reasoning, tool outputs and wait/input calls
do not. A worked-past question becomes an `AgentReport.notes` entry such as
`Asked earlier: … (continued without an answer)`, compacted to 240 characters
of question text. Notes survive later turns in the same session and are read
from the session log, including for settled tasks; a missing or not-yet-caught-up
log yields an empty list. Older report payloads may omit `notes`. A worked-past
question still unanswered when its worker stops with work left becomes that
worker's Needs you prompt (see the stopped-worker rule under display phase).

`GET /api/tasks/:id/events?since=<ms>` reads the workspace owner's retained
records and its members. A guest id resolves to its owner. A missing task is
404; a missing, negative or nonnumeric cutoff is 400. Times are Unix
milliseconds. This read does not acknowledge attention.

```ts
type TaskEvents = {
  task: string; since: number;
  events: {
    at: number; task: string;
    kind: "step" | "commit" | "diff" | "check" | "review" | "merge" | "need" | "tell";
    title: string; detail: string;
    target: {kind: string; task: string; step?: string; sha?: string; requested_at?: number; log?: string};
  }[];
  needs: RemoteNeed[];
  tells: {task: string; at: number; text: string}[];
};
```

Events have `at > since`, oldest first with deterministic ordering for equal
times. Completed steps use the additive `Step.completed_at`, recorded by both
HTTP and file-channel step updates. Repeated completion retains its timestamp;
reopening clears it. Older records without a timestamp are omitted.
Completed review rounds supply their verdict and summary's first line;
check entries supply their actual result and command. Retained check history
is scoped by its existing per-task log identity and deduplicated against the
current check. The retained merge
supplies its state and error or reason. Additive `TaskRecord.merge_updated_at`
and `merge_message_times` timestamp changes to the retained merge and its
existing messages; no separate event journal is created. Branch commits and the report diff
come from Git while the worktree exists, or `report_git` after cleanup. The
diff row uses the newest branch commit's timestamp. Records without a known
time do not receive an inferred timestamp.

Current needs and each agent's last verified human/lead instruction are context
beside the event list, including when they predate the cutoff. Need timestamps
and options reuse the existing need catalog. Tell text is exact; failed or
unverified submissions and messages from peer agents are excluded. The tell
reader currently uses the daemon's retained recent-message history (up to 32
messages per agent), which is not preserved across a daemon restart.
Needs and tells newer than the cutoff also appear as chronological events.
Question options use the existing adapter catalog and submission keys. The
answer route rechecks the need and option under the task lifecycle lock before
writing any input; stale controls return 409.

While the worktree exists, Git facts are read live. Settlement stores
`report_git` on the owner record in `.treadle/state.json` before removing any
worktree or branch. This optional field defaults to absent for older tasks:

```ts
type ReportGit = {
  diff: DiffStat;
  files: DiffFile[];       // paths and per-file insertion/deletion counts
  commits: {sha: string; subject: string; at: number}[]; // newest first, milliseconds
  tip_sha: string;
  merged: boolean;
};
```

When the worktree is gone, the report uses these saved facts, preserving the
existing diff/files/commits/merged JSON fields even after branch deletion.
Saved facts and the settled diff cache use the same recorded integrated base;
the retained patch is reconstructed between `base_sha` and the saved `tip_sha`.
The record also stores optional `cleanup`, returned on both Task and report.
The recorded `worktree` path and branch name remain available for restoration.

Usage comes from each agent's own session log, and only its counters are read:
- Claude: `~/.claude/projects/*/<session>.jsonl`, summing each message once.
- Codex: the last running total in `~/.codex/sessions/**/rollout-*-<session>.jsonl`.
  Codex counts cached tokens inside its input, so `input` here excludes them.

The CLI prints it as JSON with `treadle workspace report <workspace>`.

Task detail (`GET /api/tasks/:id`, `treadle show --json`) and workspace reports
include daemon-computed module scope when the task resolves to a module:

```ts
type ModuleScope = {
  module: string;          // nearest module in the task's spec parent chain
  summary: string;         // e.g. Modules: core-review (8 files) · core-board (2 files, outside)
  tooltip: string;         // full file paths grouped by module
  modules: { module: string; outside: boolean; files: string[] }[];
};
```

`treadle show` renders `summary` verbatim. Surfaces render the daemon's summary
and tooltip without deriving ownership or status. Module scope covers the
task's changed files against its recorded base, including uncommitted and
untracked files; owned/shared task declarations restrict shared-workspace diffs.
Renames count both the removed and added paths. Reports retain file ownership
after worktree removal using their saved file list.

Code-directory module specs own their directory except nested module
directories. Their `Owned files` declarations also assign files outside that
directory. Specs in `docs/modules/` declare repository-relative `paths:` globs
in frontmatter (inline or block lists); their document belongs to the module,
but their containing documentation directory does not. More specific paths
win. Otherwise a file belongs to its nearest directory module; files without
any directory ancestor are reported as `unowned`. The task's module and its
descendants are inside scope; all other owners are marked `outside`.

The reviewer brief lists the task module and every outside file with its
owning module. Each needs a separate numbered `Blocking:` or `Non-blocking:`
finding with the exact repository-relative file path. Cross-module edits are
blocking unless the stored task prompt's `Scope` section names the file or
path, or a recorded lead allowance permits it. Added steps naming the file
also provide an allowance. A purely mechanical follow-on, such as updating a
call site after a signature change, may be non-blocking without an allowance;
its finding must say `mechanical` and explain the reason. Authorized files
still need findings. Both the CLI and daemon reject a pass missing a file's
ruling, repeating its ruling, including a blocking ruling, or treating an
unauthorized edit as non-blocking without the mechanical explanation.

The `tell` and `send` CLIs send the caller's task identity as `sender`.
When `TREADLE_TASK` names a worker, another task is refused by the CLI and
daemon: `Only the lead or the user can message other agents. Write your question
in your own terminal.` Own shell tabs remain available. Worker coordination
uses commits and questions to the lead in the worker's terminal; the daemon
tells the lead when such a question waits (see Lead routing). Root, app and
iPhone messages remain available. Direct human API
messages omit it and act as root. Verified delivered, steered or queued tells
from root or the target's workspace owner are retained under
`.treadle/reviews/module-allowances-<task>.jsonl`, including sender, message and
time. Failed, held and unverified delivery cannot grant an allowance. Peer
messages cannot grant one. Reviewers read the retained message to confirm it
actually permits the named edit. Allowances survive daemon restart. Worker
guidance in `help agent` and task briefs requires staying within the module and
Scope, and stopping to ask the lead before editing other paths.

`POST /api/tasks/:id/shells` spawns the user's login shell (`$SHELL -l`, falling
back to `/bin/zsh -l`) in the task's worktree, or the main worktree for `root`.
It gets the same scrubbed environment as agents, so `treadle step` works inside
it, and starts at the persisted viewer size in `.treadle/term-size`. It gets no
kickoff text. A task that has never been dispatched has no worktree and returns
409; `root` always supports shells, even before its agent is dispatched.

`DELETE /api/shells/:sid` kills the shell and waits for its exit. A shell that
exits on its own is freed after a one-second grace period, disappearing from
both `State`'s live `shells` list and `/api/terminals`. During that grace period,
its final screen and `exited` status can still be read. Shells, like agents,
end when the daemon stops. Shell output never counts toward the owning task's
status or activity.

`POST /api/tasks/:id/kill` marks the run stopped and detaches its terminal before
replying. Cleanup runs in the background: gracefully interrupt a non-shell
agent, then kill its PTY if needed and wait for exit. Shell agents are killed
without typing interrupt keys. This also closes hibernated agents with no live PTY: it clears
the persisted `running` and `hibernated` flags and releases the terminal and
snapshot view. The returned task has `has_terminal:false` and
`activity_status:"exited"`; its status is `done` if its nonempty step list is
complete, otherwise `exited`. A previously dispatched run can be stopped again
without effect. Root follows the same rule, with its session in `root.json`.
A persisted internal stop marker prevents a closed Default agent from being
restored when the server restarts. Explicit dispatch clears it.
The background cleanup owns the task's lifecycle lock until exit is recorded.
Wake/dispatch and additions referring to that same id wait for cleanup;
a wake then retains the normal 409 for a stopped, non-hibernated run. Exit
notifications cannot re-list or replace the intentional stop status with an
exit failure. Shutdown waits for outstanding cleanup tasks too.

Stopping keeps the task, manual flag, session id, steps, worktree, branch and
review/usage history. It does not settle the workspace, stop other agents or
kill extra shells. Closing an owner therefore leaves its workspace available
for adding another agent. Stop does not archive sessions or kill/restart the
shared Codex app-server. Unlike hibernation, a stopped run no longer auto-wakes
or reappears as hibernated after restart; explicit dispatch resumes its saved
conversation unless `fresh:true` is requested.

In the workbench, every agent tab has a close control, matching shell-tab size,
position and hover/active visibility. Both that control and Cmd+W stop the
agent through this endpoint. Confirm only for starting, working, waiting or
stuck activity; idle, hibernated and exited agents close immediately. This is
independent of `manual`, root identity or reviewer status. Escape cancels the
tab-anchored Stop/Cancel confirmation. `manual` remains solely launch provenance
and still controls kickoff/instruction injection. The app removes the agent's
tab and sidebar row immediately, selecting a neighbouring tab; failure restores
the latest known agent view and shows the ordinary task-command error. State
polls cannot resurrect a pending stop, and a later explicit dispatch can appear
normally. Closed agents leave both the tabs and sidebar's listed-agent set;
there is no client-only hidden-agent / Show agent terminal state.

The workbench's Default metadata is `<branch> · project folder`; its empty
center offers a new isolated workspace or bare agents in the main checkout.
Other empty workspaces offer the same agent/shell actions as the add menu.
Explicit Default dispatch starts without a brief or kickoff. Settings retains
`hibernate_root` and preserves ignored legacy keys during unrelated edits.

`POST /api/tasks/:id/settle` stores the task's `settled` flag (default `false`).
Before settling, the daemon checks `git status --porcelain` in its worktree,
including staged, unstaged and untracked files. If changes remain and `force`
is not true (the default), it returns **409** with
`{error: string, code: "uncommitted_changes", uncommitted: number}` and changes
no task flags or processes.
The count is changed files; a rename counts once. Clients can confirm the warning
and repeat with `force:true`. Unsettle skips the check. A git-status failure
returns an error and leaves the workspace running.
Settlement moves the task's recorded spec into `.treadle/tasks/settled/`.
It also archives the current review in `review_history` before its durable
checkpoint and workspace cleanup, including summary, criteria and screenshot
paths. Repeating settle does not duplicate that round. The full task and
`treadle show` retain the last verdict, and the report lists each round once.
Captured round files in the main project's `.treadle/reviews/<task>/round-*`
remain available after worktree removal. Aliased paths to the same screenshot
must never copy a file onto itself.
For a spec in `.treadle/tasks/`, its same-name asset folder moves with it.
The owner also archives its guests' recorded specs; settling a guest affects
only that guest. Existing archive files or folders reserve the whole name:
`foo.md` and `foo/` become `foo-2.md` and `foo-2/`, then `foo-3`, and so on.
No directory is inferred when the spec file is missing. Unrelated files stay
in place. Linked paths and overwrites are refused. A failed move or archive-record
save rolls back the moves. `state.json` retains each task's `spec_archive` source/destination
pairs for undo across restarts; `spec_file` keeps the original path. Repeating
settle does not move an already archived spec again. Tasks without a spec
retain the existing settlement behavior.
Settling gracefully stops the task's agent, as `kill` does, kills all its shells,
and waits for every process to exit. It saves the report's Git facts durably
before cleanup. A failed save prevents removal. `settle_cleanup` in
`.treadle/config.json` controls cleanup:

- `"worktree"` (default): remove the worktree only when every tracked file is
  clean and no non-ignored untracked files remain. Ignored build output goes
  with it. This safety check includes `.treadle/` if it is not Git-ignored.
- `"keep"`: retain both the worktree and its branch.

A dirty worktree is never removed, even with `force:true`. `cleanup` on the
settle response and report explains retention, for example `kept: dirty
worktree`. Cleanup also protects the main checkout, other registered nested
worktrees and any workspace still in use. Git removes worktrees without force.
After worktree removal, a branch with at least one task commit whose tip is
contained in the main checkout's HEAD is deleted with `git branch -d`.
Zero-commit tasks (`tip_sha == base_sha`) are not merged and retain their branch.
Unmerged branches are kept and reported as `not merged`.
The main checkout's branch is never deleted.
A settled task's status is `done` if all its steps are done (including a task
with no steps), otherwise `exited`.

Unsettling restores a removed worktree at its recorded path from its branch.
If the merged branch was deleted, it recreates that branch from the stored
`report_git.tip_sha` first. Restoration errors leave the task settled.
It also restores the spec and assets to their recorded original paths before
clearing the flag. A recreated file or folder blocks undo without overwriting
it or moving any other task's spec. The cleanup outcome includes each moved
source and destination for settle and undo, and the CLI prints those moves.
Unsettle starts no agent; dispatch again when ready.
Settling `root` is a 400 error; `State.root.settled` is always `false`.
Clients group workspaces as settled only when this explicit flag is true;
completing all steps does not settle them. Unsettle moves them back to the active
list immediately. Settling does not commit or merge files.
The CLI mirrors this as `treadle settle <task> [--undo] [--force]`. A dirty
worktree exits non-zero with `<task> has N uncommitted files; commit them or run
treadle settle <task> --force`.

`treadle prune [--dry-run]` calls `POST /api/prune` with `{dry_run: boolean}`
(false by default). It handles only settled owners, rechecking under their
lifecycle locks, and uses the same snapshot, cleanliness, configuration and
branch-deletion rules as settle. Guests are covered by their owner. Active
tasks, including active guests or tasks sharing the branch/path, are untouched.
Tasks save their report facts before cleanup. If their worktree is already
missing, cleanup uses those stored facts. Without saved facts or a verified
worktree, cleanup is skipped.

```ts
type PruneReport = {
  dry_run: boolean;
  tasks: {task: string; worktree: string | null; branch: string | null;
          remove_worktree: boolean; remove_branch: boolean;
          bytes: number; reason: string}[];
};
```

In a dry run, flags describe proposed removals. No records, refs or worktrees
are changed. Otherwise flags describe successful removals; per-task failures
are kept with a reason and other candidates continue. The CLI prints paths,
branch names, reasons and a summary in bytes/GiB. Space is an estimate from
file lengths, including ignored output but excluding shared Git storage;
symlinks are not followed. A repeated prune is safe.

### Worktree size

`/api/state` reports each unsettled owner's `worktree_bytes` and the project's
`disk_free_bytes`; `GET /api/tasks/:id` carries the same cached
`worktree_bytes`. The size uses prune's estimate: file lengths under the
worktree, including ignored build output, without following symlinks. A file
removed during the walk counts as zero. Seeded build directories share blocks
with the main checkout until they are rebuilt, so the figure is an upper bound
on what settling frees, and clients present it as "about".

The daemon walks a worktree once its dispatch setup has finished (at once when
there is no setup), again after its merge lands, and then at most every 10
minutes while one of its agents, the owner or a guest, has worked since the
last walk. Each state read only decides what is due and reads an in-memory
cache. One thread per project walks one worktree at a time, so measuring never
blocks a request. Sizes are not written to `state.json`; a restarted daemon
measures each owner again. Settling clears the value and unsettling measures
again. Guests, root and settled tasks report `null`.

`disk_free_bytes` is the space available to unprivileged writers
(`statvfs` `f_bavail × f_frsize`) on the volume that holds the project's
worktree folder (`worktree_dir`, or its nearest existing parent). The same
thread reads it at most once a minute; it is `null` until the first read.

### Lead routing

The lead is whoever dispatched the task. `treadle dispatch` sends the caller's
`TREADLE_TASK` as `sender`. The daemon records it as `lead` at the task's first
dispatch, unless it names the task itself, and keeps it on redispatch and
queued launches. App, iPhone and direct API dispatches send no sender and
record no lead. `treadle show` prints `Lead: <lead>`, and the task view carries
`lead`.

Every two seconds the monitor reuses its needs pass to route questions. A task
with a lead may wait on a question, an option menu or a plain reply: its own
need is `reply`, and no approval, update or trust prompt is on its screen.
Then the lead gets one tell through the normal delivery path. A busy lead
reads it after its current tool call:

`<tN> (<title>) needs an answer: "<question>". Reply with treadle send <tN> "<answer>" (or --key for a menu), or leave it for the user.`

The question is the recognised prompt or menu text, flattened to one line and
clipped to 300 characters. Command approvals, agent update prompts and trust
prompts are never routed. The human still sees every need at once; the tell
is extra.

The task stores the routed need's `attention_id` with the lead, time and
outcome (`told`, `unverified`, `skipped` or `failed`), so later passes and
daemon restarts send nothing more for that need. An `unverified` tell was
typed without a receipt; it isn't repeated and isn't shown as asked. A new need identity counts as a new
question. If the lead is hibernated, exited, settled or itself needs you, the
need is `skipped`, and the board alone shows it. It isn't routed later. A
lead that is starting is decided on a later pass. A `failed` delivery typed
nothing and retries after 30 seconds. While a `told` need is still the task's
current need, the waiting detail ends in `· asked <lead> <age> ago`, with age
in minutes (`<1m`, `5m`, `2h`). It appears in the board, `treadle show` and
the iPhone. The suffix is added after the need is built, so it never changes
the need identity. Only `root` may `treadle send` to another task, so a
non-root lead can read the question but not answer it.

Review findings for a task whose terminal is a plain shell go to its lead.
The message names the task and asks the lead to use `--task <tN>` with step
commands. Delivery waits until the lead is free, through the usual fix rounds
and delivery retries. The shell task's `changes` or `fixing` detail says
`the findings went to <lead>` or `are waiting for <lead>`. With no lead, or
when automatic fixes are off or used up, the task stays Needs you:
`Review findings need a person: <tN> has no agent`.

### Agent error recovery

Claude Code and Codex error endings are detected from the final terminal output
block and current-run program error/auth signals. Working hooks and busy screens
prevent an automatic follow-up while the CLI is still working. Earlier transcript
errors, ordinary agent output and CLI-internal retry notices do not start recovery.
Error patterns belong to the adapter definitions; other adapters are unchanged.

| Error kind | Recovery |
| --- | --- |
| Busy: model capacity, overload, rate limits, 429/5xx, disconnected Codex streams | Wait, then follow up. |
| Network: connection reset, timeout, offline | Use the same waits. |
| Usage limit | Wait until the stated reset plus one minute; without a recognized reset, use the busy waits. Local clocks, weekly reset days, dated messages and fixed UTC/GMT offsets are supported. Named zones matching the machine's `TZ` or `/etc/localtime` zone use local time; other named zones fall back to busy waits. |
| Crash | An unexpected nonzero process exit with unfinished steps resumes the saved conversation before following up. A deliberate stop is excluded. A missing saved conversation needs the person. |
| Not retryable: expired login, invalid model, billing or denied profile permission | Needs you immediately. |
| Unknown error | One retry after the first wait, then Needs you if another unknown error ends the turn. |

`recovery.agent_error_wait_s` defaults to `[60, 120, 300, 600, 900]` seconds;
the last delay repeats. `recovery.agent_error_retries` defaults to 12 tries,
accepts `null` for no limit, and accepts `0` to disable automatic follow-ups.
Each follow-up, including one after a usage reset or crash resume, consumes one
try. A reset deadline stays fixed while waiting. Brief working states between
automatic attempts retain the count; a successful turn clears it.

The follow-up says `The last turn ended with an error (<short reason>). Continue
where you left off.` It uses the normal tell path with an idle composer and
never overwrites a draft. A failed or uncertain delivery leaves an Agent error
need with its reason in the Report; it is never blindly pasted again.

Pending retries cancel when the agent starts working, someone types in its
terminal or tells it something, or the task is stopped, hibernated or settled.
Input cancellation suppresses the old ending until the person starts a new turn
or the terminal no longer shows that error. Lifecycle locks serialize crash
resume and delivery with other task actions; a busy lock does not consume a try.

The `retrying` presentation keeps the waiting glyph with `Model busy`, `Usage
limit` or `Retrying after error` as its entire tooltip. Busy and other retries
make no Needs you request. A usage limit can last hours, so it carries a blocked
need, `Usage limit: Treadle continues it at <local time>` (or `when the limit
resets` without a recognized reset), and still continues on its own at the reset.
Exhausted retries and non-retryable errors use `agent_error`, the waiting mark,
and the tooltip `Agent error`, with a Needs you request. Both keys describe the
agent's own state and leave merge state separate. The error line, next try time
and count appear in that agent's Report notes; row tooltips omit those details.

### Checked merge queue

Merging is authorized by an explicit `treadle merge` command, the app's Merge
action, or the user's opt-in `merge.auto` setting. Merge actions land and settle
without confirmation; keeping the workspace is a secondary choice. Completed steps and
passed reviews alone do not authorize landing or settlement.
`merge.auto` defaults to `off`; `land` automatically queues finished work as
`merge --when-ready --keep`, and `land_and_settle` also authorizes settlement. It is
set globally and may be overridden per project, including an explicit `off`.
Readiness counts the owner and its guests, including a host with no own steps.
Refusals, holds and failed checks stop that automatic item persistently, notify
once per attempt, and leave its reason available for an explicit Retry. A
failed automatic check does not start a repair agent. Turning auto-merge off
does not revoke an already queued authorization; cancel that item explicitly.
`treadle merge <task> [--keep]` queues its workspace
owner; guest ids address that same branch. `treadle merge a b c` and later calls
join one persisted daemon queue. Ready items form a merge train with up to
`checks.max_parallel` checks running together, through the machine-wide check
slot pool with merge-queue priority. The head checks the current base plus its
own work. Each following item checks a speculative tree containing the base,
then every item ahead in landing order, then itself. Speculative checks run in
queue-owned detached worktrees at `.treadle/merges/train-<slot>`, never in a task
worktree or the main checkout. As the head advances, the train fills the freed
slots. Merge settles the workspace after landing unless `--keep` is passed.

A kept workspace may merge again. An explicit merge command, `--when-ready`
or the app's Merge action starts a fresh round when its branch has task commits
that are not ancestors of the base. Treadle's own base-integration merges alone
do not start a round: the integration message, second-parent ancestry and plain
merge tree must all match. Each new round resets the active merge state and
retains the previous landing in the merge record's optional `history` array,
oldest first. Each entry contains `commit`, `at`, `log` and `attempt`; these
fields describe the completed round. The active record's `commit` and `at`
describe only its current round, and its `attempt` counter continues across
rounds. Older records without `history` read as an empty history.

With no new task commits, both merge endpoints return the existing HTTP 409
error response with `Nothing new to merge; <name> merged at <sha>`, using the
workspace's display name and its last recorded landing commit. Neither request
queues a merge; any leftover queue authorization is cleared and persisted.
The CLI prints this error and the app shows it through its existing error path.

Readiness and the final landing pin check exclude a member whose reviewed head
is already an ancestor of the base and whose own work has no unlanded commits.
This includes hand-landed work and old stale or changes-requested reviews.
Commit attribution follows `Treadle-Task` trailers; unattributed task commits
belong to the workspace owner. New commits by that same member still require
the usual current review. Landed peers display the existing `merged` status;
review rounds and pins are not rewritten by this merge decision.

Landing remains ordered and serial. After the preceding item lands, Treadle
integrates the current base into the next task's own branch as usual. A passed,
reusable speculative check proves that landing only when its tested tree is
exactly the resulting tree and it covers every currently applicable command.
Matching items land back to back without another check; a different tree checks
again normally. Speculative results stay private to the train until validated
at the item's turn. Main receives one `Merge <task>: <title>` commit per task,
with the task's own `Merge <base> into <branch> (treadle)` integration commits;
no speculative prefix commits enter main or task branches.

A failed check, conflict, hold or cancellation breaks the train at that item.
Every following speculative result is discarded, running follower checks are
cancelled and their slots released, and the remaining items check again without
the stopped item. Failed and held items keep the repair/hold behavior below
and have no queue number. An item that conflicts with its speculative prefix
leaves the train without touching its task branch or spending a resolution
round. It waits for its normal turn, where it gets its own resolution round
against the actual landed base.

Each speculative check appears in the item's workspace Check tab, running in
its train slot's worktree. The single daemon workspace status includes the
items still ahead, for example `Checking with #1 ahead · cargo test --offline
(1 of 2) · 0m`. The Merge tab, sidebar and report show that same status.

Ordinary requests refuse before changing the board or branches, listing open
steps, working/starting/waiting/stuck or compacting workspace agents, missing
current work review when enabled, uncommitted task files, tracked changes in
the base checkout, and a detached base checkout. Worktree identity and branch
are verified. `--when-ready` authorizes the hand-off early: the item waits until
all workspace steps are done, agents are quiet and reviews are passed or off.
Ready items land in the order the queue first observes them ready; items still
working, waiting for review or held follow in their original queue order.
Readiness order is persisted in `merge.ready_at`. Retrying a held item or
requeuing an existing item preserves its place. The queue uses the same
readiness blockers as landing, including every workspace member and reviewer.
If an agent becomes busy between the pre-check and landing, `Merge blocked:`
returns the item to waiting, including after a completed repair.

A workspace with no work steps across its members and no commits ahead of its
base waits with `No work yet`. Exited workers alone do not make an unplanned
workspace ready. Queue polling makes no merge attempts or log files for it.
An attempt with finished steps but nothing left to land stops once with the
same reason, without re-enqueueing. A new explicit request can retry it.

The stages are refusal/preflight, base integration, applicable checks, landing,
and optional settlement. The CLI prints each performed stage. Treadle merges
the current base into the task's own worktree, using
`Merge <base> into <branch> (treadle)`, before review and at its queue turn.
Main moving alone never sends a message to agents. A clean merge needs no
worker. The main checkout never hosts conflict resolution.

A conflict is aborted in the task worktree. The task gets a `kind: "merge"`
step named `Resolve merge with <base>`, with the conflict paths in its note.
A check that fails twice follows the broken-main policy below before adding a
merge-kind `Fix checks` step, with the failing command and bounded output tail.
Both repair variants store two texts: `resolve_message` contains
only the title, step/task ids, note and instructions to merge, preserve both
sides, run `treadle check`, commit and finish the owner's step. `resolve_brief`
adds the full task prompt, task-spec path and step summaries. In a shared
workspace, repair delivery tries resumable implementing guests in order of
their latest work-step progress, before falling back to the host's agent.
Reviewers, repair-only guests, settled or stopped agents, and guests with only
pending steps are excluded. The chosen agent receives the short message;
a hibernated agent wakes first, including paused agents and closed agents with
a saved session. The repair step stays on the host and the message includes
`treadle step done <n> --task <host>`. A single-agent workspace still uses its
host. Only when no existing agent can resume does Treadle start one fresh guest,
using the host's profile and the full brief as its prompt. A resumed fallback
guest receives the short message. Older records without `resolve_message`
reconstruct it from the repair step. Resolver guests report the owner's step.
Failed message delivery enters the retry path below. Once the message is sent,
no step response within `merge.resolve_timeout` (600 seconds) holds the item for
the manager rather than starting a replacement round. A failed fallback is not
replaced by another guest.

#### Broken main checks

With `recovery.check_main_on_failure` (default `true`), a failed merge or
preparation check first runs the same failing command on the base branch's
current commit alone, in a temporary detached worktree. It uses the normal
check runner, timeout, failed-command retry and machine-wide check slots.
Results, including passes, are cached by main commit and exact command in
`.treadle/merges/main/<commit>/<command-hash>.json`; the adjacent `.log` retains
the output. Concurrent failures share the same run, and cached results survive
daemon restarts. The temporary worktree is removed after the run.

If main also fails, the task gets no `Fix checks` step or automatic merge hold.
It leaves the queue, held, with the tooltip `Main is failing checks`; its
record keeps the main commit, command and log. Preparation alone does not
authorize a merge. The manager receives one notification per task and failing
main commit, naming the command and its log path. The Merge tab changes only
the existing capsule icon to the existing red TriangleAlert, with that same
short tooltip, and activating it is Retry. It adds no rows or explanatory text;
Cancel remains in the row menu.

Nothing resumes the task by itself, even when main advances, and the same tree
under the same check runs no checks again. An explicit `treadle merge <task>`
or Retry re-queues it and drops the cached failing results for that main
commit, so the retry runs main's check again: the task lands once main passes
and stops again if main still fails. A task whose merged tree passes can still
land while main is broken, allowing a fix to main through the queue. If main
passes the failed command, normal task repair or automatic hold behavior
applies. Setting `recovery.check_main_on_failure` to `false` skips this
diagnosis and restores that behavior.

#### Undelivered daemon messages

Fresh automatic agent launches verify their kickoff, including worker and reviewer
launches and kickoffs supplied as command-line arguments. A current work report,
visible busy indicator or an empty live composer confirms that the turn started.
Typed kickoffs use bracketed paste when enabled, keeping the submit carriage
return outside the prompt even if the agent reads both writes together.

If a settled composer still holds the kickoff, Treadle sends Enter and checks
again. It never retypes the kickoff or submits a different draft. A blocking
dialog waits for the person. An unconfirmed kickoff uses the delivery retry
budget and delay below, and exhaustion shows `Message not delivered`, including
on the target workspace when its reviewer could not start. Confirmation after
manual submission clears that mark; replacing the run cancels its kickoff retry.
Manual sessions and bare resumes receive no kickoff check.

Treadle retries its own messages only after a `Failed` delivery receipt. This
includes merge repair instructions, review findings, collision notices, workspace
handoffs, restart continuation, check results and manager notifications.
`Delivered`, `Steered`, `Queued` and `Held` count as sent; an `Unverified` receipt
is not retried because the message may already have been submitted. A lead's or
user's explicit `treadle tell` still reports failure to its caller without
scheduling retries.

Each failed message gets up to `recovery.delivery_retries` additional attempts
(default 3). An attempt runs when the agent next becomes idle with an empty
composer, or after `recovery.delivery_retry_after_s` seconds since the last
failure (default 60), whichever comes first. Normal delivery guards still protect
drafts and blocking prompts. The message, reason and retry budget survive daemon
restarts. While retrying, the task keeps its normal mark and its tooltip is
`Retrying message`, without counts.

When the budget runs out, a workspace task becomes Needs you with the existing
amber attention mark and the tooltip `Message not delivered`. Report shows the
failure reason and the full message. Treadle notifies the manager once through `notify`;
a daemon notice to Default is dropped if Default has no running agent. With a
running agent, Default notices use the same bounded retry path, then drop quietly
when the budget runs out, without a need, status change or further notification.
Existing exhausted Default notices do not affect its presentation. Merge results
remain on the board and in each workspace's Report. Setting
`recovery.delivery_retries` to 0 skips retries: workspace tasks ask for help
immediately after the initial failure, while Default notices are dropped.

A delivery failure never ties a hold to an instruction the agent did not
receive. Pending message retries skip the resolver response timeout. A successful
retry restarts that timeout and returns the repair to its normal flow; finishing
the received repair step releases its hold through `release_finished_repairs`.
An exhausted delivery hold waits on a person, with no `held_for_step`.

A stopped item without `--when-ready` leaves the queue; a later merge command
can queue it again after repair. A when-ready item stays visible but steps
aside. Overlapping branches wait only for a preceding item that is ready or
landing: integrating, checking, or running a resolver on its turn at the head.
A guard still working or waiting for review cannot hold up ready work; it
integrates the current base when its own turn comes. Paths are computed with
`git diff --name-only` against the base; the initial changed paths stay protected
through renames/deletions, together with the branch's current changed paths and
tracked/untracked worktree edits made during resolution. Treadle metadata is excluded.
Guards require a queued merge record. Cancelling an item, or removing it from
the queue, releases its guard even when `resolve_step` remains recorded.
Overlap holds gate landing only. Automatic and manual review preparation do
not consult overlap holds or refuse a task merely because its merge is held.
Preparation merges the committed base, so tracked edits in the base checkout
(`Default has uncommitted changes: …`) wait for landing and never block review.

Completing X's merge step clears a hold tied to that received repair round, such
as waiting for resolution, without requeueing. The item returns
to waiting for its current work review. A hold for a later failed landing after
an already completed repair remains held for intervention. Completion checks
the committed tree, then makes X eligible in the persisted readiness order.
Treadle folds in any
non-overlapping base movement itself. An already-passed work review survives
repairs. A work review that has not run for the current work step count starts
automatically once nothing blocks it, whoever closed the last step and whatever
merge steps came between. A merge step never starts another round for a review
already at the current work step count. Preparation considers all workspace
members, including guests whose owner has review off. A blocked review exposes
`review_blocked` and notifies the manager once with the reason, again only if
the reason changes. An open resolve step is ongoing work, not a review block.
Busy or compacting workers and a full worker pool are normal waits. Automatic
reviews skip them quietly before preparation, without a blocked phase or manager
notification, then retry once the workspace is quiet and a slot is available.
A manual review request that cannot prepare returns 409 with the reason.

Each repair records the main commit in `resolve_bases`. If main has moved and
the next landing conflicts, X automatically gets another merge step and the
short repair message. A conflict on a main commit already used for repair holds
with `Conflicts again on the same main`; a fourth round holds with
`3 merge rounds used`. The limit is three rounds per task between explicit
manager retries. Merge-only repairs preserve the current work review.
A failed post-repair check or another landing error still holds the item.
Readiness waits do not consume a round or hold the item. Held items do not block
ready overlapping work. `held:true`,
`stage:"held"` and the error explain the stop in the task's merge record and
`merge --status`; holds persist across daemon restarts. The manager is notified
once when an item becomes held, or when it lands. After intervention, an explicit
merge command clears the hold and preserves its queue place. Other work can
continue while the manager investigates.

Landing re-checks every passed review pin against the exact head it is about
to land, with the review pin rules. Treadle's own base integration keeps the
pass. A task commit after the pass stops landing with the blocker
`review is for <pin short sha>; branch is at <head short sha>`, and the queued
item waits for a new round instead of the metadata tick.

At landing, a branch containing the base has exactly the tree that will land.
A pass for that tree and each applicable command skips the check stage. A moved
base changes the integrated tree and requires fresh proof. If the base moves
while checking or immediately before landing, integration and checking redo
once; a second movement stops the item. Landing uses `--no-ff` with
`Merge <task id>: <title>`, retaining the merge commit and Unix-millisecond time.
The checked-out base is updated through its checkout; an unchecked-out base is
updated with a compare-and-swap ref update. Failed landing commits abort their
pending checkout merge. Workspace reports retain `merged` through settlement.

`treadle merge --status` lists the queue with one short reason. The first
applicable reason wins across workspace members, in this order:

| Blocker | Phrase |
| --- | --- |
| Working, starting or compacting agent | Still working |
| Waiting or stuck agent | Needs you |
| Open steps with a quiet, idle or hibernated agent | Steps not finished |
| Review running | In review |
| Review asking for changes | Changes requested |
| Finished work awaiting its current review | Waiting for review |
| Checks running | Running checks |
| Ready and queued, with a stored preflight blocker | Waiting |
| Ready and queued | Queued #n |

Only a blocking guest is named (`t119 still working`); the owner's phrase
has no id. Held items use `Needs you`. Other preflight failures use
`Waiting`. `n` is the one-based position in the landing order,
also returned as `position` on each `GET /api/merges` item and as
`merge.position`. Not-ready items retain their short wait reason.
Overlap details such as `held behind tX (overlapping files: ...)` appear only
in `messages` and the merge log, never in `reason` or UI `blockers`, including
merge previews. Predicted conflict paths remain a separate API field. App Merge
rows, report headers and sidebar tooltips use the same `merge.reason` phrase.
Status derives predicted conflicting paths
with `git merge-tree --write-tree` against the current base, for information
only; prediction never changes a branch, opens a step or contacts an agent.

The merge worker evaluates preflight blockers each time it tries a queued item
and stores the visible list and reason on the merge record, with `blockers_at`,
whenever either changes. `/api/state` and the views read that stored record;
no git command runs per state request. Tracked edits in the base checkout name
up to five paths, then `and N more`. When the base checkout is the project's own
checkout, the blocker reads `Default has uncommitted changes: docs/decisions.md,
pnpm-lock.yaml`; another base checkout reads `base checkout has tracked
changes: <paths>`. Other blockers keep their text.

A queued merge with a stored blocker has the merge status
`{key: "queued", name: "Waiting", detail: <first blocker>}`, and its workspace
status reads `Waiting` with that detail. `detail` is omitted when empty. The
same line, `Waiting: <first blocker>`, reaches `treadle merge --status` (with
predicted conflicts appended), the Status and Detail lines of `treadle show`,
`treadle watch` (one line when the first blocker appears, changes or clears),
the Merge row and, through the same name and detail, iOS. The Overview row
shows the short name `Waiting` and carries the detail in its description.
`Waiting for a check slot (#n)` keeps its text. Once the blocker clears, the
same item lands without any action and the waiting text clears everywhere.

When a stored blocker is the Default checkout's tracked changes and the Default
agent is running (not hibernated or exited), the worker sends it one message:
`A queued merge (<tN> <title>) is waiting because the Default checkout has
uncommitted changes: <paths>. Commit or stash them so it can land.` It is sent
once per distinct path list across the queue, recorded as `default_told`; a
cleared blocker forgets the list. A Default that is not running only sees the
board.

`treadle merge --cancel <task>` removes a waiting item. The equivalent API is
`DELETE /api/tasks/{id}/merge`. For an attempt already running, it records
`cancel_requested`, removes the queue entry and completes cancellation when
that attempt ends, without a 409 or aborting an in-flight Git operation.
It skips subsequent landing, resolution and settlement where possible. A landing
already completed stays merged. It refuses an item no longer queued.
Cancellation persists and suppresses automatic re-enqueueing until an explicit
merge/Retry.

Task views carry `merge.queued`, the short `merge.reason` and readiness
`merge.blockers`, alongside `stage`, `held` and `error`. The app maps stages to
Queued, Waiting, Integrating, Checking, Resolving, Held and Merged, and keeps
Ready to merge visible for finished, reviewed or review-off workspaces that
have not landed. `GET /api/tasks/{id}/merge/preview` returns the current base
and workspace SHAs, report commits/files/steps, detailed task reviews and
screenshots, applicable check commands, blockers and a conflict preview from
`git merge-tree --write-tree`. It changes no branch, index, step or queue entry.
The inspector has Specs, Files and Merge tabs. Specs contains no merge rows.
Merge lists queued/held workspaces and ready workspaces not yet queued, with a
selectable inline summary. The report's Merge button opens this tab on its
workspace, revealing a hidden inspector. With no items it says `Nothing to merge`.
The inline Merge action uses `POST /api/tasks/{id}/merge` with `when_ready`
and the chosen `settle` flag. Merge checks run in the daemon; `merge.log` is
available while a check runs and opens from both Merge and report. No modal
sheet is used.

```ts
type Merge = {
  queued: boolean; position: number | null; ready_at: number | null;
  reason: string | null; blockers: string[];
  blockers_at?: number; // when the worker last changed blockers or reason
  default_told?: string; // Default checkout paths last told to the Default agent
  resolve_message: string | null; resolve_brief: string | null;
  cancel_requested: boolean;
  automatic: boolean; auto_stopped: boolean;
  state: "queued" | "running" | "conflicts" | "check_failed" | "merged";
  stage: string; error: string | null; log: string | null;
  held: boolean; changed_files: string[]; // protected paths during/after resolution
  held_for_step: string | null; // open repair whose completion releases this hold
  main_note?: string; // main's baseline beside this failure; the need's text
  resolve_bases: string[]; // main commits used by repair rounds
  commit: string | null; at: number | null;
  messages: string[]; // stage transcript; additional resolver bookkeeping is stored
};
type MergeItem = {task: string; position: number; merge: Merge; blockers: string[]; predicted_conflicts: string[]};
type CheckReport = {
  tree: string; reusable: boolean; result: "passed" | "failed" | "not verified" | "no checks apply";
  entries: {command: string; passed: boolean; at: number; tail: string}[];
  log: string;
};
```

### Checks and tree proofs

`treadle check [--task <id>]` runs the commands applicable to the branch's diff
in its worktree, in configured order. Without `--task`, it uses the worker
environment or nearest task marker. It lists the selection first and prints one
line before running: `Running 1 of 3 checks: src/** (src/merge.rs and 2 more
changed)`, naming matched entries by their first path pattern (a single-command
`merge.check` by its command); `--all` reads `(--all)`. `--list` prints the same
selection as `Would run …` followed by the selected commands, and runs nothing;
`--all` runs every configured entry. It prints one pass/fail line per executed
entry, the failing tail and log path, and exits non-zero on failure.
When the committed, clean worktree's tree already has passing results for every
selected command, a full `treadle check` prints `reused pass from <age> (tree
<short>)` and runs nothing; uncommitted edits never reuse. A full check on a
different or dirty tree within 10 minutes of the task's last recorded check
prints one line suggesting `treadle check --focused` for the inner loop, then
runs. With no `merge.check`, `treadle check` prints `No merge checks are
configured for this project; nothing ran. Add merge.check to
.treadle/config.json.` and exits 0. `treadle dispatch` prints the same warning
once on stderr when the dispatched task's prompt (its spec body) mentions
`treadle check` and the project has no `merge.check`.

`treadle check --focused` runs each matched entry's `focused` command, or its
`run` command when it has none, and prints `focused (not a landing proof)`.
Focused results are never reusable, are not stored as the task's check or among
tree proofs, and never satisfy landing, review or reuse; they only show live in
the check tab and their log.

Every check command (worker, merge-train, landing, main baseline and shared
part checks) runs non-interactively with this environment, in addition to the
daemon's own minus `GIT_*` and stale `TREADLE_CHECK_*` variables:

- `TREADLE_CHECK_KIND`: `worker`, `merge` (train and landing) or `main`.
- `TREADLE_CHECK_BASE`: the merge-base sha the change is measured against,
  `git merge-base <base> HEAD` in the checked worktree. For a merge check that
  is the base it lands on; a main baseline uses main's own commit; a shared
  part check uses its part commit's parent.
- `TREADLE_CHANGED_FILES`: the path of a file listing the changed
  repo-relative paths, one per line (empty for a main baseline). It is written
  beside the check log as `<log stem>.files` (`.treadle/merges/<owner>-<n>.files`)
  and archived and removed with it.
- `TREADLE_CHECK_LEASE`: the check slot lease, as before.
- `CI=true`, unless `CI` is already set in the daemon's environment; a command
  that sets `CI` itself overrides it. Execution
stops at the first failure. Logs live in the main project's
`.treadle/merges/<owner>-<n>.log`. Checks use the worktree's existing build cache.
No log file is created until a command writes to it; an empty check selection
does not leave an empty file. Explicit checks serialize on a separate per-task
check lock, shared with preparation and landing checks. They do not hold the
task lifecycle lock while waiting for a check slot or running a command, so
tell, step, wait and cua remain responsive. Two checks for the same workspace
owner serialize; different owners share the slot pool below. Queue preparation,
base integration, normal landing and speculative merge-train checks all use
this check lock, including their slot waits. Settlement takes the check lock
before the lifecycle lock, so a settle waiting for a check also leaves task
commands available. Revalidate the task after acquiring the check lock; it may
have settled during the wait.
Each failing configured command is retried once;
successful earlier commands are not repeated. Commands are opaque shell
programs, so the retry repeats the failing command. A recovered retry records
`flaky: <test names>` in the merge log, merge messages and task warnings; when
no test name is available it records the command. Landing continues without
adding a repair step. A second failure follows the repair or automatic hold
policy above. `merge.check_timeout` bounds each attempt (1800 seconds by
default), killing its shell and process group on timeout or cancellation.

`checks.max_parallel` defaults to 2 and must be a positive integer. Checks from
workers, reviewers and the merge queue share machine-wide slots across project
daemons. Waiting callers are FIFO; waiting merge-queue checks go ahead of other
waiters, without interrupting running jobs. If active callers request different
limits, the lowest limit governs admission. Thinking and editing agents take
no check slots. Callers use the setting when joining; lowering it does not
interrupt running jobs. Waiting and running leases are released on completion, cancellation or
process exit, including a killed daemon. `treadle check` prints
`Waiting for a check slot (#2)` when its waiting position changes. Slot waiting
does not consume the check timeout. A new worker check request replaces the
task's older waiting worker requests, full or `--focused`; a `--focused` request
replaces only `--focused` ones. It takes the oldest replaced place in line, and
`treadle check` for a replaced request prints `Replaced by a newer treadle
check. This is not a failure; the newer check reports the result.` and exits
with status 3. A started check is never replaced. A waiting worker request holds
neither the task's check lock nor a slot; it takes both at its turn, and while
the lock is busy it keeps its place and later callers start, so review
preparation and landing never wait behind it. Settings > Workspaces > Merge exposes
Parallel checks; the status bar shows `Checks: 2 running, 3 waiting` from
machine-wide counts in state `checks: {running, waiting, positions}`.
Fixture daemons started by a running suite inherit its live check lease instead
of waiting for another slot. The lease must still be locked and running in the
same machine pool; a stale lease cannot bypass admission. This lets suites run
their own fixtures when `checks.max_parallel` is one.

`cua launch <path> --build "<command>" -- <fixture arguments>` runs the build
in the task worktree under the same slot before launching the app. Build output
goes to `.treadle/cua/build.log`; failure prevents launch and releases the slot.
The slot covers build and launch, then releases while the app is open. Launches
without a build command also take a slot for startup. Launch wait positions are
printed to stderr so stdout remains the launched pid. The read-only
`GET /api/tasks/:id/check-slot` returns the caller's waiting position or null.

`merge.check` accepts either one command for every path, or a list of
`{paths: [globs], run: "command", focused?: "command"}` entries. Globs select against
`git diff --name-only <base>...<branch>`. `run` is the landing gate and may
scope itself with the check environment above; `focused` is the worker's fast
loop for `check --focused` and must not be empty when present. Settings keeps
`focused` and other unknown entry fields when saving; it does not edit them yet.
Typical focused commands: `pnpm vitest related --run $(cat
"$TREADLE_CHANGED_FILES")`, `pnpm --filter "...[$TREADLE_CHECK_BASE]" test`
and `cargo test -p <crate>`. This repository's
[merge-checks.json](merge-checks.json) defines core Rust, Mac app and iOS checks,
including their shared sources, build files and cross-tree test inputs documented
in [Check inputs](../src/daemon/merges/SPEC.md#check-inputs). Merge its `merge`
object into the excluded local config, preserving the project's other settings;
do not replace private project configuration with a tracked file.

Docs-only changes with no test reader run no entries and report `no checks apply`.
All Markdown selects the core check because its spec graph tests scan unignored
Markdown throughout the repository, including README and research documents.
Mobile fixtures also select their readers, and `app/DESIGN.md` selects the iOS
status-table test. Absent or null
`merge.check` reports `not verified`. Neither condition prevents landing.
The daemon stores each check's committed tree, command, pass/fail result and
time. Passes from separate runs can jointly prove a tree; the latest result for
each command applies. Dirty or changing worktrees produce non-reusable results.
Workers use `treadle check --focused` while working, then commit and run the
full `treadle check` once, before their last step. An idle
work completion without a recorded pass runs the applicable check automatically
before launching review; failure opens `Fix checks` and tells the worker.
The review prompt includes the recorded tree/results/log and directs reviewers
to inspect the code and screens, without rebuilding or repeating suites unless
investigating a failure.

Steps default to `kind: "work"`. `treadle step add "<repair>" --kind merge`
adds a manager-created repair step. Both HTTP and file-channel step events keep
the kind. Only work completions request reviews, counted by work steps; merge
completions run checks and preserve an existing work verdict.

### Review gate

Human review uses the same gate as agent review. The report header offers
Approve and Request changes… for a completed, active worker. Request changes
opens a note box; Cmd-Enter sends it. Comment on a step, terminal capture or
image adds a removable quoted comment to the draft. The daemon resolves the
reference against that task's steps or retained evidence and freezes its label
in the round summary, for example `On 'pi idle' (step 2): Keep the prompt visible`.
Blank comments and change requests without either a note or a comment are rejected. Failed sends
retain the draft. Settled tasks must be unsettled before another verdict.

`POST /api/tasks/:id/review` accepts a human verdict:

```json
{"verdict":"changes","note":"Please fix the spacing","comments":[{"step":"2","evidence":"capture-id","note":"Keep the prompt visible"}]}
```

`verdict` is `pass` or `changes`. `comments` defaults to an empty list. Each
comment has a note and a step or evidence reference; evidence without an
assigned step can omit `step`. References to another task's evidence are
rejected. A human pass may omit the note and records “Approved”. Verdict
requests cannot also set `enabled` or `profile`.

The stored reviewer is `you`; `summary` contains the note and quoted comments.
`review_history` retains prior rounds, and `review` is the current round, so the
report shows human and agent verdicts together. Each human round also writes
`.treadle/reviews/<task>/round-<requested_at>/REVIEW.md` in the project and the
worker's worktree. A human verdict takes precedence over an agent verdict for
the same work-step count while it is current (see Review pin). It supersedes and
closes a running reviewer; late file-channel verdicts cannot replace it. A new
work step, or a stale human pass, allows a new review.

Human approval yields phase `done` and uses `review.hibernate_on_pass`.
Human change requests yield `changes`, wake a hibernated worker, and send the
note and round-file path through guarded `tell` delivery once the worker is
idle. Each human round has its own delivery identity, including repeated
reviews by `you`. Explicit human requests are delivered even when automatic
agent fixes are disabled or their round limit is exhausted.

### Review pin

A round covers one change, not only a step count. When an agent round starts
(after review preparation integrates the base) and when a human gives a
verdict, the daemon records `head`, the branch's full sha, and `diff_id`,
`git patch-id --stable` of the branch's whole diff (not only the task's owns)
from its merge base with `base_sha`. API views carry 7-character shas. Rounds saved before pins have
neither field and keep the step rule.

Each metadata tick (10 s) reads the branch HEAD of every pinned running or
passed round. Only when it differs from `head` (and from `moved_to`) does the
daemon list `git log --first-parent <head>..HEAD`. Treadle's own base
integration, a two-parent commit titled `Merge <base> into <branch> (treadle)`
whose second parent is on the base branch and whose tree is the plain merge of
its parents, never stales or moves a pin, whatever the diff id does. Nor does a
move that leaves the diff id unchanged, such as an empty commit. The tick
records `moved_to` and the round stays current.

Other commits that change the diff id:

- During a running round, the reviewer gets one message through the normal
  tell path, queued behind its current tool call:

  ```text
  New commits on <branch> since your review started:
  <short sha> <subject>
  Review the branch at <short sha> before your verdict.
  ```

  It lists up to 5 commits, one per line. The pin then moves to the new head
  and diff id, and a verdict counts for the pin current when it arrives. If
  nothing could be typed, for example because the reviewer is not running, the
  pin stays and the next tick retries.
- After a pass, the pass is `stale` and counts as no pass. Its phase leaves
  `done`, readiness reports `<name> review has not passed for the latest work.`,
  the merge reason is `Waiting for review`, and automatic review starts one new
  round pinned at the new head. Starting it moves the stale pass into
  `review_history`, so it never repeats. Resetting the branch to `head` makes
  the pass current again.

`treadle show <id>` prints `review: passed at 3f2a91c`, or
`review: passed at 3f2a91c, stale (branch is at fdd1441)`, and the workspace
report's Review section shows the same words.

`review.human` accepts `off` (default), `after_agent`, or `instead_of_agent`.
Global configuration is overlaid by project configuration. A profile may
override it with `{"review":{"human":"after_agent"}}`; profile `review`
still accepts the older boolean for its agent-review override, or an object
with optional `enabled` and `human` fields. Omission inherits the next scope.

- `off` preserves automatic agent-review behavior; optional human verdicts
  remain available from the report or CLI.
- `after_agent` routes an agent pass to `awaiting_you`; when agent review is
  disabled, completing the steps awaits you directly.
- `instead_of_agent` launches no reviewer agent and routes completed steps
  directly to `awaiting_you`.

The daemon alone derives `phase`, including for summary responses. Every
surface reads that phase: `awaiting_you` is accent ◐, labelled “Awaiting your
review”, counts toward needs-you and appears with plan approvals in the
inspector's Pending list. Entering it sends a notification when
`notify.waiting` is enabled. Merge and hibernation wait for the same gate;
an agent pass alone cannot release a task that still requires human review.
`status`, `status --task` and `show` use that display phase; `show` labels the
raw lifecycle field separately as Run status. `watch` emits a `phase` event
(`task`, `from`, `phase`) when the review gate changes, including transitions
to and from `awaiting_you`, while keeping ordinary process status events.

Outside an agent, `treadle review pass|changes --task <id> --note <text>`
records the same human round, allowing a manager to relay a user's verdict.
This form rejects any environment with `TREADLE_TASK` set, including `root`.
Agent reviewers continue to use `--summary`, acceptance rulings and captures.

Display phase is derived by the daemon and is separate from `status` and
`activity_status`, which continue to drive process lifecycle and monitoring:

1. An explicitly settled task has phase `settled`.
   After agent review findings are delivered, phase is `fixing` until the next review
   starts, including while the worker adds and completes its repair step.
   A worker that is waiting or stuck meanwhile gets `workspace_status` `waiting`
   or `stuck` and its need, as it does while its work is in review.
   An agent that is not working is either complete or Needs you. A worker that
   stopped before finishing (idle, with open steps or delivered review findings
   still to fix, and no growth in its session record for 60 s; the screen counts
   only for agents without a record) gets `workspace_status` `waiting` and a
   Reply need on the workspace and its agent row. The prompt is the async
   question its Codex turn left unanswered, even one it worked past; otherwise
   `Stopped with step <id> open: <title>` or
   `Stopped before fixing the review findings.`. Waiting for its own background
   work is not stopping: a Claude `run_in_background` launch made since the
   agent process started counts until a transcript record names its tool use
   (`<tool-use-id>`) or background task (`<task-id>`), or a `TaskStop` or
   `KillShell` call ends that task. The root lead, reviewers, merge resolvers,
   shells, hibernated or compacting agents, agents with queued wake input or a
   message delivery still retrying, and workspaces running a worker check are
   never stopped.
2. While steps remain, or when the task has no steps, phase follows its existing
   task status, including setup, draft, live, stopped and hibernated states.
3. When all nonempty steps are done and agent and required human review are off, phase is `done`.
4. With review on, only a verdict for the current work-step count applies: running
   yields `reviewing`, passed yields `done` (or `awaiting_you` when human review
   is required), changes or failed yields `changes`.
5. Missing or stale reviews yield `reviewing`, including while waiting for a
   worker slot or for the worker to become eligible for automatic review.
   This is a compatibility phase only. The canonical `workspace_status` uses
   `review_queued` ("Review queued", muted, review gate, no need) until the
   current round's reviewer has a live, unpaused terminal. Its detail names the
   wait, including "Waiting for a worker slot (8 of 8)" at capacity, preparation
   and checks, or the worker becoming idle. Only a live reviewer for the latest
   work gets `reviewing` ("In review").
   Queue counting and status use the same predicate, including live review starts
   waiting on preparation, check slots or lifecycle locks. Preparation checks
   retain `Review queued` on the task, with their wait in its detail. A queued
   start holds a registration only while its launch future is alive; cancelled
   or failed starts leave no dead registration reserving capacity.
Merge-kind repair steps preserve the current work verdict and do not start
another review. A task with only merge-kind steps needs no work review.

Legacy clients use `phase` for task glyphs and labels: Reviewing is ● in accent ink,
Changes requested is ◐ in amber and counts toward needs-you, and Done is ✓ in
green. This does not change hibernation on pass or settlement behavior. Older
clients may continue to read `status`; new clients render the canonical `workspace_status` field.

Automatic review resolves an explicit task override first, then the selected
profile's optional `review` boolean, then project `review.enabled`. For example,
`{"profiles":{"research":{"agent":"codex","review":false}}}` opts that
profile out. Omitting the profile flag inherits the project setting. Reviewer
tasks and merge-resolution guests themselves never receive automatic reviews.

`review.instructions` is an optional string in both global
`~/.treadle/config.json` and project `.treadle/config.json`. Settings › Review
edits each layer's own text in the multiline **Review instructions** field,
with live save and inline errors. Missing, null or blank text adds nothing.
Text is trimmed and limited to 4,000 characters per layer; longer values are
rejected on save without replacing the saved configuration.
Review briefs, including fix rounds and re-reviews, end with
`## Review instructions`, then this lead-in:
`The user's own review rules. Apply them, and report each problem as a numbered Blocking: or Non-blocking: finding.`
Global text comes before project text, preserving internal formatting. This
section follows all built-in sections; evidence, finding-format and
module-boundary requirements still apply and remain validated. Without
instructions the brief is unchanged. The field's help line is
`Added to the end of every review brief.`

`treadle task create "Research" --module core --profile research --review on|off`
sets the override at creation; omitting `--review` inherits policy.
`treadle task review <id> on|off` sets it on an existing task, including while
it runs. The override is persisted as optional `TaskRecord.review_enabled`;
views expose the resolved boolean. A report for an agent-review-off task
displays "Agent review off".

Turning review off serializes with review launch, cancels queued scheduling and
stops reviewer processes for that task. An unfinished round is cleared, so late
file-channel verdicts cannot apply. Turning review back on permits a new round;
existing completed verdicts remain available. A manual request through
`POST /api/tasks/:id/review` starts a fresh round and enables review for that task.
`{enabled, profile}` together is rejected.

`Config.review` defaults to `{human:"off", enabled:false, profile:null, close_after_verdict:false, hibernate_on_pass:true, previous_reviewers:"hibernate", auto_fix:true, auto_fix_rounds:2}`. When the effective task/profile policy enables review, the
500ms ticker requests a review for an unsettled, dispatched non-reviewer task
with at least one work step and all steps done, once its agent is idle or exited.
The completion first integrates the base and obtains an applicable tree proof.
Starting, working, stuck, waiting and compacting agents are not auto-reviewed.
The workspace owner must also be dispatched and unsettled, as for any guest.
Dispatch and review launches share `max_workers` (default 6, minimum 1), re-read
from config at each launch. Slots count live, unpaused, automatic non-shell task
agents, including reviewers. An idle worker with all steps done and an agent
review queued or running does not count. This is a capacity exemption, not
automatic hibernation: its process and saved session remain available. Active
follow-up work, a question, compaction, or any open work or merge-conflict step
counts again. A current changes verdict also restores the worker's slot; the
existing findings delivery wakes its saved session if it was hibernated.
Root, paused agents, shells and manually started sessions do not count. Shells
can start while the limit is full. Automatic review waits for capacity; new
non-shell dispatches, including manual sessions, are accepted into the dispatch
queue when no slot is free. Lowering the limit leaves existing processes running.
Waking a paused agent always succeeds regardless of capacity, since it resumes
the existing process.

A new dispatch starts whenever a worker slot is free, even with reviews queued.
When slots are full, a freed slot goes to a queued review whose prep check is
done before a queued dispatch; a review still waiting on its prep check
reserves no slot. Review launches and dispatch capacity checks serialize
registration so concurrent launches cannot overfill the worker limit.
Only workspace-ready reviews reserve that priority; open or queued work in a
workspace defers its automatic reviews without blocking dispatch elsewhere.
A queued launch into a workspace never waits behind that workspace's own reviews.

#### Missed hook recovery

`recovery.rereview_on_idle` defaults to true. When a working hook remains after
a turn, an empty agent prompt must remain continuously idle for
`recovery.stale_working_after_s` (default 60 seconds) before Treadle treats the
hook as idle for status and automatic review scheduling. Harmless redraws do
not restart this timer. Busy screens, typed drafts, human prompts and
compaction reset it. Current-run program status still takes precedence.
Setting `recovery.rereview_on_idle: false` disables this hook fallback.
A completed fix step can therefore enter the next automatic review even when
its Stop hook timed out; ordinary review eligibility and capacity rules apply.

#### Queued agent launches

`dispatch`, `workspace add`, and plan approval with a different runner profile
return after accepting a launch when the worker limit is full. The CLI prints
`Queued: Waiting for a slot`. The agent row uses Starting with tooltip
`Waiting for a slot`; queued work holds no worker slot. Queued work launches in
arrival order as slots become available, after prep-ready reviews take theirs,
even while those reviews are still running.

The launch request is stored with the task, including its arguments, workspace,
profile, viewport and fresh/setup choices, and survives server restart. Plan
handoff transfers the approved steps to its queued runner. Stop cancels a
queued request, and settlement clears queued launches with the other processes.
Launch errors belonging to the task remain visible in its warnings. Invalid
profiles, unavailable workspaces and other request errors are still rejected.

`POST /api/tasks/{id}/review` validates the target and selected profile, records
the request, and returns immediately with `workspace_status.key: review_queued`.
Worker-slot waits, review preparation and check-slot waits run in the background.
The queued request retains its selected profile while waiting. Repeating an
already queued request does not create a second reviewer; disabling review
cancels the queued launch. Preparation failures publish Review blocked or open
the existing merge/check repair step when worker action is required.

The reviewer is a guest created through the normal multi-agent dispatch path,
with title `Review: <task title>`, the selected review profile, and
`review_of: <task id>`. Its deterministic brief asks it to review this task's
branch diff vs base and commits within its declared paths, read the task's own brief for intent, never
edit product source or commit, and finish with exactly one absolute-path CLI command:
`treadle review pass --summary "<summary>"` or
`treadle review changes --summary "<summary>"`. The summary starts with one
verdict sentence, then one numbered finding per line, each marked `Blocking:`
or `Non-blocking:`, and ends with `Verified:` listing what was run. Omit finding
lines when there are none. Reviewer briefs
do not include the ordinary instruction to commit worker steps. Tool permissions
still come from the selected profile; read-only review is an instruction, not a
new filesystem sandbox. Reviewers are never reviewed themselves.
Each reviewer's brief states its own assigned task id and terminal id, plus the
exact verdict command `review pass --summary "<findings and verification>"
--capture <reviewer-id>=verification`. The id is filled after allocating the
reviewer, and is distinct from the target's id.

The reviewer brief embeds every target acceptance criterion. Append exactly
one `--pass AC1` or `--fail "AC2: reason"` per criterion. The CLI parses its own
brief and rejects missing, duplicate, malformed or unknown ids, empty failure
reasons, and any `--fail` on a `pass` verdict. `changes` with all criteria
passing is valid for issues outside the checklist. Tasks with no acceptance
keep the summary-only form. The daemon independently validates against the
target's stored acceptance and ignores invalid verdicts.

An explicit `changes` verdict (`fail` is an alias) for the current work-step
count sends the findings to that task's own worker, including guests in a
shared workspace. A reviewer exit or launch error without a verdict sends
nothing. The daemon wakes a hibernated worker in its saved session, waits for
idle, and defers while it is working, compacting, or showing a dialog. It uses
guarded message delivery, never types into a dialog, and records the reviewer
ID so subsequent ticks or a restart cannot resend the same findings. An
unverified submission is also recorded to avoid duplicate pastes.

The message is:

```text
Review <reviewer id> asked for changes (round N of M):

Failed: AC2: old token accepted at 45 s

<summary>

Fix what belongs to your task. Add a step with `treadle step add "Address review round N"`, do it, and mark it done; that starts the next review. If a finding isn't yours to fix (another agent's paths, or a check you can't run), say so in that step's summary.
```

The `Failed:` lines appear only for failed acceptance criteria, above the
summary. They use the same review-wake delivery and fix-step path.

`review.auto_fix` defaults on. `review.auto_fix_rounds` defaults to 2 and accepts
whole numbers 0–5; zero disables automatic fixes. With a cap of 2, the first two
changes verdicts send findings; a third remains in needs-you with
“Review asked for changes 3 times”, without waking or messaging the worker.
Reopening a work step by hand, unsetting settlement, or adding a work step
through the user API resets the count. Worker file-channel repair steps retain
it. A later pass follows the existing ready/hibernate-on-pass policy.

Settings › Review exposes “Send review findings back to the worker” and
“Automatic fix rounds” in both scopes, with live apply, per-row Reset to
default and project override markers. `treadle status` shows `fixing (round N)`;
`watch` and the daemon log record “review findings sent to worker (round N of
M)”. Workspace reports count all retained review rounds, independent of the
automatic-fix budget and its resets.

When the scoped diff from the task's base touches `app/`, the brief also requires a
visual check. Detection includes untracked files and renames into or out of
`app/`. The reviewer reuses checked executables (building only a missing fixture executable), launches the app's
isolated fixture through `cua launch`, captures each changed screen with `cua screenshot` and opens each PNG with its image
viewer. It rules on layout, alignment, clipping and text against the task's
acceptance criteria and `app/DESIGN.md`. Build output, fixture data and review
screenshots are permitted review writes.
Every `app/` diff needs at least one fixture launch and capture, including
non-UI changes; capture the workspace when no screen changed. Only missing
Screen Recording permission allows a capture skip. Close what you launch:
run `cua close <pid>` after capturing and inspecting each fixture, including
after capture errors, before relaunching or submitting a verdict.

The daemon creates a fresh `.treadle/reviews/<task>/round-<timestamp>/` inside
the reviewed worktree for capture. On the first accepted verdict it copies
valid PNG files into a fresh round directory under the main project's
`.treadle/reviews/<task>/`, adds the retained paths to the verdict summary and
persists them in `Review.visual.screenshots`. `visual.directory` names the
capture directory while running and the retained directory after completion.
Each round is independent; old PNGs cannot satisfy a new visual check. A
missing visual check changes a submitted pass to `changes`; storage failures
also request changes. The workspace report shows the PNGs as aspect-preserving
thumbnails; activating one opens it full size in the system viewer. Retained
evidence survives reviewer closure and worktree removal.

If Screen Recording is unavailable, review continues. The verdict must include
`visual check skipped: no Screen Recording permission` (case-insensitive,
with surrounding punctuation ignored); `visual.skipped` is
true and the verdict includes the one-time grant in System Settings > Privacy
& Security > Screen & System Audio Recording (Screen Recording on older
macOS). Use Treadle Settings → Permissions → Set up… and Reopen Treadle.
The phrase remains required even when the reviewer explains a permission problem.
`screen_recording_state: not_working` is treated as missing Screen Recording
permission for this skip. The Permissions row explains how to restore capture.
Only an explicit Allow… or Open System Settings action opens the relevant System Settings pane;
Treadle never changes a setting. A build or fixture failure is a review
finding, not a permission skip. `treadle help agent review` describes this pass.

#### Computer use through the daemon

`treadle cua <action>` sends JSON to `POST /api/tasks/{id}/cua`. The task id
comes from `TREADLE_TASK`, then `.treadle/task.json` (`task_id`), then `root`.
Workers make localhost HTTP calls; native work runs outside their sandbox.
Every window is available without a Treadle prompt or allowlist. Policy has
one `authorize` boundary. OS grants still apply.

The body is `{action: <name>, ...arguments}`. Input and AX accept optional
`window` or `pid`, mutually exclusive. Without either they use the window
selected by that task's last successful AX snapshot, screenshot or input. Pid selects the
frontmost normal window of that app; list windows to select Settings exactly.

| Action / CLI | JSON arguments | Result |
| --- | --- | --- |
| `apps` | none | windows with `id`, `pid`, `app`, `title`, `x`, `y`, `width`, `height`, `frontmost` |
| `launch <path> [--env K=V]… [-- args]` | `path`, `env?: string[]`, `args?: string[]` | `{pid}`; CLI prints pid |
| `close <pid> \| --all` | exactly one of `pid?: integer`, `all?: boolean` (true) | `{closed: number[]}` |
| `screenshot [--window id \| --pid pid]` | selectors | `{path, window, image}`; CLI prints path |
| `ax [--pid pid \| --window id]` | selectors | AX tree: zero-based index, role, label, description, value, focused, frame, children |
| `click [x y \| --element index] [--right] [--double]` | either `x`,`y` or `element`, `mode?`, `right?: bool`, `double?: bool`, selectors | input receipt below |
| `scroll x y dx dy` | `x`, `y`, `dx`, `dy`, `element?`, `mode?`, selectors | input receipt |
| `drag x1 y1 x2 y2` | `x1`, `y1`, `x2`, `y2`, `mode?`, selectors | input receipt |
| `type <text> [--element index]` | `text`, `element?`, `mode?`, selectors | input receipt |
| `key <combo>` | `combo`, `element?`, `mode?`, selectors | input receipt |
| `wait --pid pid --text s [--timeout seconds]` | `pid`, `text`, `timeout?: integer` | matching AX tree; timeout defaults 30, range 1–120 |

Paths are relative to the task worktree; `.app` bundles resolve their
CFBundleExecutable. Launch arguments and environment values stay literal.
The daemon owns the process group and ends it on task stop, workspace/guest
settlement, and daemon shutdown with the same ladder as close below; shutdown
gives all of a project's apps one shared 3 seconds. A stopped or settled task
cannot launch more apps. Other applications are unaffected.
`close` accepts only pids launched by the calling task; another task's pid or
an unowned pid fails. `--all` with no launches succeeds with an empty list.
Close sends SIGTERM to the owned process groups, allows up to 3 seconds for
exit, sends SIGKILL if needed, and reaps the children before returning. Close
what you launch after capturing. The daemon also closes a task's launches on
step done (file events or HTTP), an accepted review verdict, more than 10
continuous minutes idle, and either pause or close hibernation. Idle cleanup
also covers exited workers and is independent of auto-hibernation settings;
working or waiting resets its idle timer.
Closing a task's launches waits for its running `cua` action, check or merge.
File-channel step and verdict cleanup runs off the ticker; idle cleanup retries
on a later tick after the owner's lock is free. Other tasks' events keep advancing.

Capture uses CGWindowList by one nonzero window id, with framing ignored and
nominal resolution, including when covered. It never falls back to the desktop.
PNG files live under the task worktree's `.treadle/cua/`; the HTTP `image` field
is base64 PNG data. MCP emits that field as `image/png` image content plus text
metadata, so the worker never needs to perform native capture or read an
unrelated app's files. Screenshot and AX do not take focus.

Coordinates and AX frames are logical points relative to the window's top
left, matching the nominal-resolution PNG. Invalid/out-of-window points fail
before input. Input is serialized across tasks. All input actions accept
`--mode auto|background|foreground` (JSON `mode`), default `auto`.

The delivery ladder is:

1. With `--element`, act on the retained AX element from this task's last `ax`
   snapshot of that window. Click uses AXPress or AXShowMenu; text replaces
   AXValue; applicable keys use AXConfirm, AXIncrement or AXDecrement; scroll
   tries increment/decrement or AXScrollToVisible. No window is raised or
   app activated. Double-click and arbitrary shortcuts use the event rungs.
2. Post window-bound events to the target pid with CGEventPostToPid. If
   delivery fails in auto mode, try runtime-loaded SkyLight SLEventPostToPid with an
   SLEventSetAuthenticationMessage envelope. This rung also sets the event's
   window-relative location, separate from its global point, for covered AppKit
   mouse/scroll delivery. The authentication class requires
   macOS 14+; selectors and a pinned 248-byte event-record ABI are checked at
   runtime. Keyboard envelopes are built behind an Objective-C exception
   boundary; mouse events use SkyLight without a keyboard envelope. A
   missing symbol or unsupported layout is an ordinary failed attempt.
   Neither process transport moves the real pointer or fronts the app.
3. Only after background rungs fail to deliver in auto mode, briefly activate and raise the
   target and use the session event tap. Restore the previous frontmost app
   and saved pointer position on success and error. Explicit `foreground`
   selects this rung directly. `background` excludes it entirely.

The strict no-focus-steal contract is `--mode background`: Treadle never calls
AXRaise, activates an app, warps the pointer or posts session-wide events in
that mode. Auto may temporarily take focus through its documented final rung.
An application can independently react to input; native fixture checks record
frontmost pid and CGEventGetLocation before and after each action.

Prefer `ax` followed by `--element <index>`. Indexes are zero-based and scoped
to the calling task and window. They retain AX handles instead of re-traversing
a changed tree by index. Stale or moved elements and mismatched windows fail;
refresh with `ax`. Click requires exactly one of x/y or element. Type with an
element replaces the field value, including when its existing value differs;
without an element it inserts into the target's focused field. Scroll's
optional element takes precedence over its required coordinate arguments.

Every input returns `{window, ok, rung, delivered, verified, verification, attempts}`.
`rung` is `ax`, `process`, `authenticated` or `foreground`, the final attempted
rung. Each attempt records its rung, delivery, verification and error.
`delivered:true` records a successful AX action or event post. `verified:true`
requires observable readback: the requested AX text value, a changed AX
value/tree/focus, or a decoded pixel difference in the target control/action region when AX cannot tell. Successful
posting alone never verifies the application's response. No observable change means `ok:false`
and `verified:false`; the CLI preserves that receipt and exits nonzero, and
MCP returns it with `isError:true`. Verification is observational, not a
transaction guarantee: redraws within that region can affect screenshot differences,
and an unverified action may already have happened. Auto stops at the first
delivered rung: type, key and click actions are never replayed on another rung
merely because readback is unavailable or unchanged. Such receipts report
`delivered:true, verified:false`; only delivery failures advance the ladder.
Explicit `background` retains its fallback after missing verification, and
explicit `foreground` selects only the foreground rung. Read-only verification
is unchanged. Inspect the target before manually retrying an unverified action.

ASCII text up to 256 bytes uses a US key mapping; other text uses Unicode
keyboard events. Clipboard contents are untouched. `cmd+,` uses key code 43
and Command. Text containing NUL is rejected.
AX output is bounded to 4,000 nodes, depth 40 and about five seconds; omitted
content is marked `truncated`.

Task views include optional `controlling: string`. During input, the agent row
shows “Controlling” and the status bar names the task/app. The indicator remains
for 5 seconds after completion so a person notices even a single short action.
`State.cua_points` carries the latest `{task, sequence, x, y, click, until}` per
active task. Coordinates are global display points; `until` is an expiry in
Unix milliseconds (active input uses the maximum u64). Task close/stop clears
its point. These transient points do not persist and expire with Controlling.

An attached app consumes points through its existing project-state observer.
It owns a transparent, nonactivating, click-through panel above normal windows
and full-screen spaces. Each session/task cursor uses the task label and an
existing accent colour, glides from its previous point over 150 ms and pulses
on click. A 300 ms fade ends five seconds after input. Duplicate polls do not
restart motion; disconnected sessions expire locally within five seconds.
The panel never moves the real pointer or takes keyboard focus. Headless
operation creates no overlay. AX coordinates come from the element's frame;
key/text actions without an element use the focused field or window centre.

`GET /api/cua/permissions` reports the daemon's `screen_recording`,
`screen_recording_state` and `accessibility` without prompting. The state is
`denied` when macOS preflight is false, `granted` only after a successful capture
probe, and `not_working` when preflight is true but the probe fails. The boolean
`screen_recording` is true only for `granted`. The probe requires a readable title
on a window owned by another process and captures one pixel using the same
window-only backend as `cua screenshot`, without writing a screenshot file.
Its result is cached for 30 seconds. `?refresh=true` bypasses the cache; opening
Settings Permissions and capture failures force a fresh probe.
Screenshot errors under `not_working` begin “Screen Recording is allowed but
not working:” and include the capture error and toggle/reopen guidance.
Missing or broken grants fail with their names
and update `State.permission_required_at`, a Unix millisecond event timestamp.
The app shows setup on the first new event per app session, plus a notification
when backgrounded; old events do not reopen it. Setup also appears once on first
launch after this feature unless both grants are present, and manually from
Settings → Permissions → Set up…. Not now dismisses it. Rows poll the app's
running bundle's grants about once a second, with a 30-second probe cache.
Opening Permissions and a capture failure refresh the probe. The app probes a
titled window from another process through its own window-capture backend;
daemon or reviewer-fixture success does not establish capture for this bundle.
Screen Recording's Not working row shows “Capture fails for this bundle” with
“Allowed in System Settings, but captures fail. Turn Treadle off and on in
Screen & System Audio Recording, then reopen Treadle”, and Open System Settings
and Reopen Treadle actions. App replacement can leave an old permission entry;
the row does not diagnose a stale TCC entry from a failed probe alone.

Only an explicit Allow… click requests macOS permission from the app process:
CGRequestScreenCaptureAccess or AXIsProcessTrustedWithOptions(prompt=true).
It then opens the exact Privacy_ScreenCapture or Privacy_Accessibility pane.
Treadle never changes a setting. After Screen Recording becomes available,
Reopen Treadle relaunches the app bundle and leaves detached project daemons
and agents running.

When the daemon lacks Screen Recording, it asks the connected app to capture.
`State.cua_captures` carries pending `{id,window,path}` jobs; the app completes
one with `POST /api/cua/captures/{id}` and `{error:null|string}`. Jobs expire
after eight seconds. The shared window-only capture implementation runs in
the app process for this fallback. `State.capture_backend` reports `daemon` or
`app` after the latest successful capture, or null before any success. This is
the runtime grant-attribution diagnostic; signed-app attribution needs a real
macOS acceptance run, rather than an assumption from worker sandbox tests.

`treadle mcp [--task id]` serves newline-delimited JSON-RPC over stdio, with
initialize, ping, tools/list and tools/call. The eleven tool names are exactly
`apps`, `launch`, `close`, `screenshot`, `ax`, `click`, `scroll`, `drag`, `type`, `key`,
`wait`, with the JSON arguments above and no `action` property. Tool failures
use MCP `isError:true`; stdout contains protocol messages only. The server
negotiates MCP 2024-11-05. `computer_use:true` on a profile attaches this stdio
server through Claude's `--mcp-config` or Codex's `-c mcp_servers.treadle…`.
It defaults to false and the CLI works regardless of this option.

See [manual acceptance commands](computer-use-checks.md) and
`treadle help agent computer-use`.

#### Window capture

`treadle snap --pid <positive-pid> [--out <file>] [--title <substring>]` is a
macOS-only, daemon-independent command. It lists on-screen windows through
CGWindowList, filters to normal windows of that exact PID and the optional
case-sensitive title substring, and selects the largest by area. Front-to-back
list order breaks equal-area ties. It runs `screencapture -x -o -t png -l
<window-id> <file>`; it never captures the whole screen. Default output is a
unique PNG in the temporary directory; success prints the path. Existing
output files are refused. The output's parent directory must already exist.

Permission is preflighted without prompting. Missing permission, no matching
window, capture failure, an invalid or uniform blank PNG, and output errors
exit nonzero with a clear message. Partial output is removed. A blank image
with permission granted is a capture failure and is not automatically a
permission skip. PNG decoding and blank detection use ImageIO; no Swift
runtime or extra capture dependency is needed.

The fixture app accepts `--fixture <temporary-dir> [--select
root|workspace|report] [--screen workspace|report|settings|specs] [--page
profiles|global-profiles|review|monitor|safety|notifications|permissions|connection]`. It re-execs before
GPUI starts, with a fresh HOME and app-support paths, creates a temporary git
project with sample workspaces and Specs, and starts a private server without
launching an agent in Default. The fixture never opens saved user projects.
Each launch uses a fresh child directory; `--screen report` selects the settled report. Settings
opens a window titled `Settings`; use `cua apps` and `cua screenshot --window <id>`.
The app holds the write end of its supervisor's stdin pipe. Normal or abrupt
app exit closes that pipe, and the supervisor stops and reaps its private daemon,
even if the app remains an unreaped zombie. The launching project daemon checks
its launched children every 100 ms, reaps exited apps, and removes them from the
task's launched set. Stopping a task still kills and waits for its live apps.
Regular project daemons continue running after the app closes. See `app/DESIGN.md`
for the runnable fixture sequence.

When the fixture app exits through quit, SIGTERM or `cua close`, it ends every
process group with a member whose environment or working directory is under
its fixture HOME (SIGTERM, then SIGKILL after 1 second), then removes its
`treadle-fixture-*` directory. A failed launch keeps the directory, since its
error names a log inside. On start, the machine server sweeps in the
background for stale `treadle-fixture-<pid>-<ms>` directories this user owns,
directly under `/tmp` or the temporary directory or one level below. A
directory is stale once the app pid in its name and the server pid in
`home/.treadle/run/server.json` have both exited. A live pid that started after
the directory's name or marker time only reuses the number; one holding the
server's own HOME is never stale. The sweep ends the groups under each stale HOME,
including daemons that re-parented to launchd (SIGKILL after 3 seconds), then
removes the directory. macOS hides a platform binary's environment, so
`/bin/sh` and similar match by working directory only.

The target stores `review` with the reviewer id, running/passed/changes/failed
state, nullable summary, requested/finished timestamps and `at_steps` equal to
the work-step count being reviewed. Merge repair steps do not change that count.
Automatic requests do not repeat for that count,
including after changes or failure. Completing newly added steps can request a
new review, after any current review ends. A launch failure records failed and
its reason; it does not retry continuously.

The CLI sends `AgentEvent::Review` through the local per-agent file channel,
using TREADLE_TASK and TREADLE_WORKTREE. The event shape is
`{"type":"review","verdict":"pass|changes","summary":"...","criteria":[{"id":"AC1","pass":true},{"id":"AC2","pass":false,"note":"reason"}]}`.
`criteria` defaults to `[]` in old events and reviews. Accepted rulings are
stored on `Review.criteria` and projected onto detailed task acceptance. Only the current
reviewer's first nonblank verdict updates the target named by its `review_of`;
stale or unrelated reviewers cannot replace a newer result. The first verdict
wins. A valid final event is still applied if it is read after process exit.
Before appending, the CLI locks the event file and checks the saved round and
previous submissions. A late verdict exits non-zero with `this round already
has a verdict; ask the manager to start a new round (POST /api/tasks/<id>/review)`.
This also rejects a second submission before the daemon consumes the first.

After applying a verdict, the reviewer stays listed as Review with its verdict
in Specs. After 1.5 seconds of idle time without output, it follows project
hibernation: pause retains its live terminal and scrollback, close saves a
snapshot and gracefully stops the process, and off leaves it running. Compaction
and unknown sessions defer release. Typing wakes it for follow-ups; the old
verdict never releases a resumed follow-up. Paused reviewers use no worker slot.
The shared Codex app-server is never killed.

With `review.hibernate_on_pass` (true by default), a passed review also releases
the task's own worker when `at_steps` equals its current work-step count and every
step is done. Idle workers hibernate after their output is quiet for 1.5 seconds;
working, waiting and compacting workers defer until idle. Added steps make the
pass stale when they are work steps; reopening a completed work step clears the current review, including
through the file channel, so completing the work requires another round.
Changes, failed and stale reviews never release the worker. Manual sessions,
shells, Default/root and reviewer agents are excluded from this worker policy.
The project's `hibernate` mode applies: pause retains the PTY, close saves a
snapshot and stops the process, and off disables automatic release.
`hibernate_on_pass:false` disables this review policy independently of the idle
timer. Settings › Project › Review exposes “Hibernate the worker after its
review passes”, with live apply and Reset to default.

Each round releases its worker at most once. Typing in its tab, `treadle send`
and `treadle wake` resume the same session for follow-ups. A new review round
and unsettle never wake a worker by themselves. Git merge and settle work while
hibernated; settle stops the worker. Status shows `hibernated`, and the daemon
log records `<task> hibernated after review passed` when the release occurs.
The report's Agent time bar includes a separate muted Hibernated segment.
`time.hibernated_ms` counts paused and closed hibernation, including the wait
after a pass, separately from `idle_ms`; it stops accruing on wake, stop or
settle. Older records without this field read as zero. Like the other status
durations, this is a five-second sample while the daemon runs, not wall time.

`review.close_after_verdict: true` instead closes and removes the reviewer
immediately after its verdict, regardless of hibernation mode. The target's
verdict and full summary remain in the workspace report after automatic or
manual close. Settings exposes this as "Close reviewers after their verdict"
on the Review page, unchecked by default.

The native Specs Review row selects a listed reviewer whether live, paused or
closed with a snapshot. If the reviewer was closed and removed, the row opens
the task's workspace report with its verdict and full summary. Close report,
Escape or another task/workspace selection returns to terminals. Unsettle is
only shown for settled workspaces; opening a report never settles a task.

Each new round assigns a fresh reviewer id to isolate its verdict events.
`review.previous_reviewers` defaults to `"hibernate"`: earlier reviewers with
saved sessions hibernate before launch, using the configured pause or close
mode. With automatic hibernation off, ended rounds retain their sessions through
close hibernation. A reviewer without a resumable session is closed. Hibernated
reviewers hold no worker slot and remain in their existing rows; Wake resumes
one for follow-up questions. Records, sessions and findings remain in history.
`review.previous_reviewers: "close"` preserves the previous close-and-remove
behavior. Explicitly stopped reviewers and `review.close_after_verdict: true`
remain closed. Settlement still stops all earlier reviewers.

Only the fresh reviewer can submit the current round's verdict. A woken earlier
reviewer receives `review round ended; current reviewer is <id>` if it tries;
its verdict cannot change the current round or its history. Worker capacity
excludes reviewers being replaced; unrelated slot holders defer the new round
before earlier reviewers are hibernated or closed.

When a reviewer exits without a verdict, Task.review derives failed with summary
`Reviewer stopped without a verdict` and the observed exit time. A daemon
restart also releases interrupted review claims as failed. This does not
reuse the reviewer id; ordinary automatic eligibility can schedule a fresh
round once the worker is idle and capacity is available.

`POST /api/tasks/:id/review` accepts `{profile?: string}` (or no body), requests
a review even when the automatic gate is off, and returns the reviewed Task
with its queued review status while launch runs in the background. It uses the supplied profile or Config.review.profile;
the profile must exist and be enabled. It returns 409 while a review is running,
for a settled target, or when its workspace is not available. Manual requests
may repeat the same step count after a prior review finishes. Root and reviewer
tasks cannot be reviewed (400).

## Global terminal preferences

`~/.treadle/config.json` (`$TREADLE_HOME/config.json` when set) owns the
`terminal` object. Project `terminal` sections do not override it, and scoped
project PATCH requests for terminal fields return 400. The app and daemon
compile the same `TerminalSettings` type and defaults.

| Key | Default | Accepted values |
| --- | --- | --- |
| `background` | `#0c0f14` | `#RRGGBB` or an unsigned 24-bit RGB number |
| `foreground`, `cursor` | `#dce0e5` | Same as background |
| `ansi` | Ghostty base16 palette | Array of 16 unsigned 24-bit RGB numbers |
| `font_family` | `JetBrains Mono` | Nonempty family name |
| `font_size` | `13` | Whole points, 6–72 |
| `line_height` | `100` | Percent of natural cell height, 50–300 |
| `term` | `xterm-256color` | Nonempty terminfo name without whitespace/control characters |
| `colorterm` | `truecolor` | `truecolor`, `24bit`, or `""` to omit it |
| `colorfgbg` | `auto` | `auto` or `""` to omit it; explicit `15;0`, `0;15`, `7;0` are also accepted |
| `scrollback_lines` | `10000` | 0–100000, bounded by retained replay availability |
| `cursor_style` | `auto` | `auto`, `block`, `bar`, `underline` |
| `cursor_blink` | `null` | `null` follows the program; `true`/`false` override it |
| `option_as_meta` | `true` | Boolean |

Auto COLORFGBG uses `15;0` for a dark background and `0;15` for a light one
(weighted RGB lightness threshold 128). Launch environments remove inherited
TERM/COLORTERM/COLORFGBG first, so Off actually omits the variable. Environment
changes affect subsequently started agents and shells; they do not mutate
running process environments. TERM requires matching terminfo on that machine.

Missing fields use defaults. A malformed or invalid terminal section falls
back to the entire default section. Unknown top-level and terminal keys survive
serialization and scoped edits. Editing a malformed section repairs its known
fields from defaults while preserving unknown keys. Invalid UI/API edits return
an inline error/400 without writing. Invalid global JSON loads defaults on
startup and keeps the last good layer during reload, matching other global config.

Settings › Treadle › Terminal uses live scoped saves, search and individual
resets. Resetting a color does not reset font, behavior or other colors; the
Treadle Dark preset resets the color group. ANSI colors have their own sub-page.
The app observes the same global file in the background every 250ms. Colors,
font, line height and behavior apply to open terminal viewers; changed font
metrics run through normal settled-layout measurement and resize the existing
PTY. Changing immutable engine history limits rebuilds viewers using daemon
replay while keeping the PTY running. Each daemon updates its shared colors
and launch environment at startup, scoped saves and `reload_config`; other
projects see global changes at their next reload. No appearance push API is used.

Each agent and shell PTY has one `ghostty-vt` 0.8 terminal in the daemon,
created and accessed on its own thread. PTY output feeds that model once.
`peek`, `wait --text/--gone`, terminal metadata, monitor progress hashes and
scrollback all read it. Normal scrollback is retained in Ghostty (up to the
configured line limit and 3 MiB, pruned at page boundaries); alternate-screen
paints are captured from that same model at synchronized-output boundaries
and PTY output boundaries. They are deduplicated for cold history.

Each process start (dispatch, restart or wake) begins with mouse tracking and
all mouse encodings, alternate scroll, focus reporting, bracketed paste/paste
events and Kitty keyboard flags cleared. Exit clears them again and leaves the
alternate screen. Reset bytes are ordered in the output stream before the
exit event, and feed the daemon model and every viewer; they are never written
to the process's input. New/reconnecting viewers see the reset model as well.
Kitty stacks are cleared so a later pop cannot resurrect the previous flags.
Shells use Ghostty's embedded zsh/bash/fish integration to emit OSC 133 prompt
marks while retaining user startup files. macOS's bundled `/bin/bash` cannot
use Ghostty's ENV injection; it receives an OSC 133 prompt hook through
`PROMPT_COMMAND`, retaining existing inherited hooks and normal startup files.
A completed OSC 133 A mark triggers
the same reset before later prompt output, including across split PTY writes.
A foreground-process-group watcher also resets when control returns to the
shell, covering shells without prompt marks. Ordinary keyboard input continues.

While the viewer has mouse reporting enabled, its tab tooltip and terminal
hover hint read “Mouse → app” and “Hold Shift to select or scroll”. Shift-wheel
scrolls locally even with alternate scroll enabled. Right-click opens the
terminal's context menu before the program can consume it. “Reset terminal
modes” in terminal/tab menus calls the reset endpoint; it does not restart or
send keys to the program. Saved previews already have input modes cleared;
resetting one preserves its visual screen. Unknown targets return 404, and
starting terminals without a model or snapshot return 409.

Ghostty's WRITE_PTY callback queues `PtyWrite` events, which the daemon drains
to the PTY even with no viewer attached. The configured query values are:

| Query | Owner and reply |
| --- | --- |
| DA1 (`CSI c`) | Ghostty: `CSI ?62;22c` (level 2, ANSI color) |
| DA2 (`CSI > c`) | Ghostty: `CSI >1;1;0c` (VT220, Treadle firmware 1) |
| DSR 5 / 6 | Ghostty: `CSI 0n` / current 1-based cursor row and column |
| OSC 10 / 11 / 12 | Ghostty: effective foreground, background and cursor RGB |
| OSC 4 | Ghostty: effective palette entry, including the configured ANSI 16 |
| XTVERSION (`CSI > q`) | Ghostty: `DCS >\|Treadle <package-version> ST` |
| CSI 14t / 18t | Ghostty: `CSI 4;0;0t` / current rows and columns (`CSI 8;r;ct`) |
| ENQ | Ghostty: `Treadle` |
| CSI ?996n | Ghostty: dark/light report from the configured background luminance |

The daemon has no pixel geometry from viewers, so pixel sizes are reported as
zero. Resizes update the query geometry; live settings reloads update default
colors and scheme before the next PTY write. OSC color overrides and resets
are interpreted by Ghostty. Its built-in queries (such as DA3, mode reports
and keyboard flags) also use the same WRITE_PTY path. No hand-written query
answer parser remains. Unsupported queries and clipboard reads have no host
handler; Treadle does not supply clipboard content to a PTY. `COLORFGBG`
continues to be set in the launch environment independently of query replies.

Viewers never answer on behalf of the PTY. Until embed-core they still parse
output for rendering, but the daemon drops their CSI device/status/cursor/size,
mode and keyboard-flag replies, DCS replies and OSC color/clipboard replies,
including replies split across WebSocket frames. The app has no ENQ answer
configured. Keyboard input, focus and mouse events continue through the live
input path; bracketed paste preserves its literal contents. The remaining
hand-written protocol code includes this viewer-input filter, the frozen-input
typing classifier, and the bounded program-status observer described below.

## Program status (OSC 7501)

Every agent and shell PTY observes live `OSC 7501 ; key=value:... ST` reports,
with either BEL or `ESC \` termination, including reports split across reads.
Ghostty 0.8.0 recognizes the sequence, but its Rust event API does not expose
the report; `src/program_status.rs` observes the stream alongside the screen
engine. Output bytes and terminal drawing remain unchanged.

Records are keyed by hierarchical `id`; an absent ID addresses the root.
Each report replaces the whole record. `clear` deletes that ID and its
descendants, and root `clear` deletes all records. Unknown keys and malformed
pairs are skipped; unknown/missing states, invalid IDs, invalid base64/control
characters in text, and reports exceeding protocol limits are discarded.
Messages use standard base64 UTF-8 with optional padding, are single-line, and
are shortened to 240 Unicode characters. Limits are 4096 sequence bytes,
16-byte keys, 128-byte IDs with at most eight 32-byte segments, 32-byte app
names, 2048 decoded message bytes and 192 decoded title bytes. At most 256
records are kept; the least recently updated is evicted when needed.

Primary/alternate-screen changes and soft reset preserve records. Full reset
clears them; a shell prompt (OSC 133 A) drops working and blocked records.
Treadle also clears **all** records when the PTY exits, including done/error,
and starts every new process with an empty set. Agent session/run changes
clear prior records; first discovery of a previously unknown session belongs
to the same process. Screens and snapshots never restore status records.

For agent terminals, current records precede hooks and screen heuristics.
Across records, blocked precedes error, working, done and idle; newer receipts
break ties. A pending structured Codex session-log question takes precedence
over OSC and retains its question/options. Blocked question/auth reports
produce Needs you and `Need::Reply` with `msg` as the prompt. Permission uses
the existing approval blocking kind and the same reported detail. Working and
idle map to the existing statuses; error maps to stuck with `msg` as its detail.
Done means the turn's result is ready and maps to idle, while task completion
is derived from steps. Working still uses the existing quiet and stuck
detection. With no current records the existing derivation applies.

`GET /api/terminals` and `treadle terminals --json` expose `program_status` on
each terminal, including shells. Clients may use shell records in tab
tooltips; shell process status remains running/exited. Records are observations
from that terminal, not persisted task state or permission to send input.

## Terminal titles (OSC 0 and 2)

Every PTY also keeps the last `OSC 0` or `OSC 2` title the program set, with
BEL or `ESC \` termination and split reads; `OSC 1` (icon name) is ignored.
The title is sanitized before anyone sees it: control characters become
spaces, leading spinner and status glyphs (braille spinners, dingbats such as
`✳`, shapes, arrows, emoji, `* · • > | -`) are dropped, whitespace collapses,
and it is capped at 80 characters with `…`. An empty result clears it, and a
title cut short by another escape sequence is ignored. Like program status,
it is live only: exit, full reset and an agent run or session change clear
it, and screens and snapshots never restore it.

`/api/state` task and root entries carry it as `chat_title` (absent when
there is none; `title` stays the task title), and `GET /api/terminals` /
`treadle terminals --json` carry `chat_title` for agents and shells.
The phone snapshot carries the same title on each `RemoteTask` when present.
Clients show it only as a label: agent tabs read `<agent> · <chat title>`, and only
Default and `workspace new` workspace rows (sidebar and Overview) take it
instead of their name. It
is never used as a command, path or identity.

## Agent glance

`GET /api/tasks/:id/glance` (also `root`) returns an agent's latest words for
the hover card. It is computed only when asked; nothing is added to
`/api/state`.

```ts
type Glance = {
  title: string | null;   // chat_title, as above
  text: string;           // about three sentences or three screen lines, at most ~240 characters
  at_ms: number | null;   // when the words were written: record timestamp or last output
  source: "codex_log" | "claude_transcript" | "screen" | "snapshot" | "none";
};
```

- **Codex:** the last agent message in the current session's log (assistant
  `message`, `agent_message`, `AgentMessage` items, or `task_complete`'s
  `last_agent_message`).
- **Claude:** the last assistant text in `~/.claude/projects/*/<session>.jsonl`,
  skipping thinking, tool calls and sidechain (sub-agent) turns.
- **Otherwise the screen:** the last three non-empty lines above the agent's
  composer, without the status footer, spinners, prompts or box drawing.
- **Hibernated agents:** the saved snapshot's lines, cleaned the same way, as
  `snapshot`.

Log and transcript text is one line without markdown marks, cut at the last
sentence end within the limit (or at a word, with `…`). Logs are read
backwards from their end, at most 4 MiB. Results are cached per agent run:
log and transcript words until the session record's size or modification time
changes, screen words until the terminal's output changes. With 8 running
agents a request answers in a few milliseconds.

## Terminal WebSocket

`GET /api/tasks/:id/term` and `GET /api/shells/:sid/term` upgrade to a WebSocket
with the same protocol:

- A hosted checkpoint is preceded by an additive server-to-client text frame,
  `{"type":"checkpoint","history_before":123}`. `history_before` is the absolute
  history cursor immediately before that checkpoint's in-memory history, captured
  in the same atomic cut. A native shell/Run viewer passes it unchanged to
  `/api/terminals/{target}/history` when scrolling past memory, then follows each
  page's returned `before` cursor. Zero means there are no earlier rows; do not
  submit zero as a continuation because the history endpoint uses it for latest.
  Direct terminals and cold agent previews omit the field. A replacement
  checkpoint replaces the cursor; it never makes an agent's history persistent.
- Server → client, **binary** frames: the first frame is a VT export of the
  current Ghostty model, including history, modes, cursor and any unfinished
  input continuation. Its subscription is established atomically with that
  export. Subsequent frames contain raw PTY output bytes, so the initial
  screen is neither skipped nor sent twice.
- Client → server, **text** frames, JSON:
  - `{"type":"input","data":"ls\r"}` – keystrokes as xterm.js `onData` gives them
  - `{"type":"resize","cols":120,"rows":40}` – send on open and on every fit
- The server closes the socket with code 1000 when the process exits.

For a hibernated agent, the task terminal serves the saved snapshot. Nonempty
input wakes a resumable agent, including root, under its lifecycle lock; viewers
share one resume and input queue. It accepts viewer sizes and follows wake into the live PTY. A
new connection while waking receives the snapshot as its first frame until the
agent paints visible output; the live redraw then replaces it.
Opening, selecting or focusing a terminal never wakes it. Frozen input is
filtered across frame boundaries: focus in/out, cursor/status reports,
device attributes, kitty query replies, OSC replies and mouse reports are
discarded. Printable text, paste, Enter, Tab, Backspace and arrow keys can wake
it. The workbench sends frozen typing through HTTP input only and discards all
engine input on the frozen socket until the resumed live redraw has settled.

## Agent → daemon (file channel)

Agents never call HTTP (codex's sandbox blocks network). Each worktree has
`.treadle/` (git-excluded) holding `task.json`, `TASK.md` and `events.jsonl`.
`treadle step …` and `treadle hook claude` append one JSON object per line to
`events.jsonl`; the daemon tails it. An agent sharing the worktree has
`TREADLE_TASK` and `TREADLE_WORKTREE` set to its own task and this worktree, so
the CLI writes its events to `events-<id>.jsonl` instead:

```json
{"type":"step","id":"1","status":"done","summary":"…","verification":"…"}
{"type":"step_add","title":"…","after":"1","kind":"work"}
{"type":"agent_state","state":"working|idle|waiting","source":"claude:Stop"}
{"type":"warning","message":"t81 and t83 both build app; a half-finished edit by one breaks the other's build"}
```

## Profiles and compaction

### Agent adapters

`AgentId` is a string on disk and in API records. Existing `claude`, `codex`
and `smith` ids keep their meaning; `pi` and `grok` are also embedded. Names contain 1 to
64 ASCII letters, digits, hyphens or underscores. `shell` remains a special
login shell with no coding-agent session and cannot be overridden.

`agents.<name>` in the global `~/.treadle/config.json` (or `$TREADLE_HOME`) and
project `.treadle/config.json` defines an adapter or patches a built-in. Objects
merge by field, global before project; arrays replace the inherited array.
For example, `{"agents":{"codex":{"command":"/opt/bin/codex"}}}` changes
only its executable. `brief:null` disables brief injection. Profiles and all
CLI `--agent` options accept registry names. Unknown names fail at resolution.
Adapter configuration has no separate Settings editor in this slice; the
profile editor lists every adapter, marks missing commands “not installed”,
retains unknown selected ids, and accepts a free-form model id.

`GET /api/agents` returns installed adapters and Shell. `?all=true` returns the
full catalog, which is also included in `State.agents`. Records carry `name`,
`label`, `command` and `installed`. The fixed order is Claude, Codex, Smith,
other registry names alphabetically (case-insensitive, with name as tie-breaker),
then Shell. A command must resolve to an executable file on the daemon's agent
PATH; absolute command paths work too. Both cmux's `cmux-cli-shims` and
`cmux.app/Contents/Resources/bin` are removed before lookup and child launch.
Availability never launches a CLI. Launcher tiles wrap as needed; the launcher,
plus menu, New workspace picker and version list hide missing commands. pi and
Grok use their monochrome marks; custom adapters use the terminal icon.

```ts
type ApprovalRule = string[] | "unsupported";
type AgentAdapter = {
  command: string;
  args?: string[];
  env?: Record<string, string>;
  env_drop?: string[];
  pass_env?: string[];
  update?: {env?: Record<string,string>; args?: string[]; version?: string[]; run?: string[]};
  approval?: {
    ask?: ApprovalRule; auto?: ApprovalRule; yolo?: ApprovalRule; read_only?: ApprovalRule;
    strip?: string[]; dangerous?: string[]; strip_values?: string[]; refusal?: string;
  };
  sandbox_grants?: {flag: string; git_metadata: boolean} | null;
  model?: string[];
  brief?: {flag: string} | {strategy: "codex_config" | "smith_overlay"} | null;
  kickoff?: "arg" | "type" | "none";
  session?: {
    strategy: "assigned" | "created" | "discovered" | "none";
    id?: "uuid"; launch?: string[]; resume?: string[];
    scanner?: "codex" | "smith"; command?: string[]; pattern?: string;
  };
  screens?: {busy?: string[]; trust?: string[]; approval?: string[];
             selection?: string[]; update?: string[]; auth?: string[]};
  state?: "claude_hooks" | "screen";
  exit?: {resume_hint?: string};
  context_files?: string[];
};
```

Argument templates support `{model}`, `{id}` (the native session id), `{brief}`,
`{kickoff}` and `{worktree}`. The model template expands during profile resolution;
session commands can use `{worktree}`. Launch arguments and child environment
values receive the full launch context. Missing launch context is empty, for
example brief and kickoff on resume. Substituted values are single argv entries,
not shell fragments. `command` names a program on the agent PATH or an absolute
path. Treadle drops its common parent-agent markers, including `AI_AGENT` and
pi session markers, then the adapter's `env_drop`, before applying its `env`
and update-suppression environment. Update suppression applies on every launch
and wake. Explicit maintenance uses the adapter's `version` (read-only latest
check) and `run` (update) argument arrays; `exit.resume_hint` remains metadata.

An approval rule omitted by a custom adapter defaults to `unsupported`.
Treadle never launches an unsupported tier under that label. For an unsupported
ask/auto tier it uses a supported yolo tier only with `allow_yolo:true`;
otherwise dispatch refuses, using the adapter's refusal message when supplied.
A yolo request with `allow_yolo:false` first falls back to auto, which must be
supported. Approval flag normalization uses `strip`, value-taking flags inferred
from the rules (plus `strip_values`), and `dangerous` markers. Reviewer launches
use `read_only` flags in place of the selected tier and receive no writable Git
metadata grants. An unsupported `read_only` tier always refuses a reviewer.
A `read_only` rule must not stop for approval: reviewers run unattended and need
to build, test and capture, so claude's is `--permission-mode auto` with the
read-only brief, never plan mode.

pi's ask, auto and read_only tiers are unsupported. Its refusal is
`pi has no approval layer; enable allow_yolo`. With the gate enabled it reports
yolo, passes the brief through `--append-system-prompt`, and supplies the kickoff
as a positional argument. Treadle assigns a UUID and passes `--session-id <id>`
on both launch and wake. It sets `PI_SKIP_VERSION_CHECK=1`. Pi uses current-run
OSC 7501 reports when present, falling back to screen state otherwise; it is
not a read-only review option.

Grok Build uses `grok -s <uuid>` for a new assigned session and
`grok --resume <uuid>` to wake the same conversation. No filesystem scanner is
needed for assigned IDs. The kickoff is positional and the persistent brief
is appended with `--rules`. Wake sends neither a new kickoff nor the brief.
Ask maps to `--permission-mode default`, auto to `--permission-mode auto`, and
yolo to `--always-approve` (subject to `allow_yolo`). Read-only reviewers are
unsupported; no unverified kernel-sandbox profile is inferred from auto mode.
Every launch and wake sets `GROK_DISABLE_AUTOUPDATER=1`, dropping inherited
`AI_AGENT`, `GROK_SESSION_ID` and `GROK_SANDBOX`. Trust, permission and sign-in
dialogs block text sends. Grok uses current-run OSC 7501 reports when present,
with screen activity and output quietness as the fallback. Treadle installs no
global hooks or terminfo negotiation. Its update recipe is
`grok update`, and latest versions use `npm view @xai-official/grok version`.
Verified with installed Grok 1.0.70 help and a live Treadle shell launch/resume.
That build rejects `--plugin-dir`, so the adapter does not rely on the
process-local hook plugin mechanism described by earlier research.

Screen lists are case-insensitive, multiline regexes over the visible screen.
Busy patterns affect status and idle checks; trust, approval, selection, update
and auth patterns block ordinary text, automatic kickoff and queued wake input.
Auth maps to the existing `prompt` blocking kind. Numbered selection menus also
receive the shared menu heuristic. Passive update notices need not block:
the embedded update patterns require a choice or confirmation too. The daemon
compiles patterns when building the registry and caches recent registries.

#### Trust in task worktrees

`agents.trust_worktrees` is a boolean beside the adapter records, in the global
or project config; the project value wins and it is not an adapter name.
Unless it is `false`, the daemon answers an agent's folder-trust prompt (the
`trust` blocking kind) when the task's worktree is a direct child of the
project's worktrees folder (`.treadle/worktrees/<slug>` or `worktree_dir`).
Those folders hold the opened repository's own branches. The Default
workspace is the repository itself, and its prompt stays the user's call, as
do other folders and settled, paused or hibernated tasks. There is no Settings
control.

The monitor tick reads the dialog's highlighted menu: options start at the
highlighted option's text column, other rows continue the option above, and
rows before the first option are its heading. It chooses the first option
whose text affirms trust in the folder: it starts with "Yes" or "Trust" or
says "I trust", and has no refusing word (no, not, don't, never, quit, exit,
cancel, back, deny, reject, decline, skip, restricted, untrusted, parent).
Claude Code's "Yes, I trust this folder", Codex's "Trust and continue" and
pi's "Trust" qualify; pi's "Trust parent folder" never does. A menu with no
highlighted option or no affirming option is left alone.

The daemon sends the arrow keys between the highlighted and chosen options as
`treadle send --key` would, then Enter only after the chosen option is
highlighted (within 2 s) on the same run's dialog. It answers at most once per
run (one agent process; a wake starts a new run). When the prompt clears
within 10 s it appends `<task>: Trusted the worktree for <agent> (project
opened in Treadle)` to `.treadle/daemon.log`. A prompt that does not clear, or
comes back in the same run, stays Needs you with the existing trust detail.
Treadle never edits an agent CLI's own configuration; the agent saves its own
decision.

Missing commands, unknown placeholders, invalid regexes and invalid strategy
records enter the same scope issue and last-good recovery path as other config
errors. Settings receives `_layers.errors` and `_layers.issues`; status JSON
includes `config_errors` and text status prints each error. Config reload leaves
the invalid file intact. [Agent setup examples](agent-adapters.md) include pi
and a config-defined Gemini adapter.

### Process metrics

The daemon runs `ps -axo pid=,ppid=,rss=,pcpu=` once every five seconds,
independently of state requests. `GET /api/usage` reports each agent and extra
shell in its `processes` map: the PTY child's PID and the sum of RSS and CPU
across that child and all its descendants. Task detail also reports its process. `rss_mb` is ps RSS in KiB divided by 1024 (MiB);
`cpu` is summed ps percent CPU and can exceed 100 on multiple cores. Missing,
exited, hibernated or not-yet-sampled processes report `null`. Metrics are
derived and are never persisted. A failed sample clears the cached table.

Codex reports `shared_daemon: true`: its real work runs in the shared app-server
outside the PTY tree. Its reported RSS **under-reports** real usage; clients
mark it with `~`. Treadle never attributes the entire shared daemon to one task
and never stops it. State totals count the root and all unsettled tasks;
process RSS is available separately from `/api/usage`. `agents_running` counts live agent
PTYs, including shell agents and completed tasks with an open agent, excluding
extra shells. Waiting and stuck counts use `activity_status`, so a completed
task awaiting input is still counted. Hibernated counts use task status.

Machine-server `GET /api/usage` (including `/p/{project}/api/usage`) returns
process usage separately from the board. All fields are required when the
response is non-null. The former `totals.usage` fields are top-level fields on
this route; `rss_mb` retains the former total and `processes` maps terminal ids
to `{pid, rss_mb, cpu}`. The response is `ProcessUsage | null`:

```ts
type ProcessUsage = {
  rss_mb: number;
  processes: Record<string, Process | null>;
  server_rss_mb: number;
  pty_hosts: { count: number; rss_mb: number };
  agents_rss_mb: number;
  shells_rss_mb: number;
  checks_rss_mb: number;
  leftover_hosts: { count: number; rss_mb: number };
  total_rss_mb: number;
  approximate: boolean;
};
```

`agents_rss_mb` sums this project's live non-shell agents,
including Default/root. `shells_rss_mb` sums shell agents, extra shells and Run
tabs. `checks_rss_mb` sums live check PTY trees, including hidden check tabs.
These categories use the existing per-process samples; stopped processes have
no contribution. Settled workspaces are excluded, except for still-live checks.

`server_rss_mb` is the current server process alone. `pty_hosts` counts distinct
live processes from the existing discovery under this server's `run/pty-hosts`
root, across all generations and projects; its RSS excludes terminal children.
`leftover_hosts` counts same-user processes named exactly `treadle-pty-host`
outside that inventory, including hosts from tests and other homes. These are
observations only: no process is stopped, adopted or deleted. Start identity
checks exclude dead or PID-reused host manifests from the owned inventory.

`total_rss_mb` sums the six RSS categories, including leftovers. Server, PTY
host and leftover figures are shared across projects on the same server;
agents, shells/Run and checks belong to the requested project. When combining
project snapshots, count those shared figures once. `approximate` is true when
a live agent uses a shared provider daemon (currently Codex); the existing `~`
rule still applies, and that provider daemon is not attributed to a task.

The extra process-table scan runs only on a usage request and is shared across
project polls for at least ten seconds, including failed scans. It never runs
on the board ticker. Host discovery is read-only and uses the existing root
scanner. `GET /api/usage` returns `null` if either sample or discovery is
unavailable, rather than presenting a failed observation as zero. No additional
disk scan is added.

### Workbench configuration API

```ts
type Config = {
  archive: {limit_mb: number}; // 1024; positive integer MB; project Storage setting
  merge: {check: string | {paths: string[]; run: string}[] | null; check_timeout: number; resolve_timeout: number}; // null, 1800s, 600s
  checks: {max_parallel: number}; // 2; positive integer; machine-wide heavy-job admission
  recovery: {delivery_retries: number; delivery_retry_after_s: number; rereview_on_idle: boolean; stale_working_after_s: number; agent_error_wait_s: number[]; agent_error_retries: number | null; check_main_on_failure: boolean}; // 3, 60, true, 60, [60,120,300,600,900], 12, true
  collisions: {mode: "off" | "show"; ignore: string[]}; // show; relative ownership-style globs
  agents: Record<string, Partial<AgentAdapter>>; // global/project patches of embedded adapters
  worktree_dir?: string | null; // absent/null: <repo>/.treadle/worktrees
  settle_cleanup: "worktree" | "keep"; // worktree
  worktree_setup?: string | null; // absent/null/empty: no command; runs after included local files copy
  worktree_setup_timeout: number; // 600; integer >= 1; seconds, setup shell and child-process timeout
  review: {enabled: boolean; profile: string | null; close_after_verdict: boolean; hibernate_on_pass: boolean; previous_reviewers: "hibernate" | "close"; auto_fix: boolean; auto_fix_rounds: number}; // false, null, false, true, hibernate, true, 2 (0–5)
  disabled_profiles: string[]; // []; unknown names are allowed
  profiles: Record<string, {agent: Agent; model: string | null; args: string[]; approval: Approval; about: string; computer_use?: boolean; review?: boolean}>;
  allow_yolo: boolean; // false
  max_workers: number; // 6; integer >= 1; active task agents, including reviewers
  stuck_after_min: number; // 10; integer >= 0; zero disables
  hibernate_after_min: number; // 60; integer >= 0; zero disables
  hibernate: "pause" | "close" | "off"; // pause
  restore_limit: number; // 8; integer >= 0; zero disables startup restoration
  hibernate_root: boolean; // false
  auto_restart_after_update: boolean; // true; one restart per run id per ten minutes
  notify: {waiting: boolean; stuck: boolean; done: boolean}; // true, true, false
};
```

`GET /api/config` re-reads both config files and returns the effective configuration:
built-in defaults, then `~/.treadle/config.json`, then the project's
`.treadle/config.json`. `TREADLE_HOME` replaces the global `.treadle` directory.

`collisions` defaults to `mode: "show"`. Its ignore array defaults to
`["**/Cargo.lock", "**/package-lock.json", "**/pnpm-lock.yaml", "**/yarn.lock",
"**/bun.lock", "**/bun.lockb", "**/target/**", "**/dist/**", "**/*.generated.*"]`.
Each supplied collision layer is validated before merging, including when a
project override would mask an invalid global value. Modes, section fields and
relative path-glob syntax are checked. A project's ignore array replaces the
global array; an empty array removes those default exclusions. Removing a key
or section restores inheritance. Scoped edits reject invalid values before
writing either file; file reloads retain the last good layer and report the
existing configuration issue. The obsolete `tell` value is invalid in files,
API requests and scoped-setting calls; invalid values receive no automatic repair.

Every current setting except `terminal` can be set for All projects and
overridden per project. The JSON keys are:

| Settings | Layered keys |
| --- | --- |
| Profiles | `profiles`, `disabled_profiles` |
| Review | `review` (every field) |
| Monitor | `max_workers`, `stuck_after_min`, `hibernate_after_min`, `hibernate`, `restore_limit` |
| Workspaces | `worktree_dir`, `worktree_setup`, `worktree_setup_timeout`, `settle_cleanup`, `collisions.mode`, `collisions.ignore` |
| Safety | `allow_yolo` |
| Notifications | `notify.waiting`, `notify.stuck`, `notify.done` |

`terminal` is global only: project values are ignored, and project-scoped PATCH
requests for it return **400**. See [Global terminal preferences](#global-terminal-preferences)
for its fields.

Objects merge by key, including each profile's agent, model, approval, about,
args and computer_use fields. Arrays replace rather than concatenate;
`disabled_profiles` and `allow_yolo` use the last explicitly supplied value.
Null, false and empty arrays override inherited values. A missing file is an
empty layer. Reads never create or rewrite config files. Read/parse errors keep
that layer's last good copy and report its path; other valid edits still apply.
Files are partial documents: a project override may contain just
`{"profiles":{"shared":{"model":"project-model"}}}`. A new profile name needs
an agent. Deleting the model key restores its inherited value.

Global edits through any project's daemon apply live in every running project
daemon, with project overrides still winning. Both files are refreshed before
each 500 ms monitor tick and each state, config or profile GET. Review scheduling,
stuck detection and hibernation use the refreshed values at their next decision;
dispatch and review launches reload before checking profiles, safety and capacity.
Changes leave running work intact: reducing `max_workers` affects the next launch
without stopping existing workers, workspace folder/setup edits affect the next
new worktree, and `notify.*` affects the next notification event without sending
notifications retroactively. No daemon restart is needed.

Dispatch and review launches re-read `max_workers` each time. It defaults to 6
when omitted and rejects values below 1. Settings exposes it as "Max running
agents" on the Monitor page.
`PUT /api/config` replaces the configuration, writes a synced temporary file
beside `.treadle/config.json`, atomically renames it, then installs it immediately.
The returned body is the effective config. Disk errors leave the active config
unchanged. Omitted properties receive their documented defaults; clients should
GET, edit and PUT the complete object to preserve unrelated settings.
Built-in defaults provide two profiles: `claude`
("Plans, designs and writes specs and docs; no product code") and `codex`
("Implements and tests product code"). Explicit dispatch agent or profile
selections take precedence. Otherwise Default uses plain Claude. Legacy
`orchestrator` and `root_role` keys still parse, but neither selects a profile
or changes behavior. Existing project profiles remain project-only unless
a same-name global recipe exists. Loading does not rewrite configuration.

`profiles` contains only Treadle recipes. Use `GET /api/profiles` for the combined
Treadle and native metadata list. Names beginning `smith:` or `codex:` are reserved
and cannot be written or shadowed; native home configuration is never written.

`GET /api/config/scopes` adds `_global:false` and `_layers` containing the raw
`global` and `project` JSON objects, `global_effective` (defaults plus global),
`global_path`, `project_path`, and `errors:string[]`. Settings uses this read-only
metadata to explain inheritance. It is never written into either config file.
`PATCH /api/config/scopes` defaults to project scope. Each `ConfigPatch` is
`{path:string[], value?:JSON, remove?:boolean}`; remove deletes exactly that key,
including a whole `profiles/name` entry. An explicit null value stays null.
Other raw keys remain unchanged. The merged result is validated before writing,
and failed writes leave the active configuration intact. Global writes serialize
across daemons using a file lock. `move_profile` moves a project-only entry into
the global file and deletes the local entry, rejecting global name collisions.
The response contains the chosen scope's effective config, `_global` indicating
that scope, and the same layer metadata. Every project's next reload sees global edits.

Unknown top-level keys are configuration errors and use the same last-good
recovery path as malformed JSON or invalid settings. No compatibility conversion
or cleanup action runs during loading. Invalid enum/field types, empty or
whitespace-padded names, control characters in names, NUL bytes in args and
timers that overflow milliseconds. Empty worktree paths, NUL bytes in a path,
and unsupported `~user` paths are invalid. Invalid PUTs return **400** with
`{error: string, code: "bad_request"}`. Invalid
requests never change the file or the active config. Existing config files
without `notify` use waiting/stuck and hold enabled, and done disabled.
`model` may be null; a supplied id must be nonempty with no whitespace or
control characters. It produces `--model` for Claude and Smith, `-m` for Codex,
and no flag for shell, before the profile's args. Configured review profiles
must exist and be enabled; enabling review requires a profile.
Disabled profile resolution returns 400: `profile X is disabled; enable it in
Settings`. Both custom and native recipes remain listed with `enabled:false`;
unknown disabled names are retained so disappearing natives do not invalidate
the disabled list.

GPUI notifications are client-side macOS notifications. They fire once on each
entry into an enabled waiting, stuck or done state, including live waiting/stuck
on completed tasks. The first successful state snapshot only establishes a
baseline. Disabling a notification still advances that baseline, so enabling it
does not notify retroactively. No notification is sent for extra shells.
The workspace selected in the frontmost Treadle window is silent, including
its agents. Its edges still advance, so looking away does not replay them.
Other windows and backgrounded Treadle do not suppress that workspace's events.

Waiting/reply, stuck and plan approval notifications are immediate when enabled.
Finished tasks, review results and held/failed merge updates can be held.
`notify.hold` defaults to true, including when the key is absent. While Treadle
is frontmost and any Treadle terminal received input in the last 10 seconds,
hold these updates until the first of 10 seconds without terminal typing,
a workspace or project switch, Treadle leaving the foreground, or 90 seconds
after the first held item. Changing the held edge does not extend that cap.
Drop held items whose task disappears, whose edge changes or whose workspace
becomes selected before release. Only the latest eligible state is retained.
One or two released items are individual notifications; three or more become
one summary listing their task titles and states. Its click opens the first
item using the normal project-qualified target. The Notifications page exposes
"Hold updates while you type" using the shared switch. Setting `notify.hold`
to false releases pending updates and sends subsequent updates immediately;
in-view suppression still applies. Preference changes take effect on the next
event without a restart or retroactive notifications.

When review is enabled, clients must defer the ordinary task-finished notification
until the review for the current `steps.len()` finishes: passed means "ready",
changes means "review found issues". Steps completing alone are not a finished
notification; failed review is not readiness. Reviewer tasks should not produce
a second ordinary completion notification. This is a client rule; the daemon
exposes configuration and review records. Failed review should notify
"review stopped without a verdict", rather than readiness.

`.treadle/config.json` accepts `profiles: {name: {agent, model?, args?, approval?, about?, computer_use?}}`,
`review`, `disabled_profiles`, `allow_yolo` (default false),
`max_workers` (6, minimum 1),
`stuck_after_min` (10), `hibernate_after_min` (60), `hibernate` ("pause"),
`restore_limit` (8), `hibernate_root` (false), and `auto_restart_after_update` (true).
Approval defaults to `ask`. Dispatch resolves an explicit agent, then an explicit
profile, then the task profile, then Claude. Unknown profiles return 400. Explicit agent
selection clears the selected profile. `allow_yolo = false` downgrades yolo to
`auto`, including bypass flags supplied through args; the task reports its
actual policy. Smith has no sandboxed auto mode and uses interactive approvals
for `auto`.

`GET /api/profiles` reloads both config layers and returns the effective recipes
plus cached native metadata. Each view includes `name`, `source`, `overrides`,
`native_source`, `agent`, `model`, `approval`, `about`, `computer_use`, `enabled`
and `config_path`. `source` is `global`, `project`, `override` or `native`.
`overrides` lists the project entry's supplied field names for overrides and is
empty otherwise. `native_source` is the tool name for native imports and null
otherwise. Global/project recipes report the corresponding config path;
native recipes report their config
file's path when known (home paths use `~/`). Codex reports the imported
`$CODEX_HOME/<name>.config.toml`. Smith reports the config provenance returned
by its scoped `config explain` calls, or null when no file source is known.
This is a location only, never file contents or credentials. It refreshes with
the native metadata cache.
Smith imports names, description, posture and model through scoped
`smith config explain` calls. Codex lists filenames matching
`$CODEX_HOME/*.config.toml` (default `~/.codex`); its root model declaration is
read only when present. Provider tables and credential values are not parsed
or returned. The machine server keeps one native metadata cache, keyed by
project, separate from the live config reload. Every ten seconds each project
checks the modification time and size of the config files its last import read,
`~/.smith/config.toml`, its own `.smith/config.toml` and
`.smith/config.local.toml`, and `$CODEX_HOME/config.toml` and
`*.config.toml`. It re-imports only when one changed, appeared or disappeared;
an unchanged key runs no `smith`. Concurrent asks for one project share one
import, whose `smith` calls run in parallel, at most eight at once per machine
server. An import that takes longer than 8 seconds is stopped and its `smith`
processes are killed. The previous list stays, the project's `daemon.log` gets
`profiles: import timed out after 8s, keeping previous list`, and the next
check tries again. Treadle profiles take precedence over a native name
collision.
Profile-list approval is the recipe's configured policy. The task's approval
field is the effective policy used to launch it.

GPUI Settings › Treadle › Profiles edits the global recipes and shows read-only
native recipes grouped by tool, with paths and enable controls. Project › Profiles
shows the effective catalog tagged Global, Native, Project or Overridden here.
Override for this project creates a local entry, Move to Treadle (global) moves
a project-only recipe, and Reset to global removes a whole override. Individual
overridden fields have a reset that deletes just their key. Edits apply live
through the scoped PATCH route. Every picker uses the effective profile list.
Native names omit their source prefix in visible labels and keep a locked
source tag. Review is the only agent-policy setting shown. There is no
orchestrator choice. `hibernate_root` remains in GET/PUT config. Ignored legacy
`orchestrator` and `root_role` keys are preserved during unrelated edits.

CLI: `treadle profiles`, `treadle task create ... --profile <name>`, and
`treadle dispatch <task> --profile <name>`. `treadle profiles` lists profile
names, agents, models, approval and descriptions. Any agent driving the board
can choose a profile for each task.
There is no Roles section. TASK.md shows the profile and its description when
selected.

`GET /api/models` shares the native import cache cadence. Claude suggestions are
`claude-opus-5-5`, `claude-sonnet-5-5`, `claude-haiku-5-5`, `claude-fable-5-1`,
`opus`, `sonnet`, `haiku`. Codex suggestions come from model declarations in
`config.toml` and `*.config.toml`, plus `gpt-6.1-sol` and `gpt-6-astra`, deduplicated.
Only root/model-profile model keys are inspected; provider and credential
sections and unrelated values are skipped. Smith suggestions reuse each native
profile's scoped resolved model lookup. Results are best effort, not validation
against a provider catalog: free-text ids remain allowed. Native Profile.model
is null where it is not known cheaply.

Automatic Claude sessions receive an appended system brief with the task, cwd,
absolute CLI path,
step protocol and instruction to read TASK.md.
Its PreCompact hook appends `{"type":"compaction","active":true}`; SessionStart
with source `compact` appends the same event with `active:false`.
Automatic Codex sessions receive the brief through `-c developer_instructions=...`.
Automatic Smith sessions receive it in the selected profile's persistent
`instructions` via a
managed brief block in the worktree's `.smith/config.toml`; existing profile
instructions and other project settings are preserved. Auto-compaction remains
enabled for every agent. See [adapter findings](agent-adapters.md).

### Recovery settings

These keys are config-only, with no Settings UI controls. Values inherit from
built-in defaults, then global config, then project config; a supplied array
replaces the inherited array. Invalid edits use the existing config-issue path.

- `recovery.delivery_retries`: maximum retries for daemon-message delivery; default `3`, integer `0`–`20` (`0` disables retries).
- `recovery.delivery_retry_after_s`: delay before retrying daemon-message delivery, in seconds; default `60`, integer at least `5`.
- `recovery.rereview_on_idle`: whether to request another verdict when a reviewer becomes idle without one; default `true`.
- `recovery.stale_working_after_s`: threshold for treating a review's working state as stale, in seconds; default `60`, integer at least `10`.
- `recovery.agent_error_wait_s`: delays between automatic retries after agent errors, in seconds; default `[60, 120, 300, 600, 900]`, non-empty list of positive integers.
- `recovery.agent_error_retries`: limit on automatic retries after agent errors; default `12`, integer `0` or more (`0` disables retries), or `null` for no limit.
- `recovery.check_main_on_failure`: whether a failed task check triggers a check of main; default `true`.
- `review.previous_reviewers`: how to release superseded reviewers; `"hibernate"` (default) or `"close"`.

## Terminal images

Native terminal tabs render the Kitty graphics protocol through Ghostty VT
and gpui-cn. Inline RGB, RGBA and PNG transfers support source cropping,
cell-relative offsets, scaling, deletion and z-order below cell backgrounds,
below text or above text. Scrolling follows Ghostty's placement pins; images
are clipped to the grid. Clear-screen, reset and delete commands remove the
corresponding placements. Sixel is unsupported. Ghostty 0.8 exposes virtual
placement metadata but no resolved Unicode-placeholder cell geometry, so
virtual placements are listed by peek and omitted by the renderer.

Stored image pixels are capped at 64 MiB per terminal, split into 32 MiB for
each primary/alternate screen to bound their combined storage. Ghostty enforces
the budget and evicts/rejects images as required. Inline transfers always use
the protocol path. File and shared-memory media are disabled; temporary-file
media retain the native disabled default. No terminal escape can enable them.
The 0.8 Rust temporary-file boolean wrappers do not match the pinned native
directory-string ABI and are deliberately unused. No image file is read or
deleted through the protocol, including files outside a worktree or temp dir.

The daemon's headless Ghostty model retains live images and placements;
`peek --json` exposes their metadata. New viewers receive visible placements
whose origins are on the active screen. Wholly off-screen and partially
scrolled-off origins are not reconstructed in a new viewer's text replay;
already connected viewers retain images while scrolling. Hibernate snapshots
retain text and omit image pixels and placements. Waking restores the text;
the resumed program redraws images.

`treadle cua screenshot --show` prints the capture in the calling terminal as
chunked inline Kitty PNG data, then prints its path. It uses the image returned
by the capture request and never asks the terminal to read the saved file.
Without `--show`, screenshot output remains the path alone.

## Sessions, progress and hibernate

Every Codex launch and resume adds `-c check_for_update_on_startup=false`.
Every Claude agent receives `DISABLE_AUTOUPDATER=1`. These apply to automatic,
manual and root agents, only in their child process; user configuration files
and standalone CLI sessions are untouched. Smith has no confirmed equivalent.

`treadle dispatch <task>` (including `root`) resumes a recorded session when
its CLI has exited, preserving its saved launch recipe and conversation.
`--fresh` / `fresh:true` starts a new conversation. Changing the agent, profile
or workspace explicitly selects a new launch. Resumes retain worktree identity
validation and settled-task/capacity checks. A known update-exit message, such
as `Please restart Codex`, schedules an automatic same-session restart.
`auto_restart_after_update` defaults true; the last attempt is persisted and
limits attempts to one per task/root per ten minutes, including failed starts.
Unknown sessions, stopped/hibernated/settled runs and shutdown never restart
automatically. Clean exits without a restart message stay exited for dispatch.

### Explicit CLI maintenance

`treadle agents versions [--json]` reads every installed registry adapter in
catalog order, excluding Shell, with its command's `--version`. Latest versions
use each adapter's `update.version` argument array. Built-in checks use npm
for Codex, Claude, pi and Grok,
cached for six hours under `$TREADLE_HOME/agent-updates` (default
`~/.treadle/agent-updates`). Claude's available `update` command also installs,
so latest-version checks use the registry instead. Smith's latest version is
reported unknown. Records include `agent`, `installed`, `latest`,
`latest_source`, `checked_at`, `cached` and an optional `error`.

`treadle agents update <agent> [--hibernate]` is the only update trigger.
It runs the adapter's `update.run` recipe exactly once and
returns the updater output or its failure. A shared filesystem lock serializes
updaters across project daemons and agent types; a competing request returns
**409**, rather than scheduling another install. Per-agent shared locks on
launch, wake and input prevent new turns while that CLI is being updated.
Automatic text delivery defers while maintenance holds that lock.

Launching an adapter with an update recipe registers its daemon under that same maintenance
directory. Update requests query live activity in all registered daemons,
including root and manual agents, and report busy project/task ids with **409**.
Unreachable live peers fail closed. With `--hibernate`, resumable live agents
are closed first, including paused agents, regardless of the normal hibernate
mode. Unknown sessions and compaction prevent that conversion. The agents stay
hibernated; their next wake resumes the saved session using the new executable.
Each successful update records its time. Even without `--hibernate`, a paused
process that predates that update is closed and relaunched on its saved session
when woken, instead of continuing the old executable in place.
Updates do not coordinate independently launched CLI processes outside Treadle.
No daemon timer installs updates. The maintenance HTTP `:agent` accepts registry
names; updating an adapter without a recipe refuses without launching a command.

### Session discovery and activity

Claude, pi and Grok dispatch create a UUID. Claude and pi pass `--session-id`;
Grok passes `-s`. Pi also uses `--session-id` on wake; Claude and Grok use
`--resume`. Configured assigned sessions use
their launch/resume templates; created sessions run a command and require exactly
one captured id. Native Codex and Smith
ids are discovered after launch; `session` is null while discovery is pending.
Codex discovery reads only the first session_meta record in dated rollout files,
matching cwd to the worktree. Smith discovery parses the tab-separated output of
`smith sessions list --project <worktree>`. Both exclude ids observed before
launch and accept only a single unambiguous new id. Codex subagent and internal
threads are excluded. Discovery never uses a global
`--last` session and never reads conversation bodies. Multiple independent
agents launched simultaneously outside Treadle in the same worktree remain an
identity ambiguity; Treadle owns only one agent PTY per task.

Every hook or step event updates `last_progress_at`. The 500ms monitor also
updates it when a hash of the visible screen changes, after replacing every
run of ASCII digits with a single marker. Timer-only redraws are not progress.
`stuck` requires underlying working status, no progress for `stuck_after_min`,
and no active compaction. Waiting and idle agents are never stuck. A value of
zero disables the corresponding stuck or auto-hibernate timer.

A resumed Claude session starts with reported activity Idle until a hook
reports actual work or a need for input. For agents without a hook state, the
output heuristic ignores redraw/echo output for about 1.5 seconds after viewer
input or focus events, using the same suppression window as terminal resizes.
Sustained output after that window can mark the agent Working; authoritative
hook states still take precedence except that a visible busy indicator beats Idle.

A Working hook is reconciled against the visible screen using the adapter's
`busy` patterns. The embedded Claude/Codex pattern matches `esc to interrupt`;
Smith includes its equivalent busy line and compact interrupt hints. If the indicator is absent
and both output and the last Working hook have been quiet for 3 seconds, the
daemon reports Idle and resets the stored hook state to Idle. This covers Esc
interruptions and API errors that do not emit Stop, while allowing redraw gaps
and the first busy frame after a new hook. A visible busy indicator reports
Working even after an Idle hook or without a hook. Explicit Waiting hooks and
on-screen input dialogs retain priority. Stuck detection runs on the
corrected status, so a quiet idle composer cannot become stuck.

Hibernate requires a running agent and a known session (otherwise 409); shells
have no resumable session. `hibernate` selects `pause` (default), `close`, or
`off`. Off disables automatic hibernation; manual Hibernate uses close.
Pause is allowed only with corrected Idle status, quiet output for 1.5 seconds,
no busy indicator, and no trust/approval dialog. It sends SIGSTOP to the PTY
child's process group (`getpgid`/`killpg`), retaining memory and the live terminal
with its real scrollback/selection. Status and activity_status are `hibernated`
with `paused:true`, taking priority over hooks, heuristics and completed steps.
An agent asking the human remains Waiting. Manual Hibernate of a working
agent keeps the existing close behavior. Compacting agents still return 409.

Close atomically writes `.treadle/snapshot.bin` (owners/root) or
`snapshot-<id>.bin` (guests) in the worktree, then gracefully stops and waits for
exit. Guests never fall back to the owner's snapshot, including in the
app's local dimension lookup. `saved_screen:false` produces “No saved screen.
Type to resume.” over a functional frozen WebSocket, rather than a 404/blank pane.
Each saved screen is one TREADLE2 file shared by the daemon and app. Its envelope
stores dimensions, a portable VT screen export, Ghostty's CRC-protected native
`snapshot::encode_to` payload and retained alternate-screen paints. Both readers
validate the same current envelope and native data. Unsupported or corrupt files
fail decoding; there is no companion file or format fallback.

The portable export includes palette, visual modes, scrolling region, tabstops,
working directory, cursor, style, hyperlink, protection and charset state.
Native data preserves colors, both screen buffers and any scrollback the
snapshot holds; hosted agent snapshots hold none. Input modes
listed above are cleared, including inactive-screen Kitty stacks, and unfinished
parser input is cancelled. The woken program enables the input modes it needs.
The daemon replaces each snapshot atomically. Viewers receive VT bytes; native
snapshot data stays in the saved file.

A hosted agent's saved screen contains its live grids only. Its in-memory
scrollback (about 1 MiB) is not saved, because the agent CLI keeps the
conversation. New previews retain the active screen and visual modes.
Alternate paints/spinners retained by the daemon are deduplicated; normal
Ghostty history preserves duplicate lines. Terminal history is not a complete
native conversation export.
The worktree, branch,
steps, profile, launch arguments and session remain. Extra shells keep running.
Settled tasks retain their done/exited rule. Repeated hibernate is harmless;
changing pause to close converts paused agents at their next ticker check.

Wake requires a hibernated run with a known session (otherwise 409); a settled
task must first be unsettled. Paused runs receive SIGCONT and return to Idle
without relaunching. Closed runs use `claude --resume <id>`,
`codex resume <id>` or `smith --resume <id>`, the saved launch recipe and the
current allow_yolo gate. No kickoff is typed or passed. It restores the saved
terminal until the new agent redraws. `treadle hibernate <task>` and
`treadle wake <task>` mirror these endpoints, including `root`.

### Wake on interaction

Terminal WebSocket input and `POST /api/tasks/:id/input` also wake a hibernated
agent with a known session, including root. Resume is serialized by the same
lifecycle lock as explicit wake; a guest also takes its owner's lock, so owner
settle cannot race an input-triggered resume. Concurrent HTTP requests and
viewers share one bounded FIFO and one delivery worker. Input arriving after
the process starts but before delivery is ready joins that same queue.
For a paused process, the existing viewer-noise filter is applied before CONT;
human input is delivered immediately after continuing, without the closed-wake
readiness delay. Resizes update its PTY without continuing it; SIGWINCH takes
effect on CONT. Every stop/kill/settle/shutdown/close conversion continues a
paused group before sending interrupt bytes or termination signals.

The pending input cap is 4096 bytes, including requested Enter bytes. An HTTP
chunk that would overflow returns 413 without adding it; an overflowing
WebSocket chunk is ignored. Complete chunks are kept, so UTF-8 text is not
cut mid-character. After a new visible screen is stable for about 1.5 seconds
(ignoring digit-only redraws), input is delivered in order, once. There is a
20-second readiness fallback, which never bypasses a blocking dialog.
HTTP `enter:true` retains its separate delayed
Enter; WebSocket data remains raw keystrokes. No new kickoff is sent.

Settled tasks never auto-wake: their WebSocket input is ignored, and HTTP input
returns 409 with a message to unsettle first. Resize does not wake anything.
Without a session id, frozen input stays ignored and HTTP keeps its ordinary
terminal/not-found behavior. Stop, settle, hibernate or a fresh dispatch cancels
pending input; workers from an older wake cannot consume a later wake's queue.

Unless the mode is off, auto-hibernate checks finished tasks (at least one step, all done), underlying
idle status, and elapsed time since progress. It excludes waiting, working,
stuck and compacting agents, unknown sessions, and Default agents unless
`hibernate_root` is true. For root, finished means all board steps are done.
The check runs in the ticker and is rechecked under the task's lifecycle lock
before stopping anything.
Passed-review worker release is a separate ticker check controlled by
`review.hibernate_on_pass`; it does not wait for the idle timer above.

SIGINT/SIGTERM shutdown snapshots every live agent (continuing paused groups
first), marks known sessions resumable, and then stops PTYs under lifecycle
locks. At startup, previously running/paused records with known sessions become
closed hibernated runs; naturally exited sessions do not. Root's run is persisted
in `.treadle/root.json`. No PTY survives shutdown. A prepared update detach is
not shutdown: it skips this path and leaves hosted PTYs running.
One TERM or a lease `shutdown_now` is sufficient even with the queue and
refresher active. The server allows eight seconds for project cleanup, then
kills remaining process groups and exits within ten seconds. The exit record
is written when shutdown begins, before tenants close, so a hung close cannot
delay it. Headless
`--no-lease` servers continue to ignore lease release and expiry.

Only pause mode proactively restores closed sessions, newest activity first,
at most `restore_limit` total and two concurrently. Root and Default guests
participate regardless of the automatic root timer toggle. Settled/stopped
tasks, shells, unknown sessions and reviewers with delivered verdicts are
excluded. Restores use bare native resume flags, no brief or kickoff, even
for automatic tasks. A visible screen quiet for 1.5 seconds without a busy
indicator is paused; trust/approval dialogs stay Waiting. An early exit or
20-second readiness timeout leaves the agent closed with its saved screen and
logs the reason. User wake/stop/dispatch serialize with restoration; shutdown
cancels outstanding restores. Finished reviewers retain their saved screen after
restart; they follow project hibernation while live unless close-after-verdict is enabled.
A launch awaiting PTY registration reports Starting and stays listed, avoiding
transient Exited views and tab removal during dispatch/add-agent.

See [hibernation.md](hibernation.md) for decisions and verification limits.

Codex's shared app-server is never killed or restarted. The installed CLI has
no safe standalone operation to unload only one thread: archive also touches
spawned descendants. Treadle leaves the thread loaded after stopping its TUI;
the app-server may unload it later when it has no subscribers. This limitation
is reported in the adapter findings rather than silently archiving sessions.

### Terminal viewer effects

Only the terminal's owning Ghostty model answers terminal queries: the PTY
host's for agents, shells and Run tabs, and the server's for direct checks.
App viewer engines
discard their generated PTY replies; server input still drops viewer replies
as a second guard. Human input continues normally. Live output still reaches
the viewer parser: OSC 52 writes the app clipboard, bell rings in the app,
title and pwd update terminal metadata/tab tooltips, and desktop notifications
use the app notification delivery path. Effects publish even without paint
credit. Saved/replayed snapshots do not repeat clipboard writes or bells.

## Remote v1

This section freezes the interface for the native iPhone client and Mac Remote
access settings. Implementation evidence is recorded separately below.
The approved Lean v1 decisions in
[the mobile plan](research/mobile-app.md#lean-v1-decisions-approved) govern it.
The legacy `--tcp` authentication and local APIs above remain separate. In
particular, their query/subprotocol token support does not apply here.
Shared examples and the handler map are in [mobile fixtures](mobile/README.md).
The [I4 delivery record](#i4-delivery-record) records implementation evidence
and limits separately from this interface definition.

### Listener, scope and allowlist

Remote access is off by default. Enabling it starts a second router in the
existing machine process. The daemon terminates TLS itself and binds **only to
this Mac's own Tailscale IPv4 address and the port** (default 57420,
configurable locally). There is no loopback phone listener, wildcard, `::`,
IPv6, LAN, public or cleartext listener, and no HTTP redirect. Bind failure is
visible. Treadle never runs `tailscale serve` or changes Tailscale
configuration. This replaces the unshipped Serve design outright: versions stay
1, with no Serve mode, negotiation or migration. Do not mount the legacy router
or its static fallback.

**Address.** The daemon reads read-only `tailscale status --json`. The address
is usable when `BackendState` is `"Running"` and `Self.TailscaleIPs` has an
IPv4 in `100.64.0.0/10` outside the reserved `100.100.0.0/24`,
`100.100.100.0/24` and `100.115.92.0/23`. The user never types it. Re-read
status every 10 s while enabled, and again before creating a probe or pairing.
When the address is lost, stop the listener, close remote sockets, release
phone control and invalidate probes, pairings and verification. Device records
stay valid, and the listener restarts by itself when an address returns.
A *different* returned address is an identity change (see Local management
plane). Accept TCP only from a `100.64.0.0/10` peer address. Close any other
connection right after accept, before reading the TLS ClientHello.

**Certificate and pin.** On first enable the daemon generates an ECDSA P-256
key and a self-signed X.509 v3 certificate signed with ecdsa-with-SHA256, valid
until `9999-12-31T23:59:59Z`. The TLS server allows TLS 1.2 and 1.3 with ECDHE
suites only, ALPN `http/1.1` only, no client certificates, and no SNI
requirement (IP origins send none). The iPhone app uses `NSAllowsArbitraryLoads`
so ATS system trust does not override pin-only verification. Core still permits
only HTTPS/WSS to the pinned origin, with no HTTP fallback. The pin
`tls_spki_sha256` is the unpadded base64url
SHA-256 of the certificate's DER SubjectPublicKeyInfo (43 characters). Clients
check only that pin: no system trust, chain, hostname, SAN or validity check.
Reissuing a certificate for the same key keeps the pin. The key changes only
when the stored key is missing or unreadable at enable or listener start; the
daemon then generates a new one (an identity change). v1 has no rotate or reset
action.

Store `{enabled,port,machine_id,advertised_address}` in
`$TREADLE_HOME/remote/config.json`, with the PEM files `tls-key.pem` and
`tls-cert.pem` beside it (directory 0700, files 0600, outside project config).
`advertised_address` is the last address the listener served, or null. The
machine UUID is stable and random. The origin is always
`https://<tailscale address>:<port>`; never derive it from Host/Forwarded
headers.

Listener enable/disable is live and independent of agent PTYs and the private
Unix socket. The Mac retains its app lease. Phones never acquire/renew/release
`/api/lease` and do not keep the Mac awake or the daemon alive after app quit.
Disable closes remote event/terminal sockets, releases phone control and
invalidates unused QRs/probes, retaining paired device records and the
TLS key. Re-enable requires endpoint verification again. It does not resume
abandoned input.

Each paired device has the disclosed scope
`{"projects":"all_open","actions":["needs","approvals","merge","terminal"]}`.
This includes terminal typing that can execute code. Only currently open
tenants are authorized; closing a tenant removes its records and terminates its
streams/writes. A subsequently reopened tenant is included. A project selector
narrows reads, not the credential's authority. Project IDs are the existing
16-hex tenant IDs; task/shell IDs are project-local, including `root`.

The following is the complete remote method/path allowlist. `:id`, `:target`
and `:sid` are single percent-encoded ID segments, never paths. Methods not
listed return 404 `route_not_allowed`, without a local router fallback.

| Method | Remote path | Authentication / routing |
| --- | --- | --- |
| POST | `/api/remote/v1/pair` | QR secret in JSON; bootstrap only |
| GET | `/api/remote/v1/probe` | One-use probe bearer; machine ID only |
| GET | `/api/remote/v1/session` | Device bearer; machine-scoped |
| GET | `/api/remote/v1/snapshot` | Device bearer; optional `projects` selector |
| GET (WS) | `/api/remote/v1/events` | Device bearer; `since`, optional `projects` |
| POST | `/api/remote/v1/actions` | Device bearer; project in envelope |
| GET | `/api/remote/v1/actions/:request_id` | Device bearer; only that device's result |
| GET | `/api/remote/v1/tasks/:id/log` | Device bearer; project-qualified |
| GET, POST, DELETE | `/api/remote/v1/terminals/:target/control` | Device bearer; project-qualified |
| POST | `/api/remote/v1/terminals/:target/attachments` | Raw PNG/JPEG image; device bearer, project-qualified, selected terminal controller only |
| GET | `/api/tasks/:id`, `/api/tasks/:id/report`, `/api/tasks/:id/diff`, `/api/tasks/:id/file` | Existing detail handlers; project-qualified |
| GET | `/api/tasks/:id/plan` | Pending plan documents and inspected task context; project-qualified, read-only |
| GET | `/api/tasks/:id/merge`, `/api/tasks/:id/merge/preview`, `/api/tasks/:id/check-slot`, `/api/merges` | Existing merge/check reads; project-qualified |
| GET | `/api/terminals`, `/api/terminals/:target/screen`, `/api/tasks/:id/evidence` | Existing terminal/evidence reads; project-qualified |
| POST | `/api/terminals/:target/input` | Guarded human named-key/paste input; project-qualified |
| GET (WS) | `/api/tasks/:id/term`, `/api/shells/:sid/term` | Guarded existing VT streams; project-qualified |

Project-qualified routes require `X-Treadle-Project: <id>`, or the existing
`/p/<id>/api/...` form with the same allowlist after normalization. If both
identify different projects, return 400 `invalid_request`; no implicit cwd or
first-tenant selection. The action envelope is authoritative for its project;
an optional routing header/prefix must agree. Snapshot/session/event/pair/probe
routes have no tenant header; reject one rather than silently changing scope.
Missing, closed or unauthorized project/task/terminal IDs return 404
`not_found`. All aliases must pass the same authorization and route filter.

No remote `/api/state`, machine `/api/server` or `/api/projects`, config,
project open/close, lease, task creation/dispatch, agent updates, pruning,
computer-use, arbitrary file/evidence paths, terminal reset, direct
plan/review/merge/tell mutation or shell creation/deletion is mounted. Board
and project summaries come from the remote snapshot. All task mutations below
go through the revision-guarded action dispatcher. Existing read payloads stay
as documented elsewhere, with these remote bounds: screen `lines` 1..200
(default 40), `scrollback` 0..10000; diff JSON at most 1 MiB; other detail JSON
at most 2 MiB. Reject oversized detail with 413 `detail_too_large`, never return
silently partial approval evidence. Existing diff ETag/304 and file confinement
still apply; active-worktree arbitrary file browsing remains unavailable.
Evidence listing does not authorize fetching its local filesystem paths.

#### Plan document read

`GET /api/tasks/:id/plan` returns `{task: Task & {remote_context: ActionContext},
documents: {path: string, body: string, error: string | null}[]}`. It requires
the same device bearer and open-project access as task detail, including the
`/p/<project>/api/tasks/:id/plan` alias. It accepts no query parameters or
caller-supplied file paths. A missing task/project returns 404 `not_found`;
a settled task or a plan no longer pending returns 409 `plan_unavailable`.
The response uses `Cache-Control: no-store`.

Only the submitted document paths (or the canonical legacy-plan selection)
are read, in their submitted order, from the task worktree. Reads reject path
traversal, symlinks and nonregular files. Each UTF-8 body is limited to 262144
bytes (256 KiB), with 1048576 bytes (1 MiB) across all successful bodies.
Limits include the boundary; a document that exceeds either limit has an
empty body and `error:"document_too_large"` or `error:"plan_too_large"`.
Missing, unreadable, invalid UTF-8 or unconfined documents have an empty body
and `error:"document_unavailable"`. An omitted body never represents a partial
document. The 2 MiB encoded detail-response limit still applies, returning
413 `detail_too_large` if metadata/JSON encoding exceeds it.

The task's plan revision and `task.remote_context.plan_revision` fingerprint
the exact document snapshot, notes and proposed steps returned by this read.
The remote revision is opaque and epoch-bound; it need not equal the local
`task.plan.revision` token. Clients use the returned `task.remote_context`
for both plan actions, never a context from a separate task read. Missing or
oversized documents also set canonical `task.plan.unavailable` and block
decisions. The phone displays the document error beside the document and
offers refresh. The daemon rechecks the inspected context under the lifecycle
lock; a changed document, proposal or lifecycle returns 409 `stale_context`
with no decision side effects. Direct plan POST routes remain unavailable.
Examples are in [plan fixtures](mobile/plans/exchanges.json).

### Local management plane

These routes exist **only on the private Unix socket**, with no project header.
They are absent from both the remote and legacy TCP routers. All return JSON;
successful DELETE returns 200 `{}`. Unknown body/query fields are rejected.

| Method | Local path | Request and response |
| --- | --- | --- |
| GET | `/api/remote/settings` | `RemoteSettings` |
| PATCH | `/api/remote/settings` | `{enabled?,port?}`; returns observed `RemoteSettings` |
| POST | `/api/remote/probes` | `{}`; returns `{probe_id,bearer,expires_at}` (10 s, one use) |
| POST | `/api/remote/probes/:probe_id/complete` | `{}`; daemon connects to the advertised origin with the pin; returns `RemoteSettings` |
| POST | `/api/remote/pairings` | `{}`; returns `{pairing_id,qr}`; one live QR |
| GET | `/api/remote/pairings/:pairing_id` | Local `{pairing_id,state:"qr"|"paired",expires_at,device_id,device_name}`; device fields nullable before pairing; no secret/token |
| DELETE | `/api/remote/pairings/:pairing_id` | Cancel QR; invalidates its secret |
| GET | `/api/remote/devices` | `{devices: RemoteDevice[]}`; no digests or tokens |
| DELETE | `/api/remote/devices/:device_id` | Persist revocation, cancel pending writes and close sockets before returning |
| GET | `/api/remote/audit?offset=0&limit=100` | Bounded complete JSONL records: `{records,next_offset,eof}`; max 100 records/64 KiB |

```ts
type RemoteSettings = {
  enabled: boolean; port: number; machine_id: string;
  tailscale_address: string | null; // observed usable IPv4, dotted decimal
  origin: string | null;            // read-only: https://<tailscale_address>:<port>
  tls_spki_sha256: string | null;   // null until first enable creates the key
  listener: "off" | "listening" | "failed";
  availability: "off" | "tailscale_not_connected" | "listener_failed"
    | "listening_not_verified" | "available";
  verified_at: number | null; error: string | null;
};
```

Availability is derived in this order: `off` when not enabled;
`tailscale_not_connected` when enabled with no usable address (listener `off`);
`listener_failed` when the bind failed; `listening_not_verified` while listening
without verification; `available` after a successful self-probe. The daemon
reports `tailscale_address` only together with its bind result. Never label an
enabled toggle Available without verification. `error` is display text that Mac
settings show as-is.

Port is 1..65535. PATCH accepts only `{enabled?,port?}`; any other field,
including `origin`, an address or a pin, is 400 `invalid_request`. Validate the
whole candidate configuration before saving. Enabling without a usable address
saves the flag and returns 200 with `tailscale_not_connected`. If key generation
or saving fails, return 500 `internal_error` and save nothing. A bind failure
returns 503 `listener_failed`, and Settings GET keeps that observed state.

**Identity change.** The phone's identity of this Mac is the origin (address
and port) plus the pin. Changing the port, observing a different address than
`advertised_address`, or replacing the key follows today's origin-change rule.
Invalidate probes, pairings and verification. Close remote sockets and release
control. Revoke all device credentials and persist that. Then restart the
listener. Revoke before advertising the new identity. After an address or key
change, `error` is `"Tailscale address changed. Pair iPhones again."` or
`"TLS key changed. Pair iPhones again."` until the next successful self-probe.
Losing the address and getting the same one back is not an identity change.

Probe creation requires availability `listening_not_verified` or `available`,
otherwise 409 `remote_not_ready`. Completion re-reads Tailscale status and
requires the same address the listener serves. It uses the in-memory bearer
itself and ignores caller-supplied destinations/results. It connects over TCP to
the advertised origin and accepts the server by the stored pin alone, with no
system trust, proxy or redirect. It requires the response
`{version:1,machine_id,probe_id}` from `/api/remote/v1/probe`. Any failure sets
`error` to `"TLS self-check failed."` and returns 502 `probe_failed`. The probe
bearer grants no session, board or action access. Completion verifies Mac
self-access, not phone reachability. Verification expires after 5 minutes for
creating a new QR; re-probe then. Existing paired sessions do not need periodic
self-probes.

`RemoteDevice` is `{device_id,name,scope,created_at,last_seen_at,revoked_at}`;
the last two times can be null. Scope has the object above. Device bearer
digests and records are machine-owned private data (directory 0700, files
0600). Deleting an already revoked device is idempotent; unknown ID is 404.

### Pairing and authentication

QR JSON is exactly
`{version:1,origin,machine_id,secret,expires_at,tls_spki_sha256}`. Origin is
`https://<IPv4>:<port>`: a dotted-decimal address in `100.64.0.0/10` outside the
reserved ranges above, an explicit port, no user-info, path (not even `/` in the
serialized value), query or fragment; DNS names and IPv6 are invalid. The pin
is 43 base64url characters. The phone displays the origin before connecting and
confirms Mac name from the pairing response. Reject unsupported versions,
invalid origins or pins, redirects, TLS failures and changed machine identity.

Every phone HTTPS request and WSS upgrade, from the first pair POST on, accepts
the server only when the leaf certificate's SPKI SHA-256 equals the QR or stored
pin: no system trust, hostname check or fallback. A mismatch cancels the
handshake before any secret or bearer is sent; it has no HTTP status. The phone
shows connection state `identity_changed`, "Mac identity changed. Pair again.",
never retries over HTTP, another origin or system trust, and keeps the stored
credential until the user pairs again or forgets the Mac. Machine/device IDs
are random UUIDs. The QR secret, probe bearer and durable device bearer are
independently random 256-bit values encoded as unpadded base64url (43 characters).

1. Local pairing creation requires availability `available` and fresh
   verification; otherwise 409 `remote_not_ready`. It allocates a pairing UUID
   and a single-use QR valid for 120 s. Closing the Mac pane cancels an unused
   QR. Keep the QR secret only in memory; never log it or include project
   data/commands in the QR. Only Tailscale peers may submit it.
2. Phone POST `/api/remote/v1/pair` sends
   `{version:1,machine_id,secret,device_name}` over the QR-pinned connection.
   Name is trimmed, 1..80 Unicode characters, without control characters.
   Validate version/machine/secret and expiry, persist the device record and
   bearer digest, and consume the QR atomically. Return 200
   `{version:1,machine_id,machine_name,device_id,token,created_at,scope}` once.
   The raw bearer is never persisted on the Mac. The phone stores the pin and
   credential together in Keychain, then connects with the device bearer.
3. Local status returns
   `{pairing_id,state:"qr"|"paired",expires_at,device_id,device_name}`.
   Device fields are null in `qr` and identify the connected phone in `paired`.
   Paired status remains observable after the original QR deadline, until
   canceled, replaced or invalidated. The device appears in the local device
   list and a `pair` / `accepted` audit record is appended. The Mac shows each
   connected device and offers Remove through device revocation.
4. Cancellation, expiry or restart destroys unused QR authority. A correctly
   addressed expired QR returns 410 `pairing_expired`; canceled local status
   returns 410 `pairing_rejected`. Unknown, canceled or reused QR secrets return
   401 `invalid_pairing`. A lost 200 response requires scanning a new QR;
   credentials are never redelivered. The orphan device can be removed on the
   Mac. Pairing responses, including errors, use `Cache-Control: no-store`.

Allow one live QR per machine, at most 10 bootstrap attempts per QR lifetime
and at most 30 bootstrap requests per minute machine-wide. Excess returns 429
`rate_limited` with integer `Retry-After`. Creating a second live QR returns
409 `pairing_busy`; cancel first. After pairing, a new QR can be created.
These are basic caps, not a source-IP trust/rate matrix.

All paired HTTP requests and **WebSocket upgrades** require exactly
`Authorization: Bearer <device-token>`. Probe credentials work only
on their specified endpoint. A supplied `token` query parameter or any
`Sec-WebSocket-Protocol` value is 400 `invalid_auth_transport`, even if a valid
header is also present. Never place secrets in URLs/subprotocols. Any Origin
header is 403 `origin_not_allowed`; v1 is a native client. Missing, wrong or
revoked device tokens return 401 `unauthorized`. Use constant-time digest
comparison. No endpoint redirects a credential-bearing request.

Store the phone credential in Keychain as
`kSecAttrAccessibleWhenUnlockedThisDeviceOnly`, synchronization off, keyed by
machine/device ID, with the origin and `tls_spki_sha256` in the same item.
Forget Mac deletes it; nonsecret display preferences can live outside Keychain.
A changed origin (address or port), machine ID or pin requires pairing.
Revocation commits before success, cancels actions not yet performed, closes
that device's event/terminal sockets with code 4001 and releases control.
Recheck revocation/scope immediately before every queued write, including a
delayed Enter. Already performed input/git work cannot be undone; cancellation
reports the canonical result rather than claiming rollback.

Cap each device at 120 authenticated HTTP requests per rolling 60 s (upgrades
count), one event socket and one selected terminal socket. Excess returns 429
`rate_limited` or `connection_limit`, with `Retry-After`. HTTP JSON requests
are at most 64 KiB; terminal input messages are at most 64 KiB of UTF-8 bytes.
The existing waking-agent FIFO remains 4096 bytes; rejecting an overflowing
chunk never partially enqueues it. Fixed bounds apply before allocation.

### Session, snapshot and event records

Times below are Unix milliseconds, JSON keys snake_case. Required nullable
fields are present as null. Remote v1 is additive only: servers may add response
fields, advertised action names, scope actions, event types and status values.
Clients ignore unknown response fields, advertised action names and extra scope
actions, skip unknown event types without interrupting the stream, and display
unknown status values neutrally. An all-open v1 device scope must still include
`needs`, `approvals`, `merge` and `terminal`. Clients send only action kinds they
understand. Removing a field or value, or changing its meaning, requires v2.
Clients reject unsupported `version`, including on snapshot and ready events;
requests reject unknown fields/action kinds. Revision strings and IDs are
opaque, case-sensitive and never synthesized by clients. SHA fields are full
Git object IDs or null for non-Git/no-head contexts.

`GET /api/remote/v1/session` returns:

```ts
type RemoteScope = { projects: "all_open"; actions: string[] }; // includes needs, approvals, merge, terminal
type RemoteSession = {
  version: 1; machine_id: string; machine_name: string; origin: string;
  build_id: string; device: RemoteDevice;
  capabilities: {
    actions: string[]; terminal: boolean; logs: boolean; // known names are RemoteActionKind
    notifications: { direct_foreground: true; relay: false };
  };
  limits: { http_per_minute: 120; event_connections: 1; terminal_connections: 1;
    input_bytes: 65536; snapshot_bytes: 8388608; log_bytes: 65536 };
};
type RemoteCursor = { epoch: string; seq: number };
type ReadScope = { projects: "all_open" | string[] }; // normalized, sorted unique IDs
type ActionContext = {
  task_revision: string; run_id: string | null; need_id: string | null;
  plan_revision: string | null; review_revision: string | null;
  work_revision: string | null; head_sha: string | null; base_sha: string | null;
  preview_revision: string | null; merge_revision: string | null;
};
type RemoteProject = { project_id: string; name: string; git: boolean; progress: Progress };
type RemoteTask = {
  unseen: boolean; // attention differs from the last identity seen; never an acknowledgement
  last_progress_at: number | null; // Unix ms, rounded down to a whole minute; null before any progress
  project_id: string; id: string; title: string; label: string | null;
  chat_title?: string; // sanitized OSC 0/2 label for the task's current run; absent without a title
  workspace: string | null; branch: string | null; settled: boolean;
  status: TaskStatus; activity_status: TaskStatus; phase: string;
  workspace_status: WorkspaceStatus; // full canonical src/workspace_status.rs payload
  progress: Progress; steps: Step[]; has_terminal: boolean;
  context: ActionContext;
  plan: { required: boolean; state: "planning" | "pending" | "approved" };
  review: { state: "running" | "passed" | "changes" | "failed";
    summary: string | null; requested_at: number; finished_at: number | null } | null;
  merge: { key: string; position: number | null; reason: string | null;
    when_ready: boolean; settle: boolean };
  check: { state: "running" | "passed" | "failed"; command: string;
    log_available: boolean } | null;
};
type RemoteNeed = {
  project_id: string; task_id: string; workspace_id: string;
  need_id: string; run_id: string | null;
  since?: number; // Unix ms, shared with Task.need_since; stable for this need_id
  kind: "reply" | "permission" | "selection" | "unsupported" | "approve_plan" |
    "review" | "no_plan" | "stuck" | "setup_failed" | "blocked" | "merge_held";
  prompt: string; text_reply: boolean;
  options: { option_id: string; label: string;
    semantic: "approve_once" | "approve_session" | "deny" | "select" | "open_terminal";
    action: "answer_need" | null }[];
};

The daemon observes needs even without a connected client. `since` is the first
observation of the current `need_id` in Unix milliseconds, shared with
`Task.need_since` on `/api/state`. Polling does not restart it. A Codex reply
uses the session log's original question timestamp when available. A new need
identity starts a new age; answering or clearing a need removes its timestamp.

`Task.unseen` and `RemoteTask.unseen` compare the current attention identity
with the identity last seen by the human. Attention includes a current need,
a completed review revision, a held/failed merge revision, or finished work
ready for the human. Ordinary working, idle and settled tasks have no unseen
attention. Missing stored seen values make only current attention unseen.
Both need and seen identities live in the existing board store and survive
daemon restarts, without migration.

The local `POST /api/tasks/{id}/seen` requires the displayed `attention_id` and
`seen:true` to acknowledge it, or `seen:false` to mark it unseen again. A changed
identity returns 409 and is never acknowledged by an old request. The Mac sends
acknowledgements for the selected workspace's members after one continuous
second selected in a frontmost Treadle window. Quick navigation and background
windows do not count. The workspace menu offers “Mark as unseen”. The required
remote field is available for future iPhone UI; it does not change remote
actions or implicitly acknowledge anything.

`RemoteTask.last_progress_at` is the task's `last_progress_at` rounded down to
a whole minute, in Unix milliseconds, or `null` when the task has never made
progress. Visible screen changes move the local value many times a second; the
minute rounding means routine output changes a remote task record at most once
a minute, so the change feed does not send a replacement for every redraw.
`/api/state` keeps the full-precision value. The remote field is required,
including when its value is `null`.

`RemoteTask.chat_title` is exactly the task's `/api/state` `chat_title`: the
sanitized OSC 0/2 label, capped at 80 characters and limited to the current run.
It is omitted when there is no title. A missing field can also mean an older
daemon; clients treat both cases the same. Changed title words send one task
replacement; unchanged titles send none, including spinner-only changes removed
by the sanitizer. The title is a display label, never a command, path or identity.

The additive local `Task.last_seen_at` exposes `Attention.seen_at` in Unix
milliseconds. An accepted `seen:true` request records that time; `seen:false`
retains it. Missing metadata stays absent. This timestamp does not participate
in attention identity, unseen comparison, dwell timing or acknowledgement.

On Mac, Cmd-Shift-U and View > Next Needing You select the next workspace in
the current window's open projects, then focus its source agent tab. Ordering
is blocked on the human (reply, stuck, plan approval, setup failed), held/failed
merges, review results, then other unseen finished work; each group is oldest
first. A workspace appears once, using its highest-priority source. Pressing
the key advances and wraps; polling never advances. Seen unresolved needs stay
eligible. If no items remain, the status bar says “Nothing needs you” for three
seconds without a popup.
type TerminalControl = {
  controller: { kind: "mac" } | { kind: "device"; device_id: string; name: string } | null;
  idle_deadline: number | null; size: { rows: number; cols: number };
};
type RemoteTerminal = {
  project_id: string; id: string; workspace_id: string; kind: "agent" | "shell";
  title: string; status: string; run_id: string; saved_screen: boolean;
  control: TerminalControl;
};
type RemoteSnapshot = {
  version: 1; machine_id: string; captured_at: number;
  scope: ReadScope; cursor: RemoteCursor;
  projects: RemoteProject[]; tasks: RemoteTask[];
  needs: RemoteNeed[]; terminals: RemoteTerminal[];
};
```

`WorkspaceStatus` means the complete canonical serialized type, including
`agents`, `gate`, `merge`, `needs`, `source_task`, `key`, `name`, `detail`, and
`colour`. Its legacy `needs` value remains canonical; `RemoteNeed` is the new
action catalog linked by `context.need_id`. Do not infer status from steps,
phase, timers, or terminal text. Host and guest task records remain separate;
`workspace_status.source_task` and `RemoteNeed.task_id` route to the actual
agent. Emit a need once per `(project_id,need_id)`, not once per aggregate row.

Snapshot includes every root/unsettled task and any settled task still
referenced by the merge queue, all their canonical attention needs, and terminal
metadata. Settled history/report detail is lazy. No full task prompts, specs,
patches, evidence bodies, local filesystem paths or terminal exports are added
to these summaries. Do not truncate questions/options/steps silently. At
8 MiB return 413 `snapshot_too_large` with available project IDs in `details`;
the client must choose a narrower subscription. Never omit Needs you entries.
`?projects=<comma-separated-IDs>` on snapshot/events selects sorted unique open
projects; absent means `all_open`. No empty selector. The returned scope is
authoritative; persist it alongside the cursor. Switching scope requires a
fresh snapshot, not a cursor from another scope.

Capture canonical records and their cursor atomically against the replay ring;
there must be no subscribe gap. Use one machine sampler at most once per second
while subscribed, reading the existing canonical views (hooks may wake it
sooner). It may coalesce observations; it is not an exact history of terminal
transitions. A random epoch UUID changes on daemon restart or ring reset.
Sequence starts at 0 and increases by 1 for each change envelope, bounded by
2^53-1; rotate epoch before overflow. Query `since` is the URL-encoded
`<epoch>:<decimal-seq>` of the last completely applied envelope.

The event socket sends JSON text messages, with this closed union of types:

```ts
type RemoteEvent =
  | { type: "snapshot"; snapshot: RemoteSnapshot }
  | { type: "ready"; version: 1; machine_id: string; scope: ReadScope;
      from: RemoteCursor; head: RemoteCursor }
  | { type: "changes"; cursor: RemoteCursor; at: number;
      projects: RemoteProject[]; tasks: RemoteTask[]; needs: RemoteNeed[];
      terminals: RemoteTerminal[];
      removed: { entity: "project" | "task" | "need" | "terminal";
        project_id: string; id: string }[]; attention: AttentionEvent[] }
  | { type: "heartbeat"; at: number; cursor: RemoteCursor }
  | { type: "snapshot_required"; reason: "invalid_cursor" | "epoch_changed" |
      "cursor_expired" | "gap" | "slow_consumer" | "scope_changed";
      cursor: RemoteCursor };
```

Without `since`, the first message is a complete `snapshot`, then changes.
With a retained cursor, send `ready` (from = supplied cursor, head = current
ring head), replay strictly after `from` through `head`, then continue live.
`ready` is metadata and never advances the reducer. Each `changes` message
replaces whole keyed records, removes IDs, and commits its cursor atomically.
Project removal cascades its tasks/needs/terminals. Task removal removes needs
and agent terminals targeting that task; list any separately removed shells
explicitly. No envelope contains both removal and replacement of the same key.
Need removal IDs are need IDs; task/terminal removal IDs are their `id` fields.
Arrays are sets keyed by project and ID, not client display order. Merge queue
order comes from canonical task `merge.position`.

Global sequence continuity is preserved even for a narrowed scope: send empty
`changes` envelopes for changes outside it, with no foreign data/attention.
Ignore duplicate/older cursors in the same epoch. Any unexpected next sequence,
new epoch, mismatched scope or replay gap forces a fresh snapshot. Keep at most
five minutes, 1000 envelopes and 8 MiB of replay, evicting on any bound. An
unavailable cursor/slow reader gets `snapshot_required`, then close 4009; do not
silently skip to current state. A client detecting its own gap closes and
fetches snapshot. Heartbeat every 30 s carries the last delivered cursor and
does not increment it. Reconnect after 60 s without a server message, using
foreground jittered exponential backoff capped at 30 s; reset on network-path
change. HTTP 401 or socket 4001 stops retries and requires pairing.

### Need identities and guarded actions

The daemon owns `need_id`, `run_id`, revisions and option IDs. A run ID changes
when the target process/session is replaced; need ID changes on a new prompt,
option catalog or authorization context, not harmless repainting. Never reuse
old prompt IDs after restart. Recognized adapters supply exact labels and
opaque option IDs; clients send IDs unchanged and never map a label/index to
keystrokes. Re-read current screen, run and prompt under the lifecycle/input
lock immediately before encoding the adapter's answer. Unsupported or ambiguous
dialogs have `text_reply:false` and **only** an option labelled `Open terminal`,
semantic `open_terminal`, action null. That option navigates and cannot be POSTed
as an answer. Plan/review/merge needs use their dedicated detail/actions, with
an empty terminal option list. Text answers use guarded tell unless the adapter
explicitly supports a prompt-specific text answer.

```ts
type RemoteActionKind = "answer_need" | "tell" | "plan_approve" | "plan_send_back" |
  "review_verdict" | "merge" | "merge_when_ready" | "cancel" | "retry";
type RemoteAction = {
  request_id: string; // client-generated UUID, new for each deliberate authorization
  project_id: string; target: string; action: RemoteActionKind;
  expected: Partial<ActionContext>; body: object;
};
type RemoteActionResult =
  | { kind: "tell"; delivery: { state: "delivered" | "steered" | "queued" |
      "held" | "unverified" | "failed"; reason: string | null } }
  | { kind: "answer"; accepted: true }
  | { kind: "task"; task_id: string; task_revision: string }
  | { kind: "merge"; task_id: string; merge: RemoteTask["merge"] };
type RemoteActionOutcome = {
  request_id: string; project_id: string; target: string; action: RemoteActionKind;
  state: "pending" | "completed"; result: RemoteActionResult | null;
};
```

All expected fields in the following table are required, including explicit
null where the current value is null. Other expected fields are rejected. A
task revision fingerprints actionable lifecycle/ownership, not output, elapsed
time, CPU, cursor movement or other cosmetic sampler data. Plan revision covers
the submitted plan documents, notes and steps; work revision covers reviewed work-step generation
and content; review revision covers the current round/evidence/gate; preview
revision covers the exact preflight/readiness context; merge revision covers
queue authorization/attempt state. All are invalidated by an epoch change.
Detail GET task responses on the remote listener add `remote_context` with
the same `ActionContext`; merge-preview responses add it too, computed against
that preview. A client authorizes the context it actually inspected.

| Action | Required `expected` fields | Exact body | Canonical operation |
| --- | --- | --- | --- |
| `answer_need` | `task_revision,run_id,need_id` | Exactly one of `{option_id}` or `{text}` | New adapter-owned `answer_need`; text only if current `text_reply` allows it |
| `tell` | `task_revision,run_id,need_id` | `{text,now?:boolean,timeout?:integer}` | Existing `tell::tell`; need_id null means no current need |
| `plan_approve` | `task_revision,plan_revision` | `{}` | `plans::approve_with_agent` |
| `plan_send_back` | `task_revision,plan_revision` | `{note}` | `plans::send_back` |
| `review_verdict` | `task_revision,review_revision,work_revision,head_sha,base_sha` | `{verdict:"pass"|"changes",note?:string,comments?:{step?:string,evidence?:string,note:string}[]}` | Existing human `request_review` verdict path |
| `merge` | `task_revision,merge_revision,preview_revision,head_sha,base_sha` | `{settle:boolean}` | `merges::queue::enqueue_one`, when_ready false |
| `merge_when_ready` | Same as merge | `{settle:boolean}` | Same enqueue, when_ready true |
| `cancel` | `task_revision,merge_revision` | `{}` | `merges::queue::cancel`; merge authorization only, not kill task |
| `retry` | Same as merge | `{settle:boolean,when_ready:boolean}` | Explicit retry of held/conflicted/failed item using the same enqueue policy |

Merge action targets must be workspace **owners**; guest targets return 422
`action_refused` with owner context instead of silently authorizing a branch.
Require nonblank text/notes, and a note or at least one comment for review changes; validate step/evidence
ownership as in local review. Approval does not authorize merge. `settle:true`
explicitly permits the existing post-landing settlement. `merge_when_ready`
explicitly authorizes later finished work under the current queue's readiness
policy, including subsequent worker commits; its SHA/preview guards validate
the click's current context, not a promise to freeze unfinished code. Retry
also requires a newly inspected preview and a fresh deliberate authorization.
Cancel may report an in-flight merge until canonical cancellation completes.
No force, setup bypass, kill, arbitrary command or batch merge action exists.

Check device, scope, request identity and preconditions under existing
lifecycle/check/queue locks, then delegate canonical policy. A changed required
value returns 409 `stale_context` with current context and **no input/verdict/
enqueue**. A current-context policy refusal returns 422 `action_refused`.
Refresh and show the new context; never reauthorize it automatically. A
superseded option is stale, an unknown option in a current catalog is 422
`unsupported_option`. Adapter-specific answer acceptance means input accepted,
not permission receipt verified. Tell preserves all six real delivery outcomes;
`unverified` is its existing delivery state, not a new crash journal. Raw input
is at most Sent, never Delivered. Queue success reports queue state, not Merged.

POST actions returns 200 completed or 202 pending (`result:null`). GET by request
ID returns the same outcome, 200 for completed/202 for pending, or the original
status/error body for a cached rejection. Cache entries
are keyed by `(device_id,request_id)` with a normalized parsed request body.
Same request shares an in-flight operation or returns its cached status/body,
including cached errors. A different request using that ID returns 409
`request_id_reused`. Check authentication/revocation before returning cache data;
do not re-run stale guards for a completed duplicate. Keep at most 256 entries
per device for 10 minutes from creation; do not evict in-flight operations or
extend lifetime on reads. If no slot is free return 429 `request_cache_full`.
This is process memory only. Eviction/restart returns 404 `result_unknown` on
lookup. The phone refreshes task/queue state before a new deliberate action;
it never blindly resends a lost/unknown outcome. No persisted outcome store,
24-hour dedup guarantee, crash-intent record or automatic raw-input replay.
Authentication failures and unparseable requests without a valid request ID
are not cached; a parsed action's precondition/policy rejection is cached.

### Lean terminal control

Remote terminal sockets start in Watch, with the actual daemon dimensions;
opening/focus/export never wakes or resizes an agent. GET control returns
`{project_id,target,run_id,control:TerminalControl}`. Pressing Type POSTs
`{mode:"type"}` to that terminal's control route, returning the same shape.
It can take control from Mac/none; another phone owner returns 409
`control_busy`. One phone can control only its selected terminal. DELETE
releases only this device's control and is idempotent (does not release another
owner). Mac human typing always takes control back immediately, before its
bytes are written; phone returns to Watch. Passive Mac fits, output and protocol
replies never acquire control or reset its human-input timer.

Acquire sets `idle_deadline = now + 60000`; accepted human input renews it.
Release at 60 s without human input, navigation away, background, terminal
socket disconnect, device revocation or gateway disable. Phone must have its
selected terminal socket connected before Type; HTTP key/paste uses that same
selection. Enforce owner checks immediately before input and delayed Enter;
resize/keepalive does not renew the timer. There are **no control generations
or control tokens**. `run_id` is process identity only. Publish control/size
through terminal replacement events and, on the selected terminal socket, text
`{type:"control",project_id,target,run_id,control}` so handoff need not wait for
the board sampler. Run replacement closes the old socket (1000); attach anew.

Binary output is the existing atomic Ghostty VT export followed by ordered raw
PTY bytes. Start a fresh parser for every new socket/export, feed bytes without
UTF-8 decoding frame boundaries, and do not echo locally. Subsequent output
has no replay cursor. Existing client text frames remain
`{type:"input",data:string}` and `{type:"resize",cols:number,rows:number}`.
Only the controller can send either; unauthorized frames send
`{type:"error",error:RemoteErrorBody}` without writing/resizing. HTTP violations
return 409 `control_required`. Allowed resize integers are clamped to cols
20..300, rows 6..200; invalid/noninteger/nonpositive sizes are 400
`invalid_request`. Debounce phone fit changes; watchers pan/zoom at the actual
grid and send no fits. Mac passive fits cannot resize while a phone controls.

Accessory keys/paste use the allowlisted existing HTTP terminal input route:
`{text?:string,keys?:string[],paste?:boolean,enter?:boolean}` -> 200 `{}`.
Reject remote `force`/`typed` overrides. Encode text, then keys, then a separate
Enter if requested; multiline text requires paste true. Use bracketed paste
when the current terminal enables it, and obtain deliberate multiline paste
confirmation on the phone. Keys are lowercase exact names: `enter`, `esc`,
`tab`, `shift-tab`, `alt-tab`, `ctrl-tab`, `backspace`, `up/down/left/right`,
`shift-`, `alt-`, `ctrl-` variants of those arrows, `home`, `end`, `pageup`,
`pagedown`, and `ctrl-a` through `ctrl-z`. Invalid keys reject the whole request
with 400 `invalid_key`; never send its valid prefix. Existing `key_bytes` is
authoritative for explicit names; human keyboard bytes use the terminal's
mode-aware encoder. An exited target is 410 `terminal_gone`; oversized messages
or wake FIFO overflow return 413 `input_too_large` (WS error discards the whole
chunk). There is no automatic replay or buffering for a reconnect.

Typing can wake a resumable hibernated agent under its existing lifecycle/FIFO
policy; acquire/resize alone cannot. Only daemon Ghostty answers terminal
queries. Suppress SwiftTerm parser-generated replies separately from human
input, retaining the daemon reply filter. Replay must not trigger clipboard
reads/writes, bells, notifications or automatic link opening. Terminal input
can execute code; pairing scope, Type and multiline-paste confirmation make
that authority visible without adding a second command-execution endpoint.

**Attachments.** POST one image as raw bytes to the selected terminal's
`/api/remote/v1/terminals/:target/attachments` route with its project and device
bearer. The device must hold control, as for input; otherwise return 409
`control_required`. An exited target returns 410 `terminal_gone`. Recheck
control and liveness after receiving the body and immediately before saving.
Accept only `Content-Type: image/png` with PNG magic `89 50 4E 47 0D 0A 1A 0A`,
or `image/jpeg` with JPEG magic `FF D8 FF`. Other types or mismatched signatures
return 415 `unsupported_media_type`; an empty body returns 400 `invalid_request`.
Stop reading when the body exceeds 10 MiB (10,485,760 bytes), returning 413
`attachment_too_large`. The phone converts HEIC and other formats before upload;
the Mac does no conversion.

Create `<workspace directory>/.treadle/attachments/` on first use. Resolve the
workspace that owns the target: a task's worktree, the Default workspace's main
checkout, or a shell's workspace directory. The daemon chooses the filename
`<UTC yyyyMMdd-HHmmss>-<8 random hex>.png` or `.jpg`, writes a temporary file in
the same folder, then renames it without overwriting an existing file. Failed
uploads leave no partial file. Return 200 `{"path":"<absolute path>"}`; the phone
puts this path in its message so the agent can open it. `.treadle/` remains
excluded from git. Task attachments go away with their worktree on settle;
Default workspace attachments remain until the user deletes them. Each upload
records exactly one `terminal_attachment` action, accepted or with its refusal
code, without image bytes or path content.

### Bounded logs, action log and errors

GET remote task log accepts only `kind=check|merge`, `offset` (nonnegative byte,
default 0), `limit` (1..65536, default 65536) and optional `log_id` (the previous
response's opaque identity). Resolve the retained file entirely from the
project/task's daemon-owned check/merge record, confine it to that project's
log storage, and reject symlink escape. No caller path, main-worktree file read
or worktree existence is needed. Unknown/unavailable retained log is 404
`log_unavailable`. Response is:

```ts
type RemoteLog = {
  project_id: string; task_id: string; kind: "check" | "merge"; log_id: string;
  offset: number; next_offset: number; data_base64: string; eof: boolean;
  reset: boolean; reset_reason: "replaced" | "truncated" | null;
};
type RemoteActionLog = {
  at: number; device_id: string; project_id: string | null; task_id: string | null;
  request_id: string | null; action: RemoteActionKind | "pair" | "terminal_control" |
    "terminal_input" | "terminal_resize" | "terminal_attachment"; result: string;
};
type RemoteErrorBody = {
  code: string; message: string;
  current?: { project_id: string; task_id: string; context: ActionContext;
    workspace_status: WorkspaceStatus; need: RemoteNeed | null };
  details?: object;
};
type RemoteError = { error: RemoteErrorBody };
```

Log bytes use standard padded base64, so a UTF-8 boundary or binary byte never
corrupts offsets. `next_offset = offset + decoded byte length`; clients decode
text for display with replacement for malformed UTF-8. Always supply log_id
on subsequent chunks. A mismatched log_id restarts at byte 0 with reset true,
reason replaced; offset past the retained length restarts at 0 with reason
truncated. Both imply discarding the old displayed buffer. With both conditions,
replaced wins. Otherwise reset false/reason null. EOF is a point-in-time fact;
running logs may append later. Retained failed/settled/removed-worktree logs use
the same contract. `limit` bounds decoded bytes, not base64 wire length.

Append `RemoteActionLog` as plain JSONL in `$TREADLE_HOME/remote/actions.jsonl`
(directory 0700, file 0600). `result` is a bounded code such as `accepted`,
`queued`, `delivered`, `stale_context` or `action_refused`, never free-form output.
Record the original attempt's completion/refusal; a cached duplicate adds no
second action record. Raw input/resize/control/attachments use request_id null. No prompt,
note, keystrokes, command text, patch, path, token, QR secret or clipboard
content appears in this log. It is plain append-only: no retention database,
automatic cleanup or journal recovery. Report a write failure locally and
continue the authorized action. It is never a dedup/outcome source.

All new endpoints and remote wrappers use `RemoteError` for non-2xx responses;
existing local error formats remain unchanged. `current` is required on
stale_context and action_refused; other errors omit it. For missing targets use
not_found without leaking another project's context. Rate/cap responses include
`Retry-After` seconds. WebSocket upgrade failures use HTTP before 101; subsequent
terminal errors use the text frame above. Error codes/statuses are frozen:

| HTTP | Codes |
| --- | --- |
| 400 | `invalid_request`, `unsupported_version`, `invalid_auth_transport`, `invalid_key` |
| 401 | `unauthorized`, `invalid_pairing`, `invalid_probe` |
| 403 | `origin_not_allowed` |
| 404 | `route_not_allowed`, `not_found`, `result_unknown`, `log_unavailable` |
| 409 | `remote_not_ready`, `pairing_busy`, `stale_context`, `request_id_reused`, `control_required`, `control_busy`, `plan_unavailable` |
| 410 | `pairing_expired`, `pairing_rejected`, `terminal_gone` |
| 413 | `input_too_large`, `body_too_large`, `snapshot_too_large`, `detail_too_large`, `attachment_too_large` |
| 415 | `unsupported_media_type` |
| 422 | `action_refused`, `unsupported_option` |
| 429 | `rate_limited`, `connection_limit`, `request_cache_full` |
| 500 | `internal_error` (sanitized, no local paths/secrets) |
| 502 | `probe_failed` |
| 503 | `listener_failed` |

### AttentionEvent and notification boundary

```ts
type AttentionEvent = {
  version: 1; event_id: string; machine_id: string; project_id: string; task_id: string;
  kind: "need" | "review" | "merge_held"; at: number;
  identity: { need_id: string } | { review_revision: string } | { merge_revision: string };
  target: string;
};
type ReservedNotificationRegistration = {
  transport: "relay"; address: string; environment: string;
  topic: string; version: 1; enabled: boolean;
};
```

Identity must match kind in order above. A stable event ID identifies the same
semantic need/review/held attempt across direct/replayed delivery; heartbeats
and repaint do not make new IDs. `target` is unpadded base64url UTF-8 JSON
`{version:1,machine_id,project_id,task_id,need_id?:string}`. Treat it as opaque
navigation data, validate its version/IDs, connect directly and refresh current
state before showing an action. The relay-safe event contains no bearer,
terminal/prompt content, repository path or approval authority.

The daemon sink accepts this envelope; v1 remote-delivery sink is no-op.
`notifications.direct_foreground:true` means observation while foregrounded and
optional local alerts for new transitions. First snapshot is a baseline with
no historical alerts; deduplicate identities and suppress alerts for the task
currently being answered. Refresh on foreground, cancel sockets on background,
retain drafts and timestamp cached data. No background-alert promise, APNs,
entitlement, provider, BGAppRefresh or paid capability ships in v1.
`notifications.relay:false` is reserved/unavailable. The future device-scoped
registration path `/api/remote/v1/notifications` and the type above are reserved
only, **not mounted** (404 route_not_allowed). A later negotiated capability
and app/signing update are required; server enablement alone cannot add APNs
to the installed free-signed v1 app. Relay failure must not affect direct use.

### I4 delivery record

This is a verification record, not a protocol change. t296 composes the existing
Needs you, Board, Merge and full-screen Terminal entry points around one shared
connection/store and foreground-only local alerts. Its
[integration record](../ios/notes/integration.md) links the inspected simulator
captures and the passing disposable D1 gateway pass, including canonical cancel,
retained check log, checked landing, terminal takeover, restart and revoke.

The merged t312–t315 changes implement daemon-managed TLS directly over
Tailscale, with the Mac's public-key pin in the QR. Setup is Tailscale on both
devices, Remote access in Mac Settings and one QR scan. The Mac displays the QR
automatically and the phone receives its credential in one pinned request.
No certificate setup is required. Pin mismatch shows
**Mac identity changed. Pair again.** The t322
[direct delivery record](../ios/notes/direct-delivery.md) separates disposable
HTTPS/WSS verification from physical-phone results.

The [personal-install record](../ios/notes/personal-install.md) retains the
earlier signing attempts' exit 65: Xcode reported no account/provisioning
profile, so the script stopped before installation. It records t322's current
signing and phone results separately. I4 did not verify physical installation,
camera, reinstall/Keychain behavior or phone rendering/input. No device/Team
identifiers or raw credentials are committed. The
final committed-tree Treadle gate remains a separate step and is not inferred
from focused tests or simulator captures.
