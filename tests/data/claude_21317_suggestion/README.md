# Claude Code 2.1.317 prompt suggestion and draft

Captured on 2026-11-02 from a throwaway Claude Code 2.1.317 session in
`/private/tmp/t426-claude-capture`, on a private tmux socket at 120 columns
and 48 rows. No existing user agent was used. The session was stopped after
the captures; no implementation prompt was submitted.

Launch command (with Treadle task variables and `CLAUDECODE` unset):

```sh
FORCE_COLOR=1 TERM=xterm-256color claude --safe-mode --tools "" --strict-mcp-config --effort low
```

The first prompt asked for two design decisions for a tiny CLI todo app,
without using tools. The next prompt was:

> Use Python. Before you implement it, list only the four core function names you would use, then wait.

After answering, Claude offered `go ahead and implement it` as a suggestion.
The captures show the same text in three states (zero-based coordinates):

| Capture | Input | Cursor row / column | Text style |
| --- | --- | --- | --- |
| `suggestion.ansi` | No typing after the answer | 44 / 2 | SGR 2 (faint) |
| `draft.ansi` | Typed the suggestion's exact text, without Enter | 44 / 27 | Normal intensity |
| `draft-at-start.ansi` | Pressed Ctrl-A on the typed draft | 44 / 2 | Normal intensity |

Typing replaced the suggestion instead of appending to it. Cursor position
alone cannot distinguish the suggestion from a real draft moved to its start;
the faint cell attribute supplies the additional evidence.

Each ANSI file is a normalized visible frame from `tmux capture-pane -p -e`.
The capture preserves cell styling. Line feeds are converted to CRLF for VT
replay, with a clear/home prefix and the separately observed cursor position
appended. Bracketed paste is enabled for replay, as in the live session.
These are captured screen contents, not the original incremental output stream.

The session displayed a transcript-write permission warning because the
worker sandbox cannot write to the user's Claude history directory. Claude
answered and displayed the suggestion normally. An earlier run without
`FORCE_COLOR=1` also produced a suggestion with the cursor at column 2, but
omitted styling, so the committed fixtures use the styled run.
