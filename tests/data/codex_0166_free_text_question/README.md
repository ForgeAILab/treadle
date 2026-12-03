# Codex queued free-text question, 0.166.0

Captured from real `codex-cli 0.166.0` on 2026-11-03 in a disposable
directory under `/private/tmp/t442-codex-6jk2etqb`, using an isolated
`CODEX_HOME` and a dedicated tmux socket at 110 columns by 42 rows.
No user's agent or other task's agent was driven.

The session ran with `--no-daemon --no-alt-screen -a never -s read-only`.
Its prompt requested one `request_user_input_async` question with no
options, followed by a JavaScript timer to keep the turn running.

- `footer.txt`: one question queued while the turn runs.
- `panel.txt`: Shift+Left opens the panel. The wrapped question is followed
  by `Type your answer`, without numbered choices or an Other option.
- `draft.txt`: typing replaces the placeholder with the answer. There is
  no composer prefix or selection marker on the answer row.
- `answered.txt`: Enter submits the answer and removes the question from
  the queue. The main composer returns while the turn keeps running.
- `question.jsonl`: the original turn-start and structured async question
  records, with unrelated session metadata omitted.

The footer is `enter submit   ⌃] skip   ⇧→ main prompt`, as on the option
panel. Shift+Right closes the panel; Ctrl+] would skip the question.

The throwaway tmux server and its Codex process were stopped after capture.
The temporary credential copy was removed. Only captured text and the two
question records are retained here.
