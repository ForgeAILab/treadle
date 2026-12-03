---
id: app-sessions
type: submodule-design
title: Sessions
parent: module-app
status: active
---

## Responsibility

Own the native Sessions view and status-bar monitor panels: project/agent
activity, process/usage totals and lifecycle controls. Display daemon state;
Core owns status derivation, measurements and hibernation policy.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `app/src/monitor.rs`: monitor panels, session rows, filters and actions.
- `app/src/monitor/projects.rs`: multi-project Sessions table and selection.
- `app/src/monitor/usage.rs`: memory totals and their read-only breakdown.

## Interfaces

Windows and projects supplies project entities and opens selected workspaces.
App supplies transport, common styles and menus. Settings supplies monitor
and notification configuration; Notifications detects eligible transitions
from polled task views. Lifecycle actions use Core's HTTP API.

## Invariants

- Keep the daemon's task/session identity and reported status. The Sessions
  view may include guests that are grouped under an owner in Projects.
- Lifecycle controls send daemon commands; the app does not signal agent
  processes directly or stop a provider's shared daemon.
- Scope polling and results to the relevant project/view, keeping connection
  failures visible. Selecting a row opens the matching workspace/agent.
- The header's single memory number uses `totals.usage.total_rss_mb`, including
  the server, PTY hosts, agents, Shells and Run, checks and leftover hosts.
  Across projects on one server, count server and host figures once and sum
  project process trees. Unavailable or older-server measurements show an
  unavailable value, never a partial total or a fabricated zero.
- Clicking the memory total opens a compact, read-only popover with Server,
  PTY hosts · N, Agents, Shells and Run, and Checks. Reuse rounded MB formatting;
  `approximate` adds `~` to the total and Agents. Include Leftover hosts · N
  only when its count is positive, with memory and a muted ⚠ whose tooltip is
  `Left behind by tests or another Treadle home`. Rows gain no host indicators
  or actions.
- The total uses the existing ghost Button's focus and accessible label;
  Enter/Space open the popover, Escape dismisses it before Sessions, and focus
  returns to the total. The header wraps at compact widths. Existing system
  focus outlines retain a dark button surface so muted text remains legible.
  System type, SMALL_TEXT, MUTED ink, POPOVER/BORDER surfaces and SPACE_1/2/3 spacing
  preserve the header hierarchy and the app's fixed dark material under both
  native appearances. ENERGY 1 / RHYTHM 1 / MOTION 1; no extra header metric,
  badge, chart or animation is needed.

## Verification

`projects::tests::sessions_memory_uses_whole_total_and_reveals_groups` opens the
real Sessions renderer, checks the total and all six accessible group labels,
then checks Escape, focus restoration, Enter and live removal of leftovers.
`usage::tests` covers shared-server deduplication, independent servers, missing
measurements and measured zero. Old or null `usage` fields remain compatible.
Native captures and reproduction instructions live in
[`sessions-usage`](../../docs/fixtures/sessions-usage/README.md).
