# Board simulator evidence

Captured 2026-11-01 on a task-owned iPhone 16 Pro simulator, iOS 18.6.
Every screen uses Dynamic Type accessibility3. Data comes from C0's bundled
`mobile/` fixtures and the small retained-report/diff examples in
`BoardTestSupport`; no daemon, user project or real credential was queried.

`BoardViewTests.testCaptureBoardStatesAndDetailInBothAppearances` hosts the
feature in a real simulator window. The screenshot operator opts in by creating
`t275-capture-enabled` in that app's temporary directory. Each scene writes
`t275-capture-ready` and waits for a matching `t275-capture-ack`. Capture with
`xcrun simctl io <task-simulator> screenshot /private/tmp/<name>.png`, copy into
this directory, then acknowledge the name. Resolve the app data container after
installation: Xcode may replace its container while preserving temporary files.
Without that opt-in the same test retains XCTest image attachments and does
not wait for an external operator.

The final original simulator PNGs were captured under
`/private/tmp/t275-board-evidence-cipvmenz/` and copied here. They were inspected
at full size and in contact sheets. System appearance follows each scene; code
extends only within a horizontal scroll view and prose wraps. The retained
report remains readable without a workspace record or worktree.

| View | Light | Dark |
| --- | --- | --- |
| Projects | [Board](board-light-large.png) | [Board](board-dark-large.png) |
| Workspaces and canonical status | [Workspaces](workspaces-light-large.png) | [Workspaces](workspaces-dark-large.png) |
| Steps capsule, source and agents | [Steps](steps-light-large.png) | [Steps](steps-dark-large.png) |
| Active Changes patch | [Changes](changes-light-large.png) | [Changes](changes-dark-large.png) |
| Loading | [Loading](loading-light-large.png) | |
| Verified empty | [Empty](empty-light-large.png) | |
| Offline | [Offline](offline-light-large.png) | |
| Timestamped cache | | [Cached](cached-dark-large.png) |
| Retained report | | [Report](retained-report-dark-large.png) |

Focused simulator result: 17 tests passed, zero failures. The three selected
classes are `BoardNavigationTests`, `BoardReaderTests` and `BoardViewTests`.
The native navigation test opens owner/guest destinations and pops Back;
the capsule test sends the actual UISegmentedControl value-change event,
asserts one diff request and checks for horizontal code scroll space.
Reader tests cover C0's running/failed/removed-worktree/replaced/truncated logs,
report retention after failure, project identity, active-file refusal and
wire/buffer limits. The final repository-wide result is recorded by Treadle's
committed-tree check and step 4, separately from these focused results.

## Design delivery gate

- Hard gate PASS: the app builds and the hosted routes, capsule, resource reads,
  loading, verified empty, offline and cached states run in simulator tests.
  Inspected large-text captures show wrapping and native safe areas; horizontal
  overflow is confined to code. Data is marked sample, terminal integration has
  an explicit placeholder, and no decorative assets or fabricated claims exist.
- Purpose gate PASS: the reasons for system surfaces/type, blue actions,
  canonical status marks, flat rows and spacing are in `ios/DESIGN.md`.
  Code alone uses monospace; capsules switch content. No gradients, shadows,
  decorative badges, background patterns or custom motion were added.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows `ios/DESIGN.md`.
  Workspace titles and work facts lead; separators and spacing divide resources;
  blue controls and repeated status/step rows preserve Treadle's identity.
- Craftsmanship PASS: all 17 focused tests pass, both appearances were inspected,
  titles and report prose wrap, cached facts carry a warning/timestamp, and the
  terminal handoff preserves project identity. Native controls provide focus
  and accessibility semantics; related row facts are combined for VoiceOver.

This evidence does not claim manual VoiceOver/hardware-keyboard testing,
a live Mac connection, physical-device signing, or the I4 app composition.
