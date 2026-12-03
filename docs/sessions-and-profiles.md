# Sessions and profiles

Detailed behavior for [Agents and sessions](../src/daemon/agents-and-sessions.md).
That submodule retains the `sessions-and-profiles` spec ID and owns these notes.

## Why

Agents are expensive and long-lived. On one machine, 17 Claude processes held
about 7 GB and 68 Codex processes about 9.3 GB, most of them idle. The human
needs four things:
- to know which sessions are working, finished, stuck or waiting;
- to put finished ones to sleep and wake them later in the same
  conversation;
- to choose how each agent runs: model, agent profile, approval level;
- to let any agent driving the board pick a profile per task.

## Profiles

A profile is a named launch recipe in `.treadle/config.json`:

```json
"profiles": {
  "claude": { "agent": "claude", "model": "claude-opus-5-5", "approval": "auto",
              "about": "Plans, designs and writes specs and docs; no product code" },
  "visual": { "agent": "smith", "model": "gpt-6-astra", "args": ["--profile", "visual"], "approval": "auto",
              "about": "Visual assets: low-poly models, textures, preview renders" },
  "fast-code": { "agent": "codex", "model": "gpt-6.1-sol", "args": ["-p", "coder"], "approval": "yolo",
                 "about": "Small well-specified code edits, no prompts" }
},
"disabled_profiles": [],
"review": { "enabled": false, "profile": null },
"allow_yolo": false
```

- **`approval`:** `ask` (the agent's default), `auto` (the agent's own
  sandboxed auto mode) or `yolo` (no prompts at all). Each agent adapter maps
  it to flags. While `allow_yolo` is false, a `yolo` profile launches as
  `auto` and the task view says so.
- **`model`:** optional free-text id, nonempty with no whitespace or control
  characters. It maps to Claude/Smith `--model`, Codex `-m`, and no shell flag,
  before the recipe args.
- **Native profiles are imported read-only.** Smith's profiles (names, posture
  and description, from `smith config explain`) appear as `smith:<name>`.
  Codex's profiles (`$CODEX_HOME/<name>.config.toml`) appear as
  `codex:<name>`. Only model declarations are inspected in Codex config files;
  provider and credential values are skipped and never returned or printed.
- **Disable recipes:** `disabled_profiles` applies to native and custom names.
  Unknown names are allowed. `/api/profiles` includes `enabled` and nullable
  `model`; resolving a disabled recipe is a 400 error asking the user to enable
  it in Settings.
- **Profiles define setup.** New projects have default `claude` and `codex`
  profiles. Claude's description is "Plans, designs
  and writes specs and docs; no product code"; Codex's is "Implements and tests
  product code".
- **Resolution at dispatch:** an explicit `--agent`, then an explicit
  `--profile`, then the task's `profile`, then plain Claude.
- **Picking per task:** `treadle profiles` lists each profile with its agent,
  model, approval and `about`. Any agent can choose one with
  `treadle task create --profile`. There is no Roles section.
  The board shows the profile on each task, so the human can override it.

The main checkout is Default. Opening a project (`server --repo` or
`POST /api/projects`) starts no new agent and writes no `ROOT.md`. Explicit
`dispatch root --profile <name>` selects that profile in Default, with no task
brief or kickoff; shells work there as usual. Any agent can drive the board
with `help agent drive`, `watch` and the board commands. The guide includes
setup routes and works without a server. Legacy `orchestrator`, `root_role`
and `--no-root` input is accepted and ignored. Review profiles must exist and
be enabled; enabled review requires a profile.
TASK.md displays the selected profile and its description in place of a role.

`GET /api/models` is a cached best-effort suggestion list, not an allow-list.
Claude includes opus/sonnet/haiku 5.5, fable 5.1 and the opus/sonnet/haiku aliases.
Codex includes model declarations from config.toml and named config files plus
gpt-6.1-sol and gpt-6-astra. Smith reuses scoped resolved profile-model queries.
The cache refreshes with native imports every 10 seconds; free text is allowed.

## Session identity

Each dispatch records `session: {agent, id}` on the task, so the same
conversation can be resumed:
- **claude:** treadle generates the id and passes `--session-id`.
- **codex:** read from its hooks, or from its session store for that worktree.
- **smith:** read from `smith sessions list --project <worktree>` once it
  appears.
- **shell:** no session.

New agent runs persist a host incarnation and creation nonce before creating
a child, followed by its terminal/run target before kickoff. The host's
conversation binding follows the daemon's durable known session. Reconnect
authenticates that association before restoration or automation. A matching
live process keeps its PID, session, input generation and canonical grid. It
receives no restart nudge, kickoff, trust answer or retained tell. Uncertain
socket/auth/version/creation outcomes prevent a competing launch.

Manual workspace creation and prompt-less added agents persist `manual:true`
(default false for old records). They get no Treadle kickoff or injected brief,
including after wake; the environment and Claude status hooks remain available.
Agents explicitly dispatched in Default also receive no brief or kickoff.
Ordinary task creation/dispatch, reviewers and added agents with a prompt
remain automatic. Native/project instructions still apply.

Compaction keeps the session id. Automatic sessions must never lose the brief:
- Claude gets the short treadle brief through `--append-system-prompt`, which
  survives compaction. A `PreCompact` hook reports `compacting`, so the
  monitor does not take a long compaction for being stuck.
- Codex and Smith get the brief through their own instruction mechanisms
  where those exist.
- Treadle never disables auto-compact.

## Status

`max_workers` in `.treadle/config.json` limits active task agents, including
running reviewers. It defaults to 6, must be at least 1, and is re-read for
dispatch and review launches. Only live, unpaused, automatic non-shell task
agents use slots. Default agents, manually started sessions and shells do
not count. Completed agents still count while their processes remain active.
Automatic reviews wait for capacity. A blocked dispatch or manual review lists
the task ids using the slots and suggests hibernating, stopping or raising
`max_workers`. Paused agents always wake in place, even at capacity; lowering
the limit does not stop existing agents. Settings exposes "Max running agents"
on the Monitor page.

Status is derived, never stored:
- **`waiting` (Needs you):** a blocking dialog or a real question needs input.
  For idle Codex sessions, the latest completed turn's unanswered async question
  comes from the session log, with its options in the status detail and
  `Need::Reply`. A user message, new turn or renewed work clears it. Questions
  asked while working stay hidden until the turn ends; open steps alone do not
  count. Log paths and appended-byte offsets are cached in daemon memory, with
  bounded catch-up reads; restarting or waking derives the need again from the
  log.
- **Closing questions:** a finished turn whose last message asks something is
  also `waiting` with `Need::Reply`. Only the final paragraph outside code is
  read: it asks when it ends with `?` or contains "please confirm", "should I",
  "do you want", "which do you prefer" or "let me know". For Codex it is the
  completed turn's `last_agent_message`, unless an async question is pending.
  For Claude it is the transcript's last assistant text while the `Stop` hook's
  Idle stands and the screen is not busy; a hook's own Waiting keeps its
  detail. The detail and need show the paragraph's first line. The Claude
  result is cached until the transcript changes, and a reply's `Working` hook
  clears it. A task with no lead keeps the need with the human; a lead is told
  as for any reply need.
- **`stuck`:** the task claims to be working, but there has been no progress
  for `stuck_after_min` (default 10). Progress means any of:
  - a hook event;
  - a step event;
  - a change in the screen. Digits are normalized before screens are
    compared, so a ticking "Working (35s)" timer is not progress.
- **`hibernated`:** the agent is paused (`paused:true`, live PTY/memory retained)
  or closed (`paused:false`, known session retained), and it can be woken.

The full set: draft, starting, working, waiting, idle, stuck, hibernated,
done, exited.

Claude Code and Codex error recovery uses Waiting activity with a `retrying`
presentation while an automatic attempt is pending, without a human need.
Non-retryable errors and exhausted attempts use `agent_error` and Needs you.
See [Agent error recovery](contract.md#agent-error-recovery) for waits,
cancellation, crash continuation and Report details.

## Hibernate and wake

- **Hibernate** uses `hibernate: "pause"` by default: idle, quiet agents receive
  process-group SIGSTOP, retaining their real terminal and memory. `close` saves
  a snapshot and stops gracefully, freeing memory. `off` disables automatic
  sleep, while manual Hibernate still closes. Busy manual hibernation still
  closes; trust/approval dialogs remain Waiting in pause mode.
- **Wake** sends group SIGCONT to a paused process immediately, or relaunches
  a closed agent with its native resume flag and no kickoff. Closed previews
  show the saved live grids in a scrollable/selectable normal terminal buffer;
  an agent's in-memory scrollback is not saved, because its CLI keeps the
  conversation. Guests never borrow another agent's snapshot. A missing
  saved screen shows “No saved screen. Type to resume.”
- **Codex** keeps sessions loaded in its shared app-server daemon. Treadle never
  stops that daemon. Without a safe single-thread CLI unload, the thread is left
  loaded; archive is not used because it affects spawned descendants too.
- **Compaction:** never hibernate during one, manually or automatically. Wait
  until the `compacting` state ends. A compacted session resumes from its
  compact boundary: the summary plus later messages. Auto-compact stays on
  after wake because it comes from the user's Claude config.
- **Auto-hibernate:** `hibernate_after_min` (default 60) hibernates tasks that
  are finished (all steps done) and idle. It never hibernates a waiting task,
  and never a Default agent unless `hibernate_root` is set.
- **Restart:** hosted processes first reattach, including paused agents in
  place. A disconnected host closes a terminal only after 60 minutes without
  PTY output; continued output resets that timer. Its durable idle-close
  receipt restores the agent's saved screen and known conversation for explicit
  wake, with no automatic restore or message. Known dead processes keep the
  ordinary saved-session path; pre-host processes are never adopted.
  Pause mode restores at most `restore_limit` (default 8) known
  sessions, newest first and two concurrently. These are bare resumes, paused
  after a quiet visible screen. Finished reviewers stay closed. Failures retain
  the saved preview, and trust dialogs stay Waiting. SIGINT/SIGTERM shutdown
  continues paused groups, snapshots every live agent, then stops them.
  See [hibernation.md](hibernation.md) for decisions and limits.
- **Interaction wakes:** HTTP input or keystrokes on a frozen agent resume its
  known session once under the lifecycle lock, including root. A shared 4 KB
  queue holds input until a new screen settles, then delivers it once in order;
  later keys during warmup join the queue. Resize does not wake. Settled tasks
  ignore WebSocket input and return HTTP 409, while missing sessions retain the
  old terminal behavior. Stopping or replacing a run cancels queued input.
  Paused agents instead continue and receive human input immediately; focus,
  mouse and engine replies are still filtered out before any wake.

## Review gate

The other profile-based project setting is `review: {enabled, profile, close_after_verdict}` (off by
default). A complete, dispatched, unsettled task with at least one step gets a
review once its agent is idle or exited, outside compaction. The reviewer is a
guest in the same workspace, named `Review: <task title>`, with `review_of` set
to the target id. It reads the task's brief, diff vs base and commits, changes
no files, commits nothing, and finishes with exactly one absolute-path
`treadle review pass --summary "<one paragraph>"` or
`treadle review changes --summary "<issues, most severe first>"`.

The target's persisted review record contains reviewer id, state
(running/passed/changes/failed), summary, step count, and request/finish times.
Only the current reviewer's first verdict is accepted, via its local event file.
Process exit without a verdict derives failed: "Reviewer stopped without a
verdict". Verdicts already written before exit still apply when read. Reviewers
are not reviewed themselves; the same completion (`steps.len()`) is never
auto-reviewed twice. Completing added steps can trigger another review after
the current one ends. Worker limits are respected; automatic review waits for
capacity, while a launch failure is recorded without a retry storm.

An accepted verdict keeps the reviewer listed as **Review**. Once its final
output is quiet for 1.5 seconds, it follows the project's hibernation mode:
pause retains the process and scrollback, close saves a snapshot and stops the
process, and off leaves it running. Typing resumes a hibernated reviewer for
follow-up questions; a paused reviewer uses no worker slot. The tab's × closes
it under the usual agent-close rules. The previous verdict never releases a
resumed follow-up, and the shared Codex app-server is never killed.

Settings → Review → **Close reviewers after their verdict** sets
`review.close_after_verdict` (default `false`). When enabled, a verdict instead
closes and removes its reviewer automatically. The target's verdict and full
summary remain readable in the workspace report. Every new round starts a
fresh reviewer id and stops all previous reviewer terminals for that task,
preserving their records for reports. This keeps one listed Review agent per
task and isolates new rounds from old file-channel verdicts.

`POST /api/tasks/:id/review` manually starts one using the configured profile or
`{profile}`, even with the gate disabled. It returns the target Task and returns
409 while a review is running or the workspace is unavailable. Manual retry is
allowed after a prior result, including the same step count.

With review enabled, clients notify completion only when the review for the
current step count finishes: passed means ready, changes means review found
issues. Completing steps alone is not readiness, and failed review is not
readiness. Reviewer tool permissions still come from its selected profile;
read-only operation is enforced by its instructions, not a new OS sandbox.

## Prompt cache

The provider's prompt cache lives on the server and expires after its TTL: 5
minutes by default, 1 hour on extended caching. Each request refreshes it; a
live but idle process does not. So:
- Hibernating after the TTL loses nothing. That is why the default is 60
  minutes, at least the longest common TTL.
- Waking inside the TTL hits the cache only if the request prefix is
  byte-identical. The treadle brief passed to the agent (for example
  `--append-system-prompt`) must therefore be deterministic: no timestamps,
  counters or other values that change between launches. Wake must reuse the
  launch's model, profile, flags and MCP setup.
- Hibernation does lose in-process state: background shells, monitors and dev
  servers the agent started, and its MCP server processes. The conversation is
  kept.

## Restarts

Agent and Run launches use the standalone PTY host. Startup reconciles host
ownership before cold restoration, and Run tabs retain their tab ID,
generation and listener port without reserving or launching again. Quiet
orphan-closed shells and Run tabs remain closed until explicitly started.
Normal shutdown still uses its existing close path. A compatible server update
instead detaches through the machine update transaction and reattaches the same
processes, with no restart nudge or kickoff
([Machine server](../src/daemon/machine/SPEC.md)). The first release with the
host needs one interrupting restart; agents started before it are not adopted.
