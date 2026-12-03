---
id: module-core
type: module-design
title: Core
parent: architecture
status: active
---

## Responsibility

The `treadle` Rust binary runs the per-project daemon and CLI; its second
binary, `treadle-pty-host`, holds hosted terminals. Together they own the
board, agent processes and terminals, and serve the native App, iPhone and CLI. The ten features below divide that work.

## Owned files

This overview owns `src/SPEC.md`; it owns no Rust files directly. Every Rust
file in `src/` belongs to exactly one child, including tests beside their code.
Each child owns its spec document; shared use does not imply shared ownership.

| Feature | Spec |
| --- | --- |
| Board | [board.md](daemon/board.md) |
| Merge queue and checks | [SPEC.md](daemon/merges/SPEC.md) |
| Review | [SPEC.md](daemon/review/SPEC.md) |
| Memory | [SPEC.md](memory/SPEC.md) |
| Computer use | [SPEC.md](cua/SPEC.md) |
| Machine server | [SPEC.md](daemon/machine/SPEC.md) |
| Agents and sessions | [agents-and-sessions.md](daemon/agents-and-sessions.md) |
| Terminals | [terminals.md](../docs/modules/terminals.md) |
| HTTP API | [SPEC.md](daemon/SPEC.md) |
| CLI | [cli.md](../docs/modules/cli.md) |

## Interfaces

App, iPhone and remote CLI actions use [the HTTP contract](../docs/contract.md).
Agents report through their worktree's event files. The daemon's shared `App`
connects the submodules; their specs distinguish routing from domain behavior.

`specs.rs` shares task-spec parsing between CLI and daemon. Explicit
`task create --spec` imports the file's definition, and the first dispatch
refreshes it and requires `status: active`. `TASK.md` renders the board copy,
acceptance and current steps; later dispatches do not read the source file.
Review verdicts carry typed acceptance rulings validated against that copy.
`treadle show <task> [--json]` exposes steps, verification, acceptance and review.

## Invariants

- Keep `module-core` stable: existing board tasks can still attach here.
- `state.json` is the board's source of truth; clients consume derived views.
- The daemon publishes one workspace presentation and one merge-item status.
  `Gate` is derived from existing work, review, merge and settlement facts on
  every read; it is never stored or migrated. The shared pure `display()` owns
  display precedence and vocabulary. App and CLI render its result and use
  raw records for behaviour, history and agent activity only.
- Workspace status includes each participating agent's identity, current
  activity/step and typed need. Pending plans keep work open across members;
  exited manual guests without steps do not decide the workspace status.
- Task-spec status is draft/active approval, never progress. Workers update the
  board through events; only reviewer verdicts rule on acceptance criteria.
- The separate `treadle-pty-host` binary owns agent, shell and Run tab PTYs
  and their headless models; the daemon keeps their policy, sessions and
  status and owns check PTYs directly. The host's sources belong to
  [Terminals](../docs/modules/terminals.md); the update handoff and host
  generation policy belong to [Machine server](daemon/machine/SPEC.md).
