---
id: core-cli
type: submodule-design
title: CLI
parent: module-core
paths: ["src/main.rs", "src/client.rs", "src/guide.rs", "src/build_id.rs", "src/mcp.rs", "src/test_wait.rs", "src/test_wait_tests.rs", "src/skills.rs"]
status: active
---

## Responsibility

Own command parsing/help, client-side HTTP and file-channel access, the agent
guide and thin skill installation. Commands delegate board, session and
terminal behavior to their owning areas.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/main.rs`: binary entry point, command tree, dispatch and local spec
  list/validation commands.
- `src/client.rs`: daemon discovery, HTTP calls, terminal attachment and
  worktree-local event writes.
- `src/guide.rs`: setup/planning/driving guidance shared with agent briefs.
- `src/build_id.rs`, `src/mcp.rs`: binary build identity and MCP command bridge.
- `src/test_wait.rs`, `src/test_wait_tests.rs`: CLI test-wait harness and tests.
- `src/skills.rs`: discovery, status and marker-based install/removal of the
  setup, plan and drive skills.

## Interfaces

HTTP API supplies the remote contract. Board supplies spec scanning and the
watcher; Agents and sessions supplies hook/session data. Terminals owns the
terminal command implementations. Agent briefs and `help agent` read the
same guide. Settings and skills commands call the same installer.

## Invariants

- Local step/review/hook events work through files inside task worktrees;
  client actions elsewhere use HTTP. Help and local spec scans need no daemon.
- `status` prints project and spec names without rolled-up progress bars or
  step totals. Task rows retain their own done/total counts. `--long` adds full
  task titles with the same project/spec formatting; JSON retains all progress.
- Agent instructions name the executable by absolute path and preserve
  existing specs, draft review and the human merge/settlement decision.
- Skills status only reads. Explicit install/uninstall actions write only
  managed files, preserve unmarked files and report blocked/unsupported paths.
- An isolated skills `--dir` ignores the real home and `CODEX_HOME`.
- `task create --name <slug>` forwards the optional slug to the task API.
  Names are 2–40 lowercase ASCII letters, digits or hyphens, start with a letter,
  and have no consecutive or trailing hyphens. Invalid/taken names fail without
  suffixing. The task id remains `tN`; status adds nondefault recorded branches.
- `task create --approve-plan on|off` sends an explicit `approve_plan` boolean.
  With `--spec`, it updates an existing unstarted task and persists across
  metadata refreshes and first dispatch. See the contract's **Task-spec
  frontmatter** and **Request planning and approval** headings for precedence.
- Plan/drive guides tell agents to use the task-spec filename without `.md`,
  or its optional front-matter `name:`, for `--name`. Merge guidance uses the
  recorded branch rather than reconstructing one from the task id.
- Managers use `tell` for verified agent messages and `send` for raw keys.
  `tell` steers busy agents with Enter where supported, never overwrites a draft
  and reports delivered/steered/queued (exit 0), failure before typing (exit 4),
  or unverified paste/submission (exit 5; peek before resending).
  `tell --status <task>`, plain `peek` and `peek --json` expose messages still
  waiting, their kind and known receipt time. `wait --idle` reports
  blocked dialogs with exit 3; key-only answers and forced text are explicit.
  Dispatch resumes known exited sessions by default; `--fresh` starts over.
- Agent CLI maintenance requires an explicit `agents update` request;
  `agents versions` only reads installed and cached latest versions.
