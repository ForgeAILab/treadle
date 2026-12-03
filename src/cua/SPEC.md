---
id: core-cua
type: submodule-design
title: Computer use
parent: module-core
status: draft
---

## Responsibility

Execute computer-use operations in the daemon outside worker sandboxes. Own
native window discovery, capture, input, permission observations, image
delivery and the computer-use CLI/HTTP surface.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/cua/`: service, capture/delivery, native helpers, permission probes,
  fixtures and tests.
- `src/daemon/cua.rs`: computer-use routes and response delivery.
- `docs/computer-use-checks.md`: native acceptance checks.

## Interfaces

HTTP API exposes the service to CLI and App; Review uses it for visual evidence.
Native macOS APIs provide window/input/capture operations. Permission results
feed App's setup and Settings surfaces.

## Invariants

- Capture targets a specific window and records the successful backend.
  Treat permission observations and working capture as separate evidence.
- Window discovery reports `onscreen` and lists on-screen windows first.
  Every pid target resolves to that process's largest on-screen window by area;
  a pid with no on-screen window reports that it has none yet.
- Capturing an explicit off-screen window reports its visibility, before any
  permission check. Capture errors name Screen Recording only when the live
  probe reports `denied` or `not_working`. A null image with a `granted` probe
  names the window and reports that capture returned no image.
- Require the appropriate live grant before input or capture. Report missing
  or non-working access explicitly; never change system permission settings.
- Keep launched fixture processes and their data isolated from real projects.
- Close, task stop and server shutdown end each launched group with SIGTERM,
  then SIGKILL after 3 s; one shutdown shares a single deadline.
- `reap.rs` uses only std, libc and serde_json: the app's fixture teardown
  compiles it too. Its startup sweep removes only fixture runs whose app and
  server have both exited, after ending the groups under their HOME.
- Input is limited to live processes launched by the calling task. Screenshots
  and AX reads remain available for other windows. This policy is fixed.
- Quit and session shortcuts require explicit force; force never bypasses
  launch ownership. Refusals include a code and safe retry status.
- AX views preserve full-tree indexes, omit frames unless requested, and
  return a task/window snapshot id. Qualified element refs must match that
  snapshot; live role, label and window identity are checked before input.
- Every input receipt carries capped AX and same-process window changes,
  distinguishing unavailable readback from no observed change. An unverified
  or possibly delivered action is unsafe to retry blindly.
- Input and capture failures remain visible errors; never report unverified
  delivery or a failed capture as success.
