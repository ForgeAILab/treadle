# Attention marks verification

Captured through `treadle cua launch` and `treadle cua screenshot` from this
worktree's offline release app, in isolated projects under
`/private/tmp/treadle-t317-fixture/`. Every fixture app process was closed
through `treadle cua close`. No capture uses the user's project window.

| Capture | Inspected result |
| --- | --- |
| [Unseen workspaces](unseen-workspaces.png) | Existing marks use semantic ink; open needs have compact ages. |
| [Seen agent and workspace](seen-agent-and-workspace.png) | Foreground selection acknowledged the local fixture question; both existing marks became muted. The daemon reported `unseen:false` for the same need identity. |
| [Mark as unseen](mark-as-unseen-menu.png) | The workspace context menu exposes the action. Clicking it changed the daemon back to `unseen:true`. |
| [Unseen agent and workspace](unseen-agent-and-workspace.png) | The same question and marks return to full strength. Ages of 0m and 4m coexist without changing row height. The manual reset remains while selected. |
| [Needs you](needs-you-oldest-first.png) | Two projects share the filter, canonical status labels truncate inside their cells, and ages remain visible. Native tests verify oldest-first ordering, including ties across projects. |
| [Seen workspace and Specs](seen-workspace-and-specs.png) | The acknowledged plan uses the same muted mark in the sidebar and Specs while retaining its status meaning. |
| [Nothing needs you](nothing-needs-you.png) | After settling only disposable fixture workspaces, the shortcut retained selection and showed its message in the status bar, without a popup. |

The live agent captures use a local shell stub that prints a fixture selection
prompt and sleeps. Cmd-Shift-U first selected plan approval in each open
project, then the later question's workspace and Codex tab. Selection stayed
there through polling and context-menu operations. A background selected plan
remained unseen; foreground selection acknowledged it. Native dwell tests cover
999 ms versus one second, changed identities, deselection and reset.
Age accessibility text included `Waiting 4 min`, using the same formatter as
the tooltip. Minute/hour/day boundaries and future-clock saturation have native
tests. Core tests cover stable local/remote identities, elapsed status wording,
sleeping restore, per-agent needs, persistence and stale acknowledgements.

The initial release build needed a writable Zig cache and an explicit
`/private/tmp` template in Ghostty's generated build helper. That adjustment is
confined to ignored `app/target/` build output; dependency and repository source
were not changed for it.

Design gate:

- Hard gate PASS: release app built; the shortcut, filter and context action
  were exercised; empty feedback was captured. All seven PNGs were inspected.
- Purpose gate PASS: existing semantic marks convey new attention, MUTED ink
  conveys acknowledgement, and DETAIL_TEXT ages convey waiting time. No assets,
  colours, badge positions or row heights were added.
- Liveliness PASS: the existing workbench direction is ENERGY 1 / RHYTHM 1 /
  MOTION 1. Semantic ink is the focal accent; existing spacing and tree geometry
  provide the hierarchy.
- Quality gate PASS: captures show bounded labels and compact ages at the
  default 1441 by 920 window size. Native row geometry and minimum/default
  Monitor bounds tests passed. MUTED text uses the existing accessible palette;
  keyboard navigation uses the shared menu keymap. Age text contrast is 7.66:1
  on PANEL and 5.77:1 on HOVER; selected tree rows retain the existing 35% fill.
  No iPhone UI changed.
