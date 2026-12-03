# Shell rows and workspace Run commands

Captured on 2026-10-30 in the disposable native fixture, with a Shell agent and
an extra shell in Fixture workspace. No model service was used.

| Capture | Evidence |
|---|---|
| [Settings](settings.png) | Run command beside the setup fields in Workspaces > Setup; entering the command saved the project-scoped value |
| [Play control](play.png) | Shell rows below the workspace's agent and the Play control to the left of the plus menu |

Native AX inspection also identified a live Web shell's listening port on its
tab. This pass caught a focus bug: project selection cleared the shared Settings
cache and hid Run. The implementation now reads `State.run_command` from each
project's daemon instead. The rendered regression supplies the command through
that state, with no shared Settings cache.

The fixture app and its supervised daemon were closed after this pass. The
reviewer's AC4 pass should capture the running Stop state, the agent/shell/Run
rows together, and a shell row and tab with a port chip using the final build.

Automated coverage includes foreground title/activity changes; rendered shell
focus and Rename availability; hidden/visible Run controls; URL handoff through
the system browser API; Run tab identity across restart; workspace cwd and
environment isolation; distinct reserved ports; CLI start/stop/restart and
shell commands; IPv4/IPv6 and child listeners; forced process-group shutdown;
and listener detection/removal within three seconds. Verification is recorded
through `treadle check` for the committed tree.

Design checks retain the existing workbench tokens, 28px tree rows and 32px tab
strip. ENERGY 1 / RHYTHM 1 / MOTION 1 match its compact, immediate feedback.
Icons and dots identify terminal kind and process activity; port chips identify
browser destinations. The native captures show bounded text and aligned rows.
The final running-state visual check remains part of the reviewer pass above.
