---
id: app-notifications
type: submodule-design
title: Notifications
parent: module-app
status: active
---

## Responsibility

Own notification transition detection, delivery and click events. Use native
macOS notifications for the bundle and the existing command fallback for the
bare binary. Core owns task readiness and review state.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `app/src/notifications.rs`: transition tracking, preferences, delivery
  selection and fallback commands.
- `app/src/notifications/macos.rs`: permission, notification submission and
  native click callback plumbing.
- `app/src/notifications/activity.rs`: selected workspace, active window and
  terminal typing observations from GPUI events.
- `app/src/notifications/hold_tests.rs`,
  `app/src/notifications/view_tests.rs`: in-view and injected-clock hold tests.
- `app/src/notifications/fixtures/`: retained notification verification evidence.

## Interfaces

Sessions supplies polled tasks/configuration. Settings exposes delivery
preferences and the test action. App startup initializes native integration;
Windows and projects consumes click events to select the correct task.
Sessions also passes foreground selection and terminal typing state to the
detector, and schedules its next release deadline independently of polling.
Read the app-only `notify.hold` policy from the raw global/project layers in
`/api/config/scopes`; the daemon's typed notification settings omit this key.

## Invariants

- The first successful snapshot establishes a baseline; notifications are
  edge-triggered rather than replayed on every poll.
- With review enabled, notify readiness only for the current completed
  review; step completion and failed review are not readiness.
- Keep the bundle identity `dev.treadle.workbench` stable. Permission and
  submission failures remain visible through the existing test result.
- Notification clicks activate/select existing work, waiting for state when
  needed; they do not launch another agent.
- Consume edges silently for the selected workspace in the frontmost Treadle
  window, including its agents. Looking away never replays those edges.
- Waiting/reply, stuck and plan approval events bypass holding. Finished,
  review-result and held/failed-merge updates use the non-urgent tier.
- `notify.hold` defaults to true when absent. While Treadle is frontmost,
  terminal input within the last 10 seconds holds updates. Use existing app
  keyboard and window events, without global event taps.
- Release at the first of 10 seconds of quiet, workspace/project selection
  change, backgrounding or 90 seconds from the first held item. Replacing an
  item preserves that cap. An injected monotonic clock drives detection tests.
- Drop pending items when their task disappears, their edge changes, their
  notification preference is disabled, or their workspace comes into view.
  Keep only the latest eligible item for each task.
- Release one or two held items individually. Collapse three or more into one
  summary with the first item's click target and all titles/statuses.
- The shared Settings switch reads/writes `notify.hold`. A live false value
  flushes the hold and restores immediate update delivery; in-view suppression
  and edge tracking continue to apply.
