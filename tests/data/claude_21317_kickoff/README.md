# Claude Code 2.1.317 kickoff submission

Captured on 2026-11-03 in `/private/tmp/t537-kickoff`, using a private tmux
socket at 120 columns and 48 rows. Only this throwaway session was driven,
and it was stopped after capture. Safe mode, no tools and strict MCP config
kept it from doing the requested review.

Launch: `claude --safe-mode --tools "" --strict-mcp-config --effort low`,
with `FORCE_COLOR=1`, `TERM=xterm-256color` and Treadle task variables unset.
The folder trust dialog was answered for this empty throwaway directory.

The exact prompt was ASCII:

```
Read .treadle/TASK-t537.md and perform only its read-only review. Finish with the exact review verdict command it specifies.
```

Sending the text and Enter in separate reads submitted normally. Sending the
same text followed by CR (`0x0d`) in one input read left it unsent, with the
cursor at zero-based row 44, column 2 (`unsent.ansi`). A separate Enter started
the turn and showed `Removed 1 invisible character from your prompt`
(`submitted.ansi`). The invisible character was the submit CR, not a character
in the kickoff or launch arguments. Under load, the old two writes separated
by 150 ms can be drained together by the TUI's paste heuristic.

Wrapping the text in `ESC[200~` and `ESC[201~` before the CR submitted the
same prompt immediately, without that warning (`bracketed.ansi`), even in one
read. The kickoff input now requests this bracketed-paste encoding.

These files are normalized visible frames from `tmux capture-pane -p -e`:
clear/home, bracketed-paste mode, CRLF rows and the observed cursor appended.
They preserve cell styles rather than the original incremental output stream.
The transcript-write warning is a worker sandbox restriction; the session
answered normally. Later regression tests replay these captured frames.
