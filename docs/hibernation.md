# Hibernation

## Decisions

- `hibernate` is `pause` (default), `close`, or `off`. The existing idle timer
  and `hibernate_root` policy remain. Off disables the automatic timer; manual
  Hibernate still closes. A working, waiting, or compacting agent is never paused.
- Pause sends SIGSTOP to the PTY child's process group, after checking its
  current screen and quiet output. It retains memory, the attached terminal,
  selection, and scrollback. Wake sends SIGCONT and immediately delivers human
  input. Viewer replies, focus and mouse traffic cannot wake it.
- Close saves the agent's live grids, then interrupts and ends the hosted PTY.
  Wake resumes the native session without a kickoff. Every teardown continues
  a paused group before sending input or termination signals. No operation
  signals Codex's shared app-server or unrelated process groups.
- Cold previews render saved text into a normal terminal buffer so it can
  be scrolled and selected, including alternate-screen paints. This is bounded
  screen content, not an export of the agent's complete conversation. Agents
  keep at most about 1 MiB of recent in-memory history and no history file;
  their CLI owns durable conversation history. Saved agent previews contain
  live grids only. Shell/Run overflow uses the host's bounded compressed archive.
- Guests use only `.treadle/snapshot-<id>.bin`; they never borrow `snapshot.bin`.
  Owners and root use `snapshot.bin`. A missing saved screen displays
  “No saved screen. Type to resume.” and remains input-resumable.

## States and transitions

Running → paused (`status: hibernated`, `paused: true`, process alive), or
running → closed (`status: hibernated`, `paused: false`, session retained).
Paused wins over hooks and output heuristics. Human input or Wake returns a
paused process to Idle immediately; closed agents use the existing ordered
4 KB wake-input queue. Settled and explicitly stopped tasks never auto-wake.
Changing pause to close converts existing paused agents at the next check.
Finished reviewers are always closed to release their memory.

SIGINT and SIGTERM stop new launches, continue paused agents, save all live
agent screens, then perform normal cleanup under lifecycle locks. After that
intentional shutdown, restart turns persisted live/paused sessions into closed
sessions before any restoration. An update handoff is not a shutdown: its
replacement reattaches live and paused hosted agents in place, as below.

## Startup restoration

Authenticate each persisted host/creation nonce/terminal/run association before
cold restoration, session discovery, trust automation or delivery. Live agents
reattach without input, resize or a new process; paused agents remain paused.
Pending kickoff/tell retries and wake queues are discarded for that attachment.
Transport or version errors never authorize a duplicate cold launch. Confirmed
host and child death can use ordinary saved-session recovery; no pre-host
process adoption or record migration is performed.

A definite host rejection of a new launch clears its pending association and
running flag, retaining a saved conversation for another wake. A lost response
keeps the nonce fenced until reconciliation establishes the outcome. An agent
whose attachment is uncertain appears through its existing Agent error/blocked
need, including the reason in Report; it does not prevent the project opening
or other agents reattaching, and it receives no automatic restore or retry.

While no server is connected, the fixed host timeout closes a terminal after
60 minutes with no PTY output, including paused terminals. The host checkpoints
and reaps its owned process and retains `closed_when_idle`. On reconnect that
receipt preserves a preview and the daemon's known conversation for explicit
wake only. It never sends a restart nudge or replays input. Shells/Run tabs
remain closed when idle until explicitly started. A socket failure with no
durable exit remains uncertain. Stop/settle and reviewer removal require
confirmed owned exits before deleting associations/history.

Only pause mode restores closed sessions proactively. Most recent activity
comes first; `restore_limit` defaults to 8 (0 disables restoration), with at most
two launches in flight. Root and Default guests participate. Settled/stopped
tasks, shells, unknown sessions and reviewers with a delivered verdict do not.
Every restore uses a bare native resume, including for automatic tasks. After
a visible screen is quiet for 1.5 seconds and has no busy indicator, pause it.
Trust/approval screens stay Waiting. Failed/early exits retain the saved screen
and closed state; a timeout interrupts and closes the attempted restore. A
concurrent user wake/stop/dispatch serializes with restoration through the same
lifecycle lock, and shutdown cancels queued restoration.

## Edges and verification

Resizing a paused PTY updates its size without resuming it; SIGWINCH takes
effect on CONT. Closing/stopping stays immediate in the UI while cleanup holds
the lifecycle lock. A launch without a registered PTY reports Starting, never
a transient Exited. Existing config keys round-trip unchanged.

Headless tests cover process-group STOP/CONT, input filtering, stop paths,
restore ordering/caps/failure, snapshots/shutdown and config compatibility.
Real Claude/Codex authentication, long pauses, native session-server behavior,
and rendered selection/scroll gestures require the user's live check. Do not
launch Treadle.app or the production daemon for verification.
