# Merged workspaces sort last

Task t765 sorts merged workspaces after live work in the sidebar. A row that
becomes merged under the pointer stays put until the next regroup. "Settle
merged (N)…" settles them in one confirmed step. The all-projects Sessions view
gains a Merged filter.

## Fixture

The isolated `cua launch --fixture` project runs [`scene.py`](scene.py). It
creates four `workspace new` workspaces (Format names, Retry docs, Tooltips and
Lease expiry). Each gets one commit and is merged through
`POST /api/tasks/<id>/merge {"settle": false}` ("Merge, keep workspace"). Lease
expiry then gets the stand-in claude from
[agent-glance](../../../../docs/fixtures/agent-glance/claude.py) in working
mode, which titles it "Fix lease expiry". A live "Late work" workspace is
created after the merges. [`scene.json`](scene.json) records the daemon facts:
all four have gate `merged` and are unsettled, the agent is `working`,
`settle_cleanup` is `worktree`, and the daemon order is
`t2 t3 t4 t5 t7 workspace request …`. In that order the merged workspaces and
Late work come before every seeded fixture row.

```sh
cargo build --offline
(cd app && cargo build --offline)
root=/private/tmp/t765-merged
mkdir -p "$root/bin"
printf '#!/bin/sh\nexec /usr/bin/python3 %s "$@"\n' "$PWD/docs/fixtures/agent-glance/claude.py" > "$root/bin/claude"
chmod +x "$root/bin/claude"
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" \
  --env "PATH=$root/bin:/usr/bin:/bin" -- \
  --fixture "$root" --screen workspace
python3 -I app/docs/fixtures/merged-last/scene.py "$root"
```

Run the launch in the foreground and capture in the same turn. The daemon
closes a task's launched apps once the task has been idle for 10 minutes.

## Captures

Both are 1441 × 920 native captures of the fixture window, with the app and
daemon built at `ea3272cc`. Background AX clicks only; the fixture was closed
with `treadle cua close`.

- [Sidebar](sidebar-merged-last.png): under treadle, Default is first, then
  late-work and the seven live fixture rows. format-names, retry-docs, tooltips
  and Fix lease expiry follow in daemon order, then Settled (33). Without the
  sort they would lead the list. The merged rows keep their usual merge icon;
  there is no new group, header, mark or colour.
- [Sessions, Merged filter](sessions-merged-filter.png): the all-projects
  Sessions view with Merged selected lists exactly the four merged workspaces
  (status Merged). Live and settled rows are excluded. This view has no bulk
  button (lead decision, 2026-11-07). Settle merged lives in the project row's
  context and More actions menus and in the per-project Monitor's Merged
  filter.

## Prompt coverage (no capture)

The lead waived the prompt capture on 2026-11-07. Opening the project context
menu or the hover-only More actions button needs a foreground pointer click,
and foreground input was declined. The native prompt is covered by
`workspaces::settle_merged::tests::confirmed_settle_runs_one_workspace_at_a_time_without_force`.
That test drives the real `window.prompt` against a mock daemon:

- the title is "Settle 2 merged workspaces";
- the detail lists `Format names`, `Retry login` and
  `Tooltips · Skipped: agent working`, then the `keep` cleanup line;
- answering Settle sends `/api/tasks/m1/settle` and `/api/tasks/m3/settle`
  one after the other with `{"settled": true}` and no `force`;
- the skipped workspace is never requested;
- the 409 comes back as `Retry login: kept: 2 uncommitted files` in the
  error line.

`plan_skips_workspaces_whose_agents_need_a_close_confirmation` and
`prompt_lists_every_name_and_states_the_cleanup_mode` cover the skip rule and
the wording in both cleanup modes.
