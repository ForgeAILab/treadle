# Workspace names and id metadata

Captured and inspected on 2026-11-02 from the worktree's release app and matching
CLI, using a disposable `--fixture` window with an isolated HOME. Each capture
is 1441 × 920. The fixture process was closed after the captures.

| Capture | Inspection |
| --- | --- |
| [Sidebar conflict menu](sidebar-conflict-menu.png) | `report-pages` retains its full name, followed by muted `t2`. The conflict menu remains Open report, Resolve and Ignore. |
| [Report header and overlaps](report-header-overlaps.png) | The header reads `report-pages · t2`. The overlap names `home-page`, and the ordering action says `Land home-page's part first`. The Changes panel also uses `report-pages`. |
| [Merge held row](merge-held.png) | The held row uses `fixture-held`, matching the sidebar. Its short reason and Retry control remain readable, without another task-id label. |

The built-in collision preset could not start its stub agent: the seeded review
queue refused its dispatch. These captures instead use the basic fixture, with
the seeded reviewing task's review disabled, two new shell workspaces named
`report-pages` and `home-page`, and conflicting committed additions of
`src/daemon/views.rs`. Collision mode was Show. All setup changes stayed in the
temporary fixture. No merge or overlap resolution was requested.

The focused native tests passed: 45 app cases, including the rendered Status
marks guard, header id copying, and sidebar identity widths of 300, 95 and 60px.
Nine shared context tests also passed, including structured peer names containing
spaces. Daemon tests cover label/branch/title precedence, dependency reasons,
shared-part details, generated commit subjects and cursor labels. The iPhone's
Merge and workspace detail views display the daemon strings directly.

- Hard gate PASS: real fixture conflicts, inspected captures, a native copy test,
  and verified name priority when space shrinks.
- Purpose gate PASS: existing MUTED, SMALL_TEXT and spacing tokens distinguish
  copyable identifiers from workspace names; no new colour or token.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 preserve the compact workbench,
  its selected workspace and existing semantic status accents.
- Craft PASS: unchanged navigation and conflict actions, current structured peer
  names, passing rendered guards and a closed disposable fixture.
