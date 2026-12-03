# Machine server review captures

- `quit-confirmation.png`: two working fake Codex agents; Cancel, Quit and
  Don't ask again. Escape followed by Cmd-Q reopened the confirmation.
- `connection-settings.png`: Projects shows the machine connection, quit and
  resume switches, and the 60-second crash grace period.

Build the app and CLI from the same tree. Launch with:

```sh
TREADLE_BIN=/absolute/path/to/treadle treadle-app --fixture /tmp/review-dir --screen quit --projects 2
TREADLE_BIN=/absolute/path/to/treadle treadle-app --fixture /tmp/review-dir --screen settings --page projects --projects 2
```

The quit fixture runs two local fake providers with assigned resumable session
IDs. It opens both projects on one private machine server and holds its lease.
Use `cua apps` to identify the main 1441×920 window and pass its window ID to
`cua screenshot`; auxiliary native windows may not be capturable by PID.

Live verification confirmed one server PID for both tenants, CLI routing from
both projects and the worker worktree, normal Quit reaping the app/server/two
agents, retained session IDs, and automatic resume after reopening the saved
project list. Lease disconnect/grace/reclaim and headless survival are covered
by `tests/machine_server.rs`; viewer effects and single query replies have
focused app and server tests.
