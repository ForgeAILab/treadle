# Codex 0.166 async questions

Captured on 2026-10-31 (timestamps after midnight UTC) with real codex-cli
0.166.0, an isolated temporary CODEX_HOME, and an interactive PTY. The
user's configuration and normal Treadle launch arguments were unchanged.
Metadata, unrelated messages and token events are omitted. Payload types,
question arguments, option replies and turn IDs retain their recorded shape.

- `typed.jsonl`: session `01a19474-6d5a-7800-89e9-211fc6148c60`.
  Asked “Which verification should I run?” with two options and stopped.
  Codex displayed the question in history and returned to an empty composer.
  A typed answer starts a new `task_started`, followed by a `response_item`
  message with `role: user` (no `event_msg user_message` in this version).
- `selected.jsonl`: same session, subsequent turn. Shift+Left opened the
  pending question while the agent was still working. Down+Enter selected
  “Run full checks”. The log records a user message containing
  `send_user_message_question_reply`, before `task_complete`. After a turn
  ends, Shift+Left no longer opens that question, so the first answer was typed.
- `t239.jsonl`: the original session
  `01a1932f-3ccc-7671-8776-6a3ec763fe89`. The tool call at 19:38:17Z,
  async AgentMessage, and turn completion at 19:45:26Z are included. There
  was no intervening user message. An open step alone is not a question.

The throwaway sessions were closed after capture. No tests were run by them.
