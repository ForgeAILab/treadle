# Dialog regions

Captured on 2026-11-01 in disposable Git repositories under
`/private/tmp/t254-dialogs`, through a dedicated tmux server at 100 columns
and 35 rows. No user task was used or answered.

- `claude-trust.txt`: Claude Code 2.1.316 workspace trust screen.
- `claude-approval.txt`: a requested Write of `marker.txt`, rejected after capture.
  The current phrase registry classifies this numbered permission menu as
  Selection because its heading is "Do you want to create", rather than the
  registered edit or command wording.
- `claude-selection.txt`: `/model`, captured before leaving the picker.
- `claude-auth.txt`: `/login` method picker, cancelled without choosing an account.
- `claude-transcript-idle.txt`: Claude printed prompt phrases and returned to
  its composer.
- `claude-transcript-busy.txt`: the same transcript during a `sleep 20` tool call.
- `grok-trust.txt`: Grok Build 1.0.70 workspace trust screen. Subsequent session
  creation was denied by the worker's filesystem sandbox.

Claude's permission dialog removes the busy footer. Codex's question picker
itself says "esc to interrupt", so that phrase cannot veto blocking detection.
An activity line bounds the live pane, while navigation footers remain part
of the dialog. A prompt below an older activity line still blocks.

Codex CLI 0.166.0 direct launches failed with `Operation not permitted` while
creating normal user state, including after redirecting `log_dir` and
`sqlite_home`. The Codex approval, trust, selection and update dialogs are
supplemental upstream renderer snapshots at the matching `rust-v0.166.0` tag,
not local captures:

- [approval](https://github.com/openai/codex/blob/rust-v0.166.0/codex-rs/tui/src/chatwidget/snapshots/codex_tui__chatwidget__tests__approval_modal_exec.snap)
- [trust](https://github.com/openai/codex/blob/rust-v0.166.0/codex-rs/tui/src/onboarding/snapshots/codex_tui__onboarding__trust_directory__tests__renders_snapshot_for_git_repo.snap)
- [request_user_input](https://github.com/openai/codex/blob/rust-v0.166.0/codex-rs/tui/src/bottom_pane/request_user_input/snapshots/codex_tui__bottom_pane__request_user_input__tests__request_user_input_options.snap)
- [update](https://github.com/openai/codex/blob/rust-v0.166.0/codex-rs/tui/src/snapshots/codex_tui__update_prompt__tests__update_prompt_modal.snap)

A live update dialog was not reached. Smith could not start because its
normal state directory was inaccessible. `*-all-phrases-*.txt` are synthetic
regression screens: every registered prompt phrase, an update menu and a
selected numbered list appear above a busy or idle composer. The Codex
composer follows the existing real `codex_0166_held/after.json` capture; Claude
and Grok use the captured composer boundaries. Smith uses the same ruled
composer form as Claude. These screens are explicitly synthetic, rather than
claimed captures of those agents' output.

The short `smith-*.txt`, `grok-approval.txt`, `grok-auth.txt`,
`grok-selection.txt`, `codex-auth.txt` and `claude-update.txt` positive cases
are synthetic examples from the existing phrase registry, not captures.
They retain coverage for prompt kinds that could not be reached locally.
`*-transcript-busy-no-composer.txt` are synthetic redraw cases: quoted
prompt phrases sit above an activity line while the composer is absent.

Captured on 2026-11-06 in disposable folders through a dedicated tmux server
at 100 columns and 35 rows. Each prompt was closed with the tmux server, never
answered, so no trust decision was saved:

- `pi-trust.txt`: pi 1.4.0 project trust screen, in a folder with
  `.pi/settings.json`. The dialog has a closing rule; its long path and the
  parent-folder option wrap onto continuation rows.
- `codex-trust-local.txt`: Codex CLI 0.166.0 trust screen in a fresh Git
  repository. Its second option is "Back to Agent Command Center".

`cases.json` records the adapter, expected blocking kind and presence of the
registry's busy phrase. Both detector and daemon status/detail tests replay
these screens. Whitespace at the end of each row is trimmed as in Treadle's
screen API.
