# Workspace state fixtures

Captured from the live daemon on 2026-10-31 at 07:32–07:40 EDT, base `60a952f`,
for `docs/research/state-model.md`. They were trimmed to the state fields of
t1 and t237–t239, with no prompts or steps.

- `state.json`: `treadle status --json`. t237 and t238 are on their work
  step (`progress.done` 0) and running their own `treadle check`. Both read
  `workspace_status.key` `merging`, colour green, name `Checking · …`. Their
  `status`, `activity_status` and `phase` all say `working` (case 1). t1 is a
  manual guest of the Default workspace, exited since day one, and unsettled
  (case 6).
- `merges.json`: `treadle merge --status --json` at the same time. All three
  tasks have `merge.state` `queued`, `merge.queued` true, `merge.position` null
  and reason "Still working", but each queue item's top-level `position` is
  `0`. t239's `workspace_status` says `working` (case 2).

The reproduction tests in section 2.3 of the research doc assert the same
shapes against `test_support::app()`.
