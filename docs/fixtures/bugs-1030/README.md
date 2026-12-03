# Bugs 1030 fixture captures

These captures use disposable `--fixture` projects and this branch’s debug app.
The paused terminal uses a local fake Claude executable that prints fixture text;
no live user workspace or agent was driven.

- [Workspace B after switching from A](workspace-b-after-switch.png): the tab bar contains only Workspace B.
- [Workspace A after switching back](workspace-a-after-switch.png): the tab bar contains only Workspace A.
- [Paused terminal Copy menu](paused-copy-menu.png): ordinary drag selection works, Copy is enabled, and Select All and Reset terminal modes remain available.

After activating Copy, the fixture daemon still reported `status: hibernated`,
`paused: true`, the same saved output, and no exit code. The automated GPUI test
checks exact clipboard contents and empty input/wake queues for paused,
hibernated, exited and missing-screen views. Native clipboard reading through
`pbpaste` is unavailable in the worker sandbox (exit 1), so the native capture
proves selection, menu state and continued pause, not a native clipboard read.
