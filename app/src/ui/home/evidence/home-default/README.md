# Home Default fixture review

Home follows the existing workbench direction in `app/DESIGN.md` and the flat
iPhone list style in `ios/DESIGN.md`: ENERGY 1 / RHYTHM 1 / MOTION 1. Shared
workspace rows, House marks, activity dots and tab controls make Default behave
like a project's Default. Existing system type, spacing and semantic ink keep
the overview and workspaces in the same hierarchy.

All images below were opened and inspected. Mac captures use the normal debug
build and the unmodified toolkit. Phone captures are XCTest attachments from a
task-owned iPhone 16 Pro simulator running iOS 18.6. The simulator was shut down
and deleted after testing. All projects and task data are disposable fixtures.

## Inspected captures

| Capture | Verified |
| --- | --- |
| [Mac Home and workspaces](home-workspaces-mac.png) | Home owns Default, Shell 1 and Notes in the sidebar. The overview has its own Default and Notes rows, three actual project cards and the existing project scope capsule. No separate Scratch project or card appears. |
| [Mac Default terminal](default-terminal-mac.png) | The standard Shell 1 tab, tab controls and Default sidebar row are present. `pwd` prints the fixture's isolated `home/.treadle/scratch` directory. The title identifies Home, Default and no git. |
| [Mac Default actions](default-actions-mac.png) | Closing Shell 1 reveals the ordinary folder-project Default page, with New workspace and the standard installed-agent and shell choices. |
| [Mac settled workspace](home-settled-mac.png) | Settling Notes removes it from the active Home rows and increments Home's Settled count to one. The workspace folder copy was removed; Default remains. |
| [iPhone light](home-light-iphone.png) | Home lists Default, its real shell and Notes above the two actual projects. There is no duplicate Default agent or Scratch project card. |
| [iPhone dark, accessibility3](home-dark-large-iphone.png) | The same hierarchy remains readable at large Dynamic Type. Rows wrap vertically within the native scrolling list. |

## Checks and interactions

- `GPUI_A11Y_ACTIVE=1 cargo test --manifest-path app/Cargo.toml --offline --bin treadle-app ui::project_window::home`: 7 passed.
- The accessibility-active test reproduced the duplicate-node panic before the
  mark-scope fix. Both leading and trailing non-Plan status marks had the same
  ID. Leading marks now have a workspace-specific scope, preserving the existing
  Plan IDs. Native AX activation and subsequent navigation also passed.
- Focused Settings Projects tests: 4 passed. Saved-project tests verify that
  loading an existing Home backing entry leaves the saved file unchanged.
- Selected simulator tests: 15 passed, covering BoardHomeTests,
  BoardNavigationTests and the Home light/dark capture test.
- Live Mac input opened Home, selected its Default, created a shell with Cmd-T,
  entered `pwd`, closed the shell tab and returned to Home. AX and screenshot
  readback verified those actions. Tab navigation also changed focus.
- New workspace opened the ordinary folder workspace form, including Folder
  name, and Cancel dismissed it. The matching fixture CLI created Notes as a
  separate shell workspace. Its real folder copy appeared under Home, then
  `settle t1` returned Done and removed that copy. No vendor agent was launched.
- The fixture app was explicitly closed and reaped with `treadle cua close`.
- `git diff --check`: passed. The final committed-tree check is recorded by
  Treadle in step 4.

## Design gate

- Hard gate PASS: inspected Mac and phone captures have no horizontal overflow
  or clipped controls; the 720px Mac reflow test passes. Counts and status labels
  come from daemon snapshots. Empty, loading and error states retain the shared
  components. AX queries, Tab, Cmd-T, terminal input and native control actions
  verify keyboard and accessibility behavior. No fabricated product claims or
  new visual assets were introduced.
- Purpose gate PASS: House identifies Default; branch and archive marks retain
  their existing meanings. System type serves navigation and monospace serves
  filesystem and terminal content. Existing opaque surfaces, row hover and
  semantic status ink preserve the workbench hierarchy.
- Liveliness PASS: the declared 1/1/1 direction matches both native surfaces.
  Home's workspace list leads the page; section spacing separates it from project
  activity. Existing focus and status accents identify actions and attention.
- Craftsmanship PASS: shared renderers preserve normal Default, shell, agent,
  workspace and tab behavior. Native captures cover active, empty and settled
  states; the phone captures cover both appearances and large text. Unique
  element scopes fix the verified accessibility regression without changing the
  toolkit or weakening its assertions.
