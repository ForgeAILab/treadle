# Projects in one window

A project is a repository's **main worktree** or a plain folder, as a tenant of the machine server. A window can
attach several projects; task ids are local to each project, never global.

## State and selection

- `Project` owns its endpoint, state, terminal engines, tabs, workspace groups,
  menus, pollers, connection state and notification baseline. Its existing
  workspace UI keeps working inside that boundary.
- `Attach` owns the project list and selected project. Each project remembers
  its workspace and active tab. Switching never dispatches, wakes or stops an
  agent. Background terminals are retained but not focused or painted.
- Persist `{projects: [{path}], selection: {project, workspace, tab} | null}`
  in `~/Library/Application Support/Treadle/projects.json`, best effort and
  atomically. Missing/malformed files mean an empty list. Accept an older bare
  `[{path}]` list too. `TREADLE_URL` adds a temporary project for this run only.

## Open, attach and close

The Projects header has **+ Open project…**, using the native directory picker.
Resolve the chosen directory through Git's common directory and main-worktree
listing, so selecting a linked worktree opens its owning project. Duplicate
paths produce an inline error. A plain folder opens an in-app initialization
dialog first; nothing in the chosen folder is changed until an action is chosen.

The sidebar follows the server's open projects from its lease pushes
(`server_projects.rs`), not a poll. Listed projects missing from the sidebar,
on connect or later, are added unselected and saved; Scratch stays Home. Rows
only ever join: a project closed elsewhere keeps its row until closed here.
Closing a project the server still lists keeps it out until the server stops
listing it, since the close request can fail. Fixture windows skip this;
pushes wait while a URL project has not learned its repo yet.

## Plain folders and initialization

The dialog uses the kit's centered Dialog, with the title “<folder> isn't a git
repository”. Explain that workspaces need Git while agents can work directly
in the folder. A checkbox, “Make a first commit with the current files”, starts
checked unless a secret-like name is found. Show the prospective added-file
count, excluding `.treadle/` and respecting `.gitignore`. Warn for more than
1,000 files or names matching `.env*`, `*.pem`, `*.key`, or `id_*`; list at most
three secret-like names. Inspect names only, never secret contents.

Initialize git runs init, excludes `.treadle/`, and optionally adds/commits the
current files as “Initial commit”. Errors remain in the dialog; failed commits
leave Git initialized. The user can retry or uncheck the commit option.
Open without git attaches a folder project; Cancel and Escape change nothing.
When opened from an existing folder project's menu, omit Open without git.

Folder projects use the normal folder icon with a muted “folder” caption.
Default reads “<folder> · no git”. Its empty page has only the project-folder
agent card. New workspace is disabled with “Workspaces need a git repository”;
Changes reads “Not a git repository”. Both project menus offer Initialize git
repository…. Successful initialization refreshes the existing daemon/project,
preserving agents. An unborn repo can run Default agents, but New workspace
shows “Make a first commit; workspaces branch from it.” inline.

Reuse the machine server, opening tenants with `POST /api/projects {repo}`.
Each endpoint carries its `X-Treadle-Project` identity on the shared private
socket. If no server is available, start bundled `treadle server --repo <path>
--no-root` with `setsid` and hold its heartbeat lease. Wait up to 10 seconds for
a verified marker. The machine lock prevents double starts. Closing a project
removes the saved attachment and calls DELETE to hibernate that tenant. Normal
app quit releases the lease and hibernates all tenants; a crash allows the app
setting's grace period for reattachment. Working agents resume with a nudge on
relaunch unless the app preference is off. Idle agents stay hibernated.

Resolve the CLI beside the app first, then `TREADLE_BIN`, then the unbundled
checkout's `../target/release/treadle` or debug build, then PATH. Bundle and
sign the CLI with the app; never expose the signing identity.

## Tree and empty window

```
PROJECTS                               +
▾ [folder•] agents-lab                 + ⋯
  ▸ [house•] Default
  ▾ [branch•] Render tests              2/4
       [claude•] Claude
▾ [folder•] another-project            + ⋯
  ▸ [house•] Default
```

Use the existing tree geometry, badges, hover actions and no project total.
The **+** on a project opens its workspace form. **⋯** has Reveal in Finder,
Copy path, Close project; right-click adds New workspace… first. While the
machine server is Stopped, the project has a red badge and Start server in both menus. Other projects stay
usable. Shared sidebar scrolling and per-project expansion survive selection.

With no projects, show a short sidebar prompt and Open project… button. Center
the existing muted wordmark and one Open project… card, with the same size,
focus style and wrapping rules as workspace empty pages. Loading and errors
stay distinct. No new colours or illustrations.

## Project-aware surfaces

The selected project owns the title breadcrumb/connection, Specs, Changes,
terminals, report and Settings config. Settings names the project. Switching
with a dirty draft offers Save and switch, Discard and switch, or Cancel inside
Settings before changing selection; in-flight responses cannot cross projects.

Sessions spans all projects, adds a Project column, and scopes row actions by
project plus task id. Notifications have independent baselines/config per
project, put the project name in their title, and carry a qualified click target.
Closing a project drops its pollers and viewer sockets after hibernating its processes.

## Verification

Refactor the existing single-project view first and keep its tests green.
Then cover list persistence/corruption, binary precedence, live/stale markers,
selection isolation and merged Sessions. A headless integration test opens two
temporary Git repos on one private leased server, verifies identities and reuse,
then terminates only that test server. Native picker/window rendering and
signed-bundle launch need a later manual check; do not launch the GUI here.
