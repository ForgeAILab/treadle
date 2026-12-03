---
id: core-http-api
type: submodule-design
title: HTTP API
parent: module-core
status: active
---

## Responsibility

Compose the per-project tenant, shared `App`, HTTP router, errors and
persistence helpers. Own the client contract and configuration routes.
Domain handlers stay with their features, even
when they are HTTP or WebSocket entry points.

`TaskView.workspace_status` is the display contract: derived `gate`, key,
name, detail, colour, source task, typed `needs`, agent who/now/needs and
`merge { key, name, position }`. Merge positions are optional positive numbers;
unnumbered intent is null. Agent reports carry the same status for rendering
when a live task view is absent. Legacy run/phase fields remain compatible
transport data, not alternative workspace labels.

Plan submission waits for an optional `events_through` file-channel offset
before validating the current work gate, then returns a confirmed task or a
readable error. Plan approval accepts an optional profile: it moves pending
steps to a new guest in the same workspace, retaining completed research.
Neither flow adds a persisted gate, transition log or events endpoint.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/daemon/mod.rs`: tenant startup/shutdown wiring, router,
  shared state and persistence helpers.
- `src/daemon/config_routes.rs`, `src/daemon/config_scopes.rs`: configuration, profiles, model suggestions
  and skills endpoints.
- `src/daemon/store_writer.rs`, `src/daemon/slow_requests.rs`: persistence
  writers and request timing.
- `src/daemon/worktree_size.rs`: the shared worktree size estimate, the
  per-project measuring thread and the in-memory `worktree_bytes` and
  `disk_free_bytes` cache behind `/api/state`.
- `docs/contract.md`: HTTP payloads, errors and terminal WebSocket protocol.

## Interfaces

Wire the feature handlers into each tenant router. Machine server owns the
outer server, lease and tenant routing. App, Web and CLI consume the same contract. Configuration routes
use Agents and sessions' validation/imports and CLI's skills installer.

## Invariants

- A tenant holds the project lock; a Git project is served from its main
  worktree. Plain folders also work, with Git-only operations rejected.
- Shared helpers serialize board mutations and persist records; they do not
  define a second board model or a second profile policy.
- WebSockets use the terminal protocol in the contract; stream/input behavior
  belongs to Terminals. Startup attaches hosted terminals and reconciles durable
  exits before restoration. Machine update preparation/detach/acknowledgement
  wiring shares one machine observation with state and project summaries; it
  creates no persisted task/workspace status. Intentional shutdown still closes
  tenants, while a committed update detaches without stopping their children.
