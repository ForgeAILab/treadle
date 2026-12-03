# Codex unanswered question

Native captures from an isolated HOME and disposable project, launched with the
installed CLI's `cua launch`. The CLI/daemon and app were built from this worktree.
The terminal is a labelled replay of the real Codex 0.166 records in
[tests/data/codex_0166_questions](../../../tests/data/codex_0166_questions/README.md).
No model was launched for these screenshots, and no user window was used.

- [Sidebar and tooltip](sidebar-question.png): existing amber Needs you in the
  title bar, tab and sidebar. The tooltip contains the complete question and
  both options, with bounded wrapping and readable native text.
- [Workspace report](report-question.png): the same status and question, with
  the options beneath the agent row using the existing report prose styles.
- [Answered](report-answered.png): the recorded user reply clears the question
  from the report and returns the agent to Idle. Its step remains open.

The fixture includes a clearly labelled stale review record solely to expose
its report through the Specs review row. No reviewer was run. The status being
verified comes from the Codex session log, not that record or terminal text.

The initial `tell` in the scripted terminal pasted a draft but reported
unverified delivery. After inspecting the draft with `peek`, one explicit Enter
submitted it. The resulting `response_item` with `role: user` was verified in
its log before capturing the answered state. The real Codex typed and selected
reply paths were captured separately in step 1.

Focused checks passed: 9 Codex reader/daemon tests (including the live report
endpoint), 2 show tests, 11 status tests, 2 wait tests, 20 notification tests and
1 native report rendering test. The report endpoint test also guards against
holding the task-store lock during live status evaluation.

The fixture logged zero `slow tick` entries. Forty sequential `/api/state`
requests measured 11.1 ms median and 12.59 ms maximum on this host; this is an
observation, not a performance budget. The reader's tests separately verify
256 KiB bounded catch-up, cached path lookup and append offsets. No derived
workspace status was persisted in the fixture's `state.json`.

All launched app and daemon processes were closed after inspection. Screenshots
are also attached to t247 through `treadle capture --image`.

## Reproduce

Build the matching CLI and app, then prepare the project:

```sh
python3 docs/fixtures/codex-question/seed.py --app app/target/debug/treadle-app
```

Use the printed directory as `fixture`. From this worktree, launch the built
CLI through the installed `treadle cua launch` with HOME, CFFIXED_USER_HOME,
TREADLE_HOME, XDG_CONFIG_HOME and XDG_DATA_HOME pointing inside `fixture/home`.
Its arguments are `server --repo <fixture>/project --no-restore --no-lease`.
Read the socket and project ID from the project's `.treadle/daemon.json`.
From the fixture project directory, run the built CLI with that explicit socket
and `dispatch t1 --profile codex`.

Launch `Treadle Question Fixture.app/Contents/MacOS/treadle-app` through
`cua launch` with the same isolated environment and TREADLE_BIN selecting the
matching built CLI. Pass `attach --url unix://<socket>#<project-id>`. Select
Verification. Expand its Specs task and select the seeded Review row to open
the report. Capture only this launched PID. Close both launched PIDs afterward.

## Design gate

- Hard PASS: inspected all three 1441 × 920 native captures; the complete
  question/options remain readable, with no clipping or added controls.
- Purpose PASS: existing amber status marks identify a verified request for
  input; report text supplies the decision the user needs to make.
- Liveliness PASS: existing system typography, flat rows and 4/8px spacing
  follow app/DESIGN.md, ENERGY 1 / RHYTHM 1 / MOTION 1.
- Craft PASS: native rendering, notification payload/deduplication and CLI
  tests pass; the captured reply removes the question while preserving the step.
