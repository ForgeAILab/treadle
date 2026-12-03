# Codex queued question, 0.166.0

Captured from real codex-cli 0.166.0 on 2026-11-02 in this worktree,
using a throwaway interactive session, isolated temporary CODEX_HOME and
tmux at 110 columns by 42 rows. No user's agent was driven.

- `footer.txt`: a running JavaScript timer keeps the turn open after
  `request_user_input_async`; the footer shows one queued question.
- `panel.txt`: Shift+Left (`ESC [ 1 ; 2 D`) opens the question and options.
- `closed.txt`: Shift+Right (`ESC [ 1 ; 2 C`) returns to the empty main
  composer without answering. The queued question remains.
- `other.txt`: Down three times selects Other.
- `freeform.txt`: typing replaces Other with a freeform answer. Enter
  submits the selected option or typed answer. No extra Enter is needed
  to enter a text field. The draft was closed without submitting.
- `question.jsonl`: original structured question and activity records,
  with unrelated metadata omitted. Reading these records needs no keys
  and cannot disturb a draft or a tell paste.

The panel documents `enter submit`, `⌃] skip`, and `⇧→ main prompt`.
Ctrl+] skips a question; it is not a safe close key. Escape is not the
documented return key. The throwaway session was stopped after capture.
