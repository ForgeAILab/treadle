# Settings scope and copy review

Before captures use the saved source snapshot of `749a421`. After captures show
this branch's Settings changes. Each image came from a fresh isolated fixture launch through
`treadle cua`; each fixture process was closed after capture. The Settings
window is 900 × 750 logical points, with its native edge included in the PNG.

| Page | Scope | Before | After |
| --- | --- | --- | --- |
| Projects | Project | [Before](before/projects-project.png) | [After](after/projects-project.png) |
| Projects | All projects | [Before](before/projects-all-projects.png) | [After switching scope](after/projects-all-projects.png) |
| Profiles | Project | [Before](before/profiles-project.png) | [After](after/profiles-project.png) |
| Profiles | All projects | [Before](before/profiles-all-projects.png) | [After](after/profiles-all-projects.png) |
| Workspaces | Project | [Before](before/workspaces-project.png) | [After](after/workspaces-project.png) |
| Workspaces | All projects | [Before](before/workspaces-all-projects.png) | [After switching scope](after/workspaces-all-projects.png) |

Projects and Workspaces are absent from All projects after this change.
Their All projects captures intentionally show the Profiles fallback after
clicking the scope switch. The daemon, project configuration-file row and
workspace controls are absent from that scope's navigation and search.
Projects contained no project-folder list to retain globally. The header's
Edit config.json action still opens the selected scope's configuration file.

The project captures show daemon details and all four workspace settings in
their owning project. Profiles retains global, project and overridden source
labels without the explanatory paragraph. Workspaces keeps only the notes
about existing folders, when setup runs and hiding Run when its command is empty.

The baseline exposed an overlapping daemon URL. The after capture shows the
URL truncated within its control column; its full accessible value is retained.
The [narrow capture](after/projects-narrow.png), at 730 × 570 image pixels,
also keeps the URL and its label apart.

## Remaining pages and details

Every Settings page was read in source and inspected through its fixture's
accessibility tree and screenshot. These additional captures cover the rest:

| Page or state | Capture |
| --- | --- |
| Review | [Project](after/review-project.png) |
| Monitor | [Project](after/monitor-project.png) |
| Safety | [Project](after/safety-project.png) |
| Notifications | [Project](after/notifications-project.png) |
| Delivery | [App-wide page in project scope](after/delivery-project.png) |
| Permissions | [App-wide page in project scope](after/permissions-project.png) |
| Agent skills | [App-wide page in project scope](after/skills-project.png) |
| Terminal | [Project scope](after/terminal-project.png), [All projects, scrolled to Behavior](after/terminal-all-projects-behavior.png) |
| Settled tasks | [Project history](after/settled-project.png) |
| Editable profile | [Advanced fields](after/profile-editor-advanced.png) |
| Native profile | [Read-only detail](after/profile-native.png) |

The isolated home has no installed agent skills. Its availability messages
come from the shared installer and are not an installation failure caused by
this change. No skills were installed and no system grants were changed.

Mouse scope switching selected Profiles and removed all three project-only
pages from All projects. Typing `worktree_setup` found Setup command without
putting the key into the row's text; Escape cleared the search. The profile's
Advanced button opened Extra arguments (JSON). Clicking the Terminal Behavior
destination scrolled to its rows. The native profile stayed read-only.
In this environment Tab kept focus in Search settings; this pass does not
establish native Tab navigation to scope buttons. Automated scope, picker and
focus tests remain part of the passing app suite.

## Verification

The root and app suites, daemon-leak fixtures and isolated performance test
passed through `treadle check --all` (`t128-49.log`), with zero Rust compiler
warnings. The last copy review removed the Option as Meta description because
it repeated the title, and its detail capture was refreshed. The final
committed-tree check after that edit is recorded on the task board.

Regression tests cover every page's scope, hidden navigation/search entries,
project configuration paths, workspace writes after leaving All projects,
hidden search aliases, rendered row copy and long URL geometry/accessibility.
The release app build passed. Captures were opened and inspected, including
the narrow window and both profile detail states.

The design/copy gate for the changed surface:

- Hard gate PASS: inspected captures show readable labels and controls, with
  long paths bounded; no new assets, claims, links or inert controls were added.
- Purpose PASS: project ownership determines scope; notes explain consequences
  that the controls do not; the shared 220px width prevents URL overlap.
- Liveliness PASS: the existing ENERGY 1 / RHYTHM 1 / MOTION 1 settings design,
  blue selection treatment and section spacing are preserved.
- Craft PASS: scoped-write, copy, layout and app tests pass; fixture clicks,
  search and Escape were exercised; fixture windows were closed.
