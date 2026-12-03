---
id: sessions-and-profiles
type: submodule-design
title: Agents and sessions
parent: module-core
status: active
---

## Responsibility

Own profiles, agent launch flags/environment/hooks, session discovery, process
measurements and stop/hibernate/wake. Coordinate snapshot persistence and
startup restoration. This folds the existing Sessions and profiles submodule
into this area, retaining its ID. [Detailed behavior](../../docs/sessions-and-profiles.md)
remains a reference, not another spec node.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/config.rs`, `src/config/`, `src/profiles.rs`, `src/profile_fallback.rs`: global/project configuration, launch recipes,
  native profile imports and model suggestions.
- `src/profile_cache.rs`: the machine-level native profile cache, keyed by
  project and watched config mtimes, shared by tenants.
- `src/agents.rs`, `src/agent_screen.rs`, `src/sessions.rs`: adapters, blocking
  screens, hooks, briefs and session IDs.
- `src/adapters.json`, `src/adapters.rs`, `src/adapters/`: built-in and configured adapter
  registry, launch strategies and ordered command availability catalog.
- `src/daemon/agent_updates.rs`: explicit maintenance commands, version cache,
  shared launch/input locks and cross-project update coordination.
- `src/agent_message.rs`, `src/daemon/tell.rs`, `src/daemon/tell/`: adapter submission keys,
  composer/receipt evidence and the shared verified message path.
- `src/daemon/kickoff.rs`: launch submission checks and guarded retries of retained kickoff drafts.
- `src/daemon/worktree_trust.rs`: answers an agent's folder-trust prompt in a
  task worktree of the opened project, once per run.
- `src/process_metrics.rs`, `src/usage.rs`: owned-process measurements and
  session-log usage counters.
- `src/codex_questions.rs`: cached incremental session-log reader for
  unanswered Codex async questions; no persisted question state.
- `src/question_text.rs`: whether an agent's closing message asks the human
  something.
- `src/daemon/dispatch.rs`, `src/daemon/lifecycle.rs`, `src/daemon/restore.rs`:
  spawning, discovery, lifecycle locking, snapshots and restart/shutdown.
- `src/daemon/agent_errors.rs`, `src/daemon/agent_errors/`: adapter error endings,
  retry scheduling, reset clocks, cancellation and crash continuation.
- `docs/sessions-and-profiles.md`, `docs/agent-adapters.md`,
  `docs/hibernation.md`: supporting behavior references.

## Interfaces

Board owns task/run records and Review owns review eligibility; this area launches and
releases those runs. Terminals supplies the hosted terminal facade over the
PTY host, snapshot encoding and input queues. HTTP API exposes configuration and lifecycle handlers. CLI supplies
the shared agent guide; Settings consumes profile/configuration routes.

## Invariants

- `max_workers` (default 6, minimum 1) gates dispatch and review launches using
  only live, unpaused, automatic non-shell task agents. Reviewers use slots;
  root, manual sessions and shells do not. Reload the limit for each launch,
  name slot holders when full, and always allow paused agents to wake in place.
- Resolve profiles and approval policy before launch. Native imports are
  read-only metadata; credential values are not returned.
- Layer built-in defaults, `~/.treadle/config.json` (or
  `$TREADLE_HOME/config.json`), then the project's `.treadle/config.json`.
  Reload both scopes without restarting; retain each last good document on
  errors and report the failing path. Loading never rewrites a file.
- Merge same-name profiles field by field. An absent project field inherits
  its global value; `null`, `false` and empty arrays are explicit values.
  Project-only recipes stay local until explicitly moved. The effective
  catalog reports global/project/override/native provenance and override keys.
- Settings writes sparse scoped patches, preserving unrelated current settings.
  Reset removes an override key or entry; moving a project-only recipe writes
  it globally and removes its local entry. Global writers share a file lock.
- Manual, prompt-less sessions receive no automatic kickoff or injected brief,
  including after wake. Automatic sessions retain their agent guidance.
- Wake the recorded conversation under the lifecycle lock. Never hibernate
  during compaction; guest snapshots remain separate from their owner's.
- Commit guard installs read before enabling worktree config, serialize the shared repository write, and briefly retry external config locks without removing them.
- Do not kill or restart a shared Codex app-server. Hosted agent associations
  are durable before kickoff and reconcile before cold restoration or adapter
  automation. A live attach preserves PID/run/session without input. Idle-close
  receipts require explicit same-conversation wake; uncertain control never
  authorizes a competing launch. Pre-host records retain ordinary restoration.
- Disable CLI updater prompts per child process, leaving user config alone.
  Known blocking dialogs gate ordinary sends and all automatic text delivery.
- A folder-trust prompt in a task worktree (a direct child of the project's
  worktrees folder, never the repository itself) is answered by the daemon
  unless `agents.trust_worktrees` is `false` in either scope. Choose the first
  option whose text affirms trust in that folder; refusing, quitting, going
  back, restricted and parent-folder options never qualify. Press Enter only
  once that option is highlighted, at most once per run (agent process).
  After the prompt clears within 10 s, log `<task>: Trusted the worktree for
  <agent> (project opened in Treadle)` to `daemon.log`. Unclear menus, a
  prompt that does not clear or comes back, and the Default workspace stay
  Needs you. Never edit an agent CLI's own configuration files.
- An idle Codex agent with a known session reports `waiting` (Needs you) when
  its latest completed turn contains an unanswered `request_user_input_async`.
  Read the verified tool call or async AgentMessage from its session log;
  publish the question and options as the daemon detail and `Need::Reply`.
  A later user message, new turn or renewed work clears it. A live queued-question footer also reports Needs you immediately; read its structured question and options without opening the panel, and answer with Shift+Left then submit (Shift+Right returns without answering), preserving check status in detail. Other mid-turn questions,
  plain final-message questions and unfinished steps alone do not imply waiting.
- Cache each discovered log path and append offset in daemon memory. Read only
  idle Codex sessions, bound catch-up reads to 256 KiB per poll, and publish
  nothing until caught up. Rebuild the need from the log after restart or wake.
  Screen-based dialogs and Claude's waiting Notification hooks retain their
  existing behavior. All surfaces consume the daemon's status and reply need.
- Live OSC 7501 reports take precedence over screen/hook heuristics for every
  agent adapter, including pi. A pending structured Codex session-log question
  stays first when OSC is present, retaining its options. Across current
  records, blocked precedes error, working, done and idle; newer receipts break
  ties. Blocked question/auth use the decoded message as a reply prompt;
  permission uses the existing approval blocking kind. Error uses stuck with
  the message as detail, except Claude/Codex error endings handled by recovery.
  Done means the turn's result is ready and maps to idle,
  while task completion is derived from steps. Working retains quiet and stuck
  detection. Without current records, existing adapter derivation applies.
- Bind program records to the process's run at launch. Discard them on process
  exit or a changed run/session; the first discovery of an unknown session is
  part of the same process. Never derive status from replayed/saved records.
  Terminals owns protocol parsing, ID hierarchy, clearing and bounded storage;
  `treadle terminals --json` exposes current records for agents and shells.
- Claude Code and Codex error endings use adapter patterns and `Config.recovery`
  waits and budgets. Retry through the normal tell guards, resume a saved
  conversation after an unexpected crash, and cancel pending retries on work,
  input, stop, hibernate or settle. Waiting tooltips stay at three words or fewer;
  errors, deadlines and counts belong in Report notes. Non-retryable errors and
  exhausted budgets need the person. See the Agent error recovery contract section.
- Grok Build assigns a UUID with `-s`, resumes with `--resume`, appends the
  brief through `--rules` and receives its kickoff as an argument. Set
  `GROK_DISABLE_AUTOUPDATER=1` on launch and wake. Ask/auto/yolo map to default,
  auto and always-approve; read-only reviewers are unsupported. Trust and
  sign-in screens block sends; status uses screen activity and output quietness.
- `GET /api/agents` and state share registry ordering: Claude, Codex, Smith,
  other adapters alphabetically, Shell. Command availability uses the daemon's
  PATH after removing cmux shim and bundled wrapper directories. Launchers,
  menus, workspace requests and version listings hide missing commands;
  `?all=true` and the profile editor retain them with installation state.
- Exited sessions resume on dispatch unless fresh was requested. Update exits
  may automatically resume once per ten minutes; persist the last attempt.
- Only an explicit agents update command installs a CLI. Serialize updates
  across projects, refuse busy agents or close them resumably when requested,
  and block new turns during installation. Version checks remain read-only.
- `tell` sends a message body once, then at most two submit keys. It requires
  an empty composer and fresh visible transcript/queue evidence to acknowledge
  delivery. Existing drafts and blocking dialogs are left for deliberate input.
