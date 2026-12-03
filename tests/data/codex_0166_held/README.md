# Codex 0.166.0 startup submission

Captured on 2026-10-31 using the installed codex-cli 0.166.0 and Treadle.
The test used a private CODEX_HOME and Treadle daemon under /tmp/t244-repro.
The user's Codex configuration was not changed.

An MCP server at the closed local port http://127.0.0.1:59998/mcp produced a
warning. After startup, Enter delivered an idle message and steered a message
during a running `sleep 90` tool call. The dead port alone did not reproduce
the hold.

To capture the startup gate, a TCP proxy forwarded the WebSocket handshake
to a real `codex app-server --listen ws://127.0.0.1:59994` immediately, then
delayed server frames for eight seconds. Codex connected through
`--remote ws://127.0.0.1:59993`. During startup:

- `treadle tell root --timeout 1 <message>` returned the old `unverified`
  result. `held.json` records the draft and `Waiting for startup · esc cancel`.
- Another Enter made no change. Tab made no change (`tab.json`).
- Esc removed the submission intent and footer, keeping the text
  (`cancelled.json`). Enter confirmed the retained text again.
- Without cancellation, startup submitted the message automatically
  (`after.json`). At that moment MCP startup was still running. MCP readiness
  is therefore not what this footer establishes.
- A connection that never completed timed out with `Unsent draft:` and exited;
  it did not deliver the text.

The upstream implementation at tag `rust-v0.166.0` agrees with these captures:

- [startup_draft_input.rs](https://github.com/openai/codex/blob/rust-v0.166.0/codex-rs/tui/src/startup_draft_input.rs)
  records one submission intent, consumes repeated submit keys, and cancels
  only that intent on Esc.
- [chatwidget/startup_submission.rs](https://github.com/openai/codex/blob/rust-v0.166.0/codex-rs/tui/src/chatwidget/startup_submission.rs)
  submits the unchanged confirmed draft once session/input gates are ready,
  including waiting for an already running turn to finish. It does not check
  MCP startup status.

The JSON files contain the terminal screen fields from the private daemon's
screen API. Cursor rows are zero based.
