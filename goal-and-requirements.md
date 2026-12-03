---
id: goal
type: goal-and-requirements
title: "treadle: a workbench for teams of CLI coding agents"
status: draft
---

## Goal

A desktop workbench where one person runs a team of CLI coding agents on one
repository. Any agent the user chooses can turn a goal into a spec graph and a plan of
tasks. Each task runs as a real CLI agent (Claude Code, Codex, Smith, …) in its
own git worktree and its own native terminal. The human sees progress at every
level, from the goal down to a single step, and steps in only when an agent
needs them.

## Users

Developers who already use one or more CLI agents and want several working in
parallel without losing track or control. It is single-user and local, macOS
first.

## Position

treadle is an alternative to ThinkRail. It keeps the spec-first core and reads
ThinkRail's spec format as is, so a repo specced in either tool works in both.
It differs in four ways:

- **You bring your own agents.** Any CLI agent runs in its own TUI, unmodified;
  no single embedded agent.
- **Profiles describe the work.** Named recipes combine an agent, model and
  approval policy with a description agents use to choose workers.
- **Many workers run in parallel**, coordinated through the same board and CLI
  by the human or any agent they choose.
- **Progress comes first.** The board runs goal → architecture → module → task
  → step, and agents waiting on the human come forward in a needs-you queue.

## Requirements

1. **Board.** Modules come from the spec graph and tasks hang under modules.
   Steps check off as agents report them, and progress rolls up to the goal.
   A task's status is derived from its steps and its agent; it is never stored.
2. **Native agents.** Each task's agent runs unmodified in a real PTY in its own
   worktree on branch `treadle/<task>`. The human can watch it and type into it
   at any time, from the app or from their own terminal (`treadle attach`).
3. **Agent-driven board.** Any chosen agent can write specs, choose profiles,
   create tasks, dispatch them and monitor through the same CLI the human uses.
   `help agent drive` teaches the workflow without a running server. Opening a
   project starts no agent. The main checkout is Default for shells and explicit
   profile dispatch, with no task brief or kickoff. The board survives restarts.
4. **Durable agents.** Agents survive an app restart or upgrade. An agent whose
   process ended can be resumed into its own session, not just restarted. A
   hibernated agent keeps its session and its last screen; waking it, or just
   typing into it, resumes the same conversation. Stopping a task stops its
   agent's work, including agents that run sessions in their own daemons.
5. **Needs-you.** Every agent waiting on the human appears in one queue, with an
   OS notification and a badge. Common prompts (approve once, approve for the
   session, deny) can be answered from the queue.
6. **Review and ship.** Every finished step has a summary, a verification
   (`check → result` or "not verified") and a commit. When the project's review
   gate is on, a chosen profile reviews each finished branch and passes it or
   lists issues before the human is told the task is ready. Finished tasks enter
   a review lane showing the step summaries beside the diff, and from there they
   are merged or turned into a pull request. Conflicts surface there too.
7. **Specs.** Onboarding has two paths: interviewing the human for a new
   project, or importing an existing codebase. Specs can be read in the app,
   and the spec graph stays compatible with ThinkRail.
8. **Profiles and policy.** A profile is an agent, a model, an approval policy
   and a description agents read to choose one. Custom and imported
   native profiles can each be turned off. Per project, an optional profile
   reviews finished branches. Tasks can depend
   on other tasks, and the dependencies are enforced at dispatch.
9. **Scale.** Six concurrent workers by default. Retained in-memory terminal
   history shares one machine-wide budget: every agent always starts, and with
   more agents each keeps less old scrollback. Agents keep about 1 MiB of recent
   history each; older shell and Run tab history is kept compressed on disk,
   up to 100 MiB per shell. Live screens are never trimmed, and memory never
   refuses or limits an agent. Only terminals on screen render.
10. **Install.** A signed macOS app that bundles the `treadle` CLI.

## Non-goals

- **Not a code editor.** It shows files and diffs and opens your editor for the rest.
- **No hosted models.** Agents bring their own providers and credentials.
- **No multi-user or cloud.** No shared boards, no remote workers.
- **No Windows or Linux desktop builds.**
