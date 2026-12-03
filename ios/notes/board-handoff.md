# Board integration

I4 can place `BoardView(store:macName:client:sampleData:initialPath:terminalDestination:)`
in the Board tab. It owns its NavigationStack. Pass I0's existing SnapshotStore;
Board does not start a second subscription. Pass an authenticated RemoteClient
for detail reads, using the selected Mac credential and Core's pinned TLS transport.
A missing client produces an inline unavailable error when a reader is opened.
The shared Mac/scope selection and foreground lifecycle remain with composition.

`initialPath` accepts project-qualified BoardRoute values. A refreshed navigation
target can use `.workspace(EntityKey(projectId:id:))` or `.agent(...)`. For a
retained report whose task has left the snapshot, open
`BoardWorkspaceView(store:key:client:navigate:)` with its known project/task key;
it can read report facts independently of a live worktree.

`terminalDestination` receives BoardTerminalTarget, containing project-qualified
terminal/workspace keys, kind, title and whether the preview is retained. Inject
I3's visible terminal here. The default destination is explicitly labeled
“Terminal view pending integration”. Neither Board rows nor that placeholder
open a terminal socket, wake a process or send input.

Debug `BoardHarness(store:client:)` exposes the sample-data entry without changes
to App, Core, Shared or the project. BoardViewTests also hosts actual feature
routes in a simulator window; the evidence capture protocol and inspected PNGs
are under `ios/Tests/Board/Evidence/`.

Status names, details, keys and color roles come directly from the snapshot's
WorkspaceStatus. The existing Shared StatusLabel supplies its symbol mapping.
Workspace rows retain merge context; each agent row renders that agent record's
own canonical WorkspaceStatus. There is no derivation from phase, progress,
terminal text or another agent's record. C0's fixture still contains an inherited
host need; Board preserves that snapshot and links to its source task.

Steps use the snapshot. Selecting visible Changes fetches a patch; opening Report,
Evidence or a log fetches only that resource. Full file buttons are available for
settled tasks and call only the settled-file endpoint. Current snapshot settlement
takes precedence over older report facts. Image evidence is labeled as retained
on the Mac because the remote allowlist does not authorize reading its local path.
Checks show the daemon's recorded state/command; logs use the retained-log API.

Detail responses are capped at 2 MiB, diffs at 1 MiB. Log requests use at most
64 KiB decoded bytes; displayed buffers stop at 256 KiB. Chunk identities,
offsets and replacement/truncation resets are validated. Failed refreshes retain
successful resource data and show the error next to that resource. Reader tasks
cancel when their view leaves; code scrolls horizontally and prose wraps.

Focused acceptance: 17 Board simulator tests pass. The final Treadle check runs
against this committed tree and records its authoritative result in step 4.
Only feature and Board-test paths changed. No live daemon or user projects were
used, and no merge was queued.
