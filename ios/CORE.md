# Core handoff

All types are in the `Treadle` app module; tests use `@testable import Treadle`.
Synchronized groups pick up Swift files in `Treadle/`, `Tests/` and `UITests/`.
Feature owners do not need to edit project source membership.

- `Wire`: version checks and snake-case coding. `EntityKey` always includes
  project ID. `RemoteTask.workspaceStatus` is canonical, including source task
  and agents/needs. Never derive another status from progress.
- `RemoteClient`: authenticated session/snapshot/action lookup, bounded generic
  GET for lazy detail, events and selected terminal sockets. Route paths are
  arrays of single segments. Tenant detail/terminal requests require project ID;
  session/snapshot/events are machine-scoped.
- `RemoteSocket`: preserves binary and text frames. I3 feeds binary frames as
  bytes, sends JSON with `sendText`, and owns the selected terminal socket's
  lifecycle. Close it on departure, background, Forget and revocation; never
  replay input after reconnect.
- `SnapshotStore`: `start(scope:)`, `stop()`, `refresh(scope:)`, cached snapshot
  with timestamp and observed connection. Foreground refresh, cursor resume and
  gap replacement are built in. Scope changes call `start(scope:)`.
  `onBaseline` seeds silent alerts and `onAttention` handles new transitions.
  Arrays are sets; use project-qualified keys and canonical merge positions.
- `ConnectionModel`: Keychain restore, selected Mac, store, pairing, drafts,
  foreground lifecycle and local alerts. Feature tabs share this model. The
  initial screen is connection settings rather than a simulated Board.
- `RemoteAction`: create a new value for each deliberate authorization; its
  initializer creates a fresh UUID and exact expected fields/nulls.
  `answer(option:need:task:)` rejects navigation-only options and prevents a
  host from answering a guest need. Use the actual source agent. I2 validates
  action-specific input and takes context from inspected detail.
- `ActionCoordinator`: pending blocks duplicate taps; labels preserve all six
  tell states. Failed/held/unverified drafts remain. A lost, stale or unknown
  result requires fresh state; `lookup` only GETs the outcome. After an explicit
  refresh call `didRefresh()`, then construct a new action for another
  authorization. Never resend an old request ID. Queue acceptance is not a
  landed merge.
- `LocalStateVault`: protected, backup-excluded snapshot/cursor/scope and drafts
  in Application Support. `ConnectionModel` connects callbacks and removes
  files on Forget. Bearers remain solely in Keychain.
- `ForegroundAlerts`: optional local sink, silent baseline, semantic dedup and
  current-answer suppression. Set `answering` while replying. Navigation is a
  hint: reconnect/refresh before showing authority. The notification delegate
  forwards the opaque target; `ConnectionModel.navigationTarget` exposes the
  refreshed destination for feature navigation. No background transport.
- Shared views: `TreadleRow` with an independent trailing-view slot,
  `StatusLabel`, `ConnectionHeader`, `ActionButton`, `LoadStateView`, and native
  segmented `SecondaryPicker`. Keep trailing buttons outside the row button.

`Fixtures/mobile/` is a byte-for-byte copy of `docs/mobile/`, bundled as a
folder to preserve paths and VT bytes. Unit tests validate manifest SHA-256
values. Contract changes update both originals and this owned copy so the
`ios/**` merge check is selected. `FixtureTransport` supports scripted HTTP and
ordered events without network or mutation retries. Debug `--fixtures` uses an
in-memory vault and labels the sample; `--offline` adds an unavailable-Mac
state. These launch flags are absent from Release composition.
