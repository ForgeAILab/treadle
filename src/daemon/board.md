---
id: core-board
type: submodule-design
title: Board
parent: module-core
status: active
---

## Responsibility

Own tasks, steps, plans, stages, workspace membership, spec scanning, status,
progress, watch, diffs and reports. Apply file-channel events to stored records
and coordinate lifecycle work through the ticker. Own git/worktree plumbing
and declared path ownership; review and merge policy have separate features.
Live collision observations are cached context, with scoped off/show/tell
configuration. Explicit idle-only waits preserve each workspace's files and
sessions while coordinating completion and handoff across peers.
Workspace context exposes conflict risk, verified notice delivery time and
Resolve/Ignore choices from cached receipts. Resolve automatically extracts only
the chosen side's committed overlapping files to a durable `treadle/shared/*`
branch, checks it off main, and tells both agents to merge it. Failed checks ask
the running root lead to choose help, or ask the base agent for `land-part` when
no lead is running. Atomic shared-part records retain checks, delivery receipts
and ancestry-based consumption through restart; reports expose checking, ready,
needs-a-hand and lost states, cancellation restores the conflict, and cleanup
waits for both histories (or the remaining workspace's landing after peer
cancellation). Ignore suppresses the pair until new regions or higher risk.
Collision contexts carry no wait actions; normal merge-time repair stays available.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/model.rs`, `src/specs.rs`, `src/task_specs.rs`, `src/watch.rs`,
  `src/monitor.rs`, `src/workspace_status.rs`: records, specs and derived views.
- `src/workspace_status/`: shared collision wording, short/full path forms and tests.
- `src/collisions.rs`, `src/collisions/`: collision settings, own-delta Git
  snapshots, hunk/three-way detection and tests.
- `src/daemon/collisions.rs`, `src/daemon/collisions/`: bounded observation
  scheduling/cache, durable notice receipts and tests.
- `src/daemon/parts.rs`: shared overlap branches, durable records and lifecycle.
- `src/spec_ownership_tests.rs`: repository spec graph and ownership checks.
- `src/git.rs`, `src/git/`, `src/worktrees.rs`, `src/worktree_setup.rs`,
  `src/task_name.rs`: git state, worktree setup and stable branch/path names.
- `src/daemon/folder_workspaces.rs`, `src/daemon/folder_workspaces/`:
  folder copies, hash snapshots, retained diffs and conflict-checked copy-back.
- `src/path_ownership.rs`, `src/commit_guard.rs`: path declarations and guards.
- `src/daemon/tasks.rs`, `src/daemon/workspaces.rs`, `src/daemon/plans.rs`,
  `src/daemon/plans/`, `src/daemon/stages.rs`: task, step, plan documents and
  workspace mutations.
- `src/daemon/spec_inputs.rs`: spec input resolution, landing checks and automatic dispatch.
- `src/daemon/stages/`: explicit resume waits, release/handoff and tests.
- `src/daemon/attention.rs`: need and completion attention identities, persisted
  seen acknowledgements and lifecycle tests.
- `src/daemon/lead_route.rs`: routes each new worker question to the task's
  lead once, the "asked" detail suffix and tests.
- `src/daemon/archive.rs`, `src/daemon/archive/`: verified SQLite/zstd storage
  for settled records and retained files, explicit bulk archiving and undo.
- `src/daemon/monitor.rs`, `src/daemon/views.rs`, `src/daemon/diffs.rs`,
  `src/daemon/workspace_run.rs`, `src/daemon/workspace_status.rs`: events,
  scheduling, status, diffs and report projection.
- `src/daemon/glance.rs`: an agent's latest words on request (session log,
  transcript or cleaned screen), cached per run, and the log readers.
- `src/daemon/workspace_files.rs`, `src/daemon/open_files.rs`,
  `src/file_location.rs`: workspace files, open files and path locations.
- `src/evidence.rs`, `src/evidence_types.rs`, `src/evidence_terminal.rs`:
  retained workspace evidence and terminal captures.
- `src/daemon/test_support.rs`: shared daemon test fixtures.

## Interfaces

HTTP API supplies routes and persistence. Agents and sessions launches and
releases runs; Terminals supplies activity and screen observations. Review
owns review eligibility and verdicts; Merge queue and checks owns landing.
CLI calls the spec scanner and watcher. Memory recalls by spec ID.

## Invariants

- Acquire workspace-owner lifecycle, then task lifecycle, then a PTY blocking
  slot. Never wait for a lifecycle lock while holding a PTY blocking slot;
  shutdown preservation follows the same order. Request-work permits cover
  one future poll and are released before any asynchronous wait.
- Synchronous status projections read completed ancestry facts only. Async git
  queries produce those facts without store or board-cache locks; base/topic
  ref and review-pin changes invalidate them. Review-scope git queries are
  awaited outside projection's store and cache locks.
- A server panic logs `server exit: panic`, flushes the log and exits 101.
  The app's single automatic start reopens the saved board; PTY-host terminals
  survive and durable running-check markers report an interrupted check.
- Async git commands default to a 120-second timeout. An explicit timeout may
  override it; timeout and cancellation kill the child process group. Errors
  name the command and follow the caller's existing error surface. Synchronous
  ref lookups read local Git metadata without spawning a process.

- A task's lead is the dispatch sender, recorded once at first dispatch. Each
  new question, menu or reply need of a task with a running lead sends the lead
  one tell. Approval, update and trust prompts are never routed. The routed
  need's attention identity is persisted, so ticks and restarts never repeat
  it. A lead that is hibernated, exited or itself needs you is skipped for that
  need. The human's Needs you is never delayed. Findings for a plain-shell task
  go to its lead, or ask for a person when there is none.
- Stored records are authoritative; clients consume derived status/progress.
  State polls use content SHA-256 ETags and bodyless 304 responses. Settled
  rows omit report detail and captures; full detail remains on the task route.
  Cached settled JSON is reused until settlement/archive data changes, while
  derived live status is checked on every poll. Needs ticks build live rows only.
  Shell state rows include terminal_status. Process metrics use the slower
  /api/usage poll, and elapsed-time wording does not change the board body.
  Each new step records its origin: task spec, root/user, guest workspace owner,
  worker or Treadle; older steps without an origin remain unknown.
  Spec scanning excludes `.treadle/` and nested worktrees. Keep `core-board`
  stable so existing task parents resolve.
- At daemon startup and each ten-second metadata refresh, import parseable
  Markdown files directly in `.treadle/tasks/` as not-started tasks. Subfolders,
  including archives, are excluded. An existing `spec_file` owner is reused;
  names default to filenames and must be available. Auto-import defers profile
  resolution until approval or dispatch. Cache rejected files until their
  contents change; offline `spec validate` reports parse and taken-name errors.
- Until `dispatched_at` is set, refresh title, module, profile, prompt,
  acceptance, steps, spec id, approval status and `after` inputs from the file.
  Reject unknown input ids, self references and cycles with the file and id.
  Keep the last good fields after an invalid
  edit. Remove the unstarted task if its file is deleted or leaves the inbox.
  Skip locked tasks until a later refresh. After first dispatch the board copy
  stays fixed, including after file edits or removal.
- Task-spec reads use `spec_file` in the main checkout. Approve and dispatch
  holds the dispatch lifecycle lock, activates only the frontmatter status and
  leaves unfinished inputs waiting. An input is finished only when settled and
  landed: its merge record is Merged or its recorded tip is an ancestor of base.
  Settled, unlanded inputs block dependents with the input's name and reason.
  Only named inputs may resolve settled spec declarations and archived records;
  ordinary spec lookups retain the inbox-only rule. Views carry input state and
  resolved task ids without requiring clients to scan files.
  With inputs finished, approval uses normal dispatch guards and the spec profile.
  A queued dispatch succeeds;
  rejection restores the original file bytes. Dispatched or settled tasks
  cannot be approved again. Creation flags can update an existing unstarted
  spec task, and an unstarted spec can be archived without settling a worker.
- The input ticker starts only active, never-dispatched specs with nonempty
  `after` and all inputs finished. Drafts and specs without inputs never acquire
  automatic starts. Explicit Dispatch overrides waits. Automatic starts use a
  new workspace from base, normal guards and the worker-slot queue. Preserve the
  known approver as lead, otherwise leave it absent. Try lifecycle locks without
  waiting, spawn slow work and durably checkpoint an attempt before dispatch.
  Overlapping ticks and restarts cannot start the task twice. A failed or
  interrupted attempt stays blocked; only explicit Dispatch or a valid spec edit
  permits another attempt. Queue failures retain the dispatch error as well.
- Ticks never wait on per-task locks or slow follow-ups. Spawn long work or
  retry it on a later tick; refresh caches separately and stop on shutdown.
- CUA actions serialize per task; launch holds one check slot through build and launch, with lifecycle validation and child registration locked but slot waits and builds unlocked.
- Settlement is explicit. Named tasks use recorded branches/worktree paths
  through dispatch, cleanup, restore and reports; names are never suffixed.
- Settled records and retained files leave the live store only after archive
  verification and a durable state checkpoint. Undo restores both. Startup
  never converts existing records; bulk archiving requires an explicit command.
  Lookups for ids that aren't archived, including empty, `root` and shell
  ids, never open the archive.
- Archive schema v1 creates every table up front and stamps the current v0
  layout on open; higher versions are refused before writing. Every archive
  retains the unused `summary TEXT NOT NULL` column: inserts write an empty
  string and no read uses it. Board rows derive from records and are cached
  per archive change; clients compute settled ages from `settled_at`.
  Undecodable records are skipped and logged once per archive change;
  `archive_bad_rows` supplies the count for the existing history error mark.
  `archive.limit_mb` defaults to 1024. Background maintenance on settle/tick
  runs at most hourly, removes oldest settled tasks' blobs first and vacuums
  the database. Every record remains listed and reports note files removed
  by the archive limit. Live storage folders remain outside the budget; if
  retained records exceed it, keep them and log the remaining size.
- Workspace peers retain independent briefs, steps, sessions and events.
  Serialize joins, reject intersecting owned globs unless forced, warn about
  shared build units, and scope guarded commits/reviewer diffs to declared
  owned/shared paths. See [the contract](../../docs/contract.md).

Folder workspace copies and immutable hash snapshots live in `folder_workspaces`.
Dispatch keeps copies under `.treadle/worktrees`; report/diff reads compare against
the saved base. Settle drops copies, with optional conflict-checked per-file copy-back.
Default and Scratch contents are never cleanup targets.
