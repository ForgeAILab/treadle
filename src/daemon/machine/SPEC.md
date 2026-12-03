---
id: core-machine
type: submodule-design
title: Machine server
parent: module-core
status: draft
---

## Responsibility

Host isolated project tenants in one machine server. Own server discovery,
locking, project open/close/routing, the app lease with idle grace expiry,
the exit record, the open-file limit and the timestamped, rotated logs. Own the
machine update transaction, host-generation preflight and the canonical update
observation. Terminal execution and orphan output-idle closure belong to the host.
Report memory usage alongside the Sessions data requested from each tenant.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/daemon/machine.rs`, `src/daemon/machine/`: server, tenant routes,
  heartbeat lease handling, exit record (`exit.rs`), open-file limit
  (`limits.rs`), the server and tenant log writer (`log_file.rs`) and
  request-only memory reporting (`usage.rs`).
- `src/daemon/remote/`: restricted remote listener, device pairing, snapshots,
  guarded actions, terminal control and bounded retained-log reads.
- `src/daemon/tcp.rs`, `src/transport.rs`: private machine socket transport
  and optional authenticated TCP access.

## Interfaces

HTTP API composes each tenant's router and shared state. App holds the lease
and opens/closes project tenants; CLI discovers the same server. Agents and
sessions preserves tenant runs before shutdown.
Machine-routed `GET /api/state`, including its `/p/{project}` form, adds
`totals.usage` to the canonical tenant response. The fields and their scope are
documented in `docs/contract.md`.

## Invariants

- One machine lock protects one server. Route project requests by tenant
  identity; isolate each project's records, configuration and git failures.
- Memory reporting leaves every existing total unchanged. The usage breakdown
  sums the requested project's existing agent, shell/Run and check PTY-tree
  metrics by kind, including Default/root and hidden running checks. Shared
  provider daemons retain the approximate `~` rule and are never attributed in
  full to a task. Settled workspaces are excluded except for still-live checks.
- Server RSS counts this process alone. Host count/RSS comes from existing
  `pty_host::discovery` under this server's host root, across generations and
  projects, matched to sampled process start identities. Host RSS excludes its
  terminal children. Other same-user `treadle-pty-host` processes contribute only
  to leftover count/RSS; observation never adopts, stops or deletes them.
- The extra process sample is lazy, shared across project requests and cached
  for at least ten seconds, including failures. Only machine state requests
  trigger it; the board ticker does no usage work. The reported total sums all
  six categories. Shared server/host figures are counted once when aggregating
  projects. Unavailable sampling/discovery yields `usage: null`, not false zero
  measurements. Existing worktree sizes are the only disk reporting in scope.
- Opening a tenant starts no agent. Project closure and lease expiry preserve
  resumable sessions before stopping owned process groups.
- Every lease's first message carries the open tenants' repos, sorted, as
  `projects`; each open or close that changes them, recorded in
  `run/projects.json`, pushes `{"projects":[…]}` on every lease. Shutdown and
  failed opens push nothing.
- Several apps may hold the lease at once. A normal app quit releases that
  app's hold and stops the server only when no other app is attached. Losing
  the last holder never stops busy work: canonical `workspace_status` across
  all open tenants holds the server for working, starting, setting-up or
  user-waiting agents, running checks, merges/resolve rounds and reviews, and
  dispatch/automatic starts. Idle, hibernated and exited agents do not hold it.
  Every busy observation resets the timer; the first idle observation begins
  a full grace, default 600 seconds. Reconnect cancels expiry. `lease_state`
  explains a busy hold, for example `held: 3 agents working`. Idle expiry
  records `no app for 10 min and nothing running` with the configured grace.
  Headless no-lease operation stays explicit.
  `Lease::new` owns the default; the CLI only forwards an optional override.
  Explicit overrides, including zero or 60 seconds, keep their value.
- Heartbeats use a dedicated app thread/socket every two seconds and an atomic
  grace preference loaded before that thread starts, updated on successful
  preference saves. Neither UI state polls nor disk reads run on each beat.
  Both peers allow 60 seconds of silence before abandoning the connection.
  A lost established connection retries immediately; failed connection attempts
  back off 200 ms. Timeout/transport diagnostics identify subsequent drops.
- Every exit after startup, whether lease expiry, app quit, a signal or a serve
  error, writes one stderr line with reason, pid and uptime and the same record
  to `run/last-exit.json` as shutdown begins, before tenants close.
  `run/server.json` stays after exit so clients can
  match the record to the dead pid; a hard kill leaves no matching record.
- Start raises the soft open-file limit to the hard limit (capped at
  `kern.maxfilesperproc`), logging the old and new values; failure only logs.
- Server stderr and tenant `daemon.log` lines start with a local ISO-8601 time
  and rotate at 10 MB, keeping three files. A config read that fails is an I/O
  error, never a line-one parse error.
- The default transport is a private machine socket. TCP requires an explicit
  opt-in and authentication; never expose unauthenticated remote access.
- Remote access is off initially and binds only to IPv4 loopback. Its local
  management routes are absent from both network routers. Paired credentials
  persist as digests; revocation closes device streams and cancels pending input.
- Remote task status comes from canonical views. Actions check revisions at the
  existing policy locks, and passive terminal viewers cannot take size or input
  control from the current human controller. Mac typing has priority.
- `update.rs` computes one machine observation, shared by state, server and
  project summaries. Compatibility, blockers, attached counts and completion
  come from authenticated hosts and durable tenant associations, never local
  busy-agent counts. A missing facade, incompatible/unknown host, lost control,
  unconfirmed terminal creation or tenant-open failure blocks completion.
- Local `prepare-update` closes machine-wide check admission before testing
  readiness. Starting, running and draining runners in every tenant block the
  cut; queued checks stay queued. Cancellation reopens admission. Preparation
  serializes tenant requests, lifecycle transitions and generation selection,
  queues host mutations/input, and durably captures associations, event offsets,
  host sequence cuts and controller epochs in private `run/update.json`.
- Detach is a separate, one-use action on that transaction. Only its recorded
  exit reason bypasses tenant close and the timeout kill fallback. Admission and
  launch fences remain held through machine-lock release and runtime teardown.
  Quit, project close, lease expiry and unprepared signals retain explicit close.
  A failed replacement that times out before the app ever claims its lease exits
  by detach; it must not turn failed attachment into intentional child cleanup.
- A replacement attaches every surviving compatible generation before opening
  tenants, reconciles durable exits/idle-close checkpoints before cold restore,
  and verifies advancing controller epochs and non-regressing sequence cuts.
  Automation, remote listeners and mutating tenant routes remain closed until
  the app claims its lease and acknowledges the verified transaction (`--no-lease`
  remains explicit). Acknowledgement is durable and repeatable without repeating
  work. Failed replacement/attachment retains the same handoff for explicit retry;
  it never authorizes a competing cold launch.
- Normally one host generation exists; at most two may drain. New launches use
  the newest compatible generation. A different desired host build may start a
  second; a third is deferred, including during rollback. Retiring hosts keep
  paused children through SIGCONT and retire only after actual final exits and
  persisted acknowledgements. Consumed exit evidence survives slot retirement.
- Server disconnection does not stop hosted children. The production orphan
  policy is fixed at 60 minutes without PTY output while disconnected; output
  resets it and reconnect cancels it. Idle closure saves a durable checkpoint and
  actual exit receipt. The observation exposes `closed_when_idle` details, agents
  next wake explicitly in their known conversation, and shells/Run tabs stay
  closed until explicitly started. Confirmed host loss never invents an exit code
  or silently respawns shells/runs; uncertain surviving children require explicit
  recovery. This policy is independent of the app lease's crash grace period.
- Servers predating the handoff capability need one interrupting restart. Earlier
  direct PTYs cannot be adopted. Checks never survive an update; they block it.
  A host crash loses its generation's terminals and is reported, not survived.
- The native app drives this transaction ([App](../../../app/SPEC.md)).
  `tests/pty_host_upgrade.rs` exercises it with distinct A/B server builds and
  a pinned V1 host: identity through handoff, input fencing, pause and close
  wake, check fencing, Quit/lease close, failure and hard-kill cases, and the
  orphan rule under a test-only timeout. The production timeout stays fixed.
