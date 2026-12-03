# Workspace id tooltip verification

Captured from the optimized release app built at `3d2b9953`, with its matching
worktree CLI. Both builds passed. The fresh isolated fixture used process 48143
and window 73381; each PNG contains only that 1441 × 920 window.

- [Sidebar workspace rows after Escape](workspace.png)
- [Hovered workspace row tooltip](hover.png)
- [Build provenance and verified interaction receipts](interactions.json)

Both PNGs were opened and inspected. Sidebar names align within their rows,
and long names ellipsize inside the panel. No inline gray task id is present.
The hovered row in `sample-app` shows exactly `fixture-changes (changes)`,
without title, branch, progress or status text. Selection remains on
`fixture-workspace`. The tooltip stays within the sidebar and is readable.

| Interaction | Verified result |
|---|---|
| Coordinate click on Default | AX changes to `Pane 1, Default` |
| Coordinate click on the workspace | AX changes to `Pane 1, fixture-workspace` |
| Row hover | PNG and AX agree on `fixture-changes (changes)` |
| Escape | The tooltip AX group disappears; workspace selection stays unchanged |
| Foreground clicks and key input | The previously frontmost app is restored after each action |

The interaction receipts, focus observations and image hashes are in
`interactions.json`. Input targeted only the owned fixture window. The
disposable cover process (58668), compiled from the existing native CUA fixture,
and the app fixture were both closed through `cua close <pid>` after capture.

`cua launch` initially waited at shared check-slot positions 3, 2 and 1 while
other host checks ran. It returned a process id after admission, then the
window, screenshots and interactions worked. A queued launch has no fixture
window yet; monitor the reported slot wait before diagnosing an app startup or
Screen Recording failure. No permission-skip phrase was used for this pass.
