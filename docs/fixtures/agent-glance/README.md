# Agent glance

Hovering an agent row, agent tab or Overview row for 400 ms opens the agent
hover card: the agent glyph, the chat title the agent set (or its name), the
status word in its status ink, the agent's latest words and how old they are.
Agent tabs read `<agent> · <chat title>`, and `workspace new` rows take the
chat title too.

The native fixture runs three `workspace new` workspaces, each with
[`claude.py`](claude.py), a stand-in `claude` on `PATH`. It titles its chat
with a spinner-prefixed OSC 0 title, draws a Claude-like screen, writes its
words to a transcript under the fixture's `$HOME/.claude/projects` and reports
its state with OSC 7501. No vendor agent is launched. [`scene.py`](scene.py)
creates the workspaces, waits for one Working, one Waiting (with a need) and
one Idle agent, hibernates the idle one and records the daemon facts in
`scene.json`, including each `GET /api/tasks/<id>/glance` response and a check
that none of the words appear in `/api/state`.

## Reproduce

```sh
cargo build --offline
(cd app && cargo build --offline)
root=/private/tmp/t709-glance
mkdir -p "$root/bin"
printf '#!/bin/sh\nexec /usr/bin/python3 %s "$@"\n' "$PWD/docs/fixtures/agent-glance/claude.py" > "$root/bin/claude"
chmod +x "$root/bin/claude"
: > "$root/glance-target"
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" \
  --env "PATH=$root/bin:/usr/bin:/bin" \
  --env "TREADLE_FIXTURE_GLANCE=$root/glance-target" -- \
  --fixture "$root" --screen workspace
python3 docs/fixtures/agent-glance/scene.py "$root"
```

`TREADLE_FIXTURE_GLANCE` is fixture-only: it names a file holding one trigger
id (`sidebar-agent-<id>`, an agent tab's `<id>`, or `overview-workspace-<id>`),
and that trigger's card opens through the same tooltip overlay ordinary hover
uses, without a pointer. Write the next id to the file to open the next card,
then capture only the fixture pid with `treadle cua screenshot --pid <pid>`.
Close the fixture with `treadle cua close <pid>`.

## Captures

Visual review passed for all three 1441 × 920 native captures, taken with the
app and daemon both built at `7bc04be3`:

- [Working agent row](working-agent-row.png): the card under the sidebar's
  Claude row in "Fix lease expiry". Line 1 is the Claude glyph · `Fix lease
  expiry` · `Working` in accent; three lines of the transcript's latest words,
  the last ending in `…`; faint `updated 1m ago`. The tab reads `Claude · Fix
  lease expiry`, and the `workspace new` row shows the chat title.
- [Needs-you Overview row](needs-you-overview.png): Default's Overview, card
  under the "Pick the migration order" row. `Needs you` in amber, the question
  as the latest words, faint `updated 2m ago · waiting 1m`. The Overview rows
  use the same chat-title labels as the sidebar.
- [Hibernated agent tab](hibernated-tab.png): card under t4's Claude tab.
  `Claude · Hibernated` (the title cleared with the process), the saved
  screen's last three lines in mono with an ellipsis, faint `hibernated`.

Inspection of an earlier capture set found the third prose line cut at the
card's edge, Overview rows naming `workspace new` workspaces by branch, and a
`waiting 0m` footer; all three were fixed (`51ef5a07`, `7bc04be3`) before these
captures. No text is clipped, nothing overlaps the card, and the card's colors
are the existing status inks.

`scene.json` records the daemon facts for this run: Working, Waiting (with a
need id) and Hibernated; `chat_title` in `/api/state` and `/api/terminals`
(cleared for the hibernated agent); each glance (`claude_transcript` twice,
`snapshot` for the hibernated agent, cached answers under 1 ms); and
`state_has_words: false`. `manifest.json` records PNG sizes and hashes, the
source hashes and the closed fixture.
