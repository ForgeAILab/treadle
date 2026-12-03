# Worktree size

Task t767 measures each unsettled owner's worktree in the daemon
(`worktree_bytes`, `disk_free_bytes` in `/api/state`). The size shows in the
Settle merged prompt, a Report › Summary tile, Settings › Workspaces › Storage
and a muted line in New workspace. Every size is an estimate from file lengths
and says "about".

## Fixture

The isolated `cua launch --fixture` project runs [`scene.py`](scene.py). It
settles the seeded workspaces except the launch-selected Fixture workspace, so
only the scene's worktrees are measured. It sets the project's
`worktree_setup` to [`fake_build.py`](fake_build.py), which stands in for a
build. The script writes one sparse `target/debug/deps/fixture-build.rlib` and
adds `target/` to the repository's `info/exclude`. File lengths count the file
in full, but it allocates no disk blocks. Lease expiry (about 22 GB) and Format
names (about 17 GB) are created with `POST /api/workspaces`, so they are
measured after their setup finishes. Fixture workspace gets the same 19 GB
file, commits a note, finishes its seeded step, turns review off and merges
with "Merge, keep workspace". Its first measurement was taken at launch, so it
is measured again when the merge lands. The sizes start from a 19 GB Rust
worktree. They grow only when the fixture volume has room for two, so free
space stays below twice the median. [`scene.json`](scene.json) records the
daemon facts: 31.06 GB free, the three sizes, a median of 19 GB, and
`warning_due: true`.

```sh
cargo build --offline
(cd app && cargo build --offline)
mkdir -p /private/tmp/t767-size
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" -- \
  --fixture /private/tmp/t767-size --screen workspace
python3 -I app/docs/fixtures/worktree-size/scene.py /private/tmp/t767-size
```

Run the launch in the foreground and capture in the same turn. The fixture
lives on the system volume, which had about 31 GB free. Apps were driven by
background AX presses and keys only. Both binaries were built at `0a1d7e04`.

## Captures

- [New workspace](new-workspace-space-line.png): Cmd-N on the project shows
  the muted line "31 GB free · workspaces here use about 19 GB" above Start,
  below Plan approval. Start stays enabled. The line names the median measured
  worktree, about what one more workspace needs.
- [Settings › Workspaces › Storage](settings-storage-row.png): under Worktree
  folder, the read-only Disk use row reads "3 worktrees · about 58 GB · 31 GB
  free". Its accessibility label is "Disk use: 3 worktrees · about 58 GB · 31
  GB free".
- [Report › Summary](report-worktree-tile.png): the unsettled, merged Fixture
  workspace shows a Worktree tile, "about 19 GB", with the detail "estimate,
  includes build output". It sits below "Merged b125b23" and uses the Agent
  time tile's border, label and value style. The sidebar rows show no size, and
  neither do the Merge tab and status marks.

The New workspace and Settings captures come from an earlier run of this
scene. In that run, the third workspace was a new "Retry docs" with the same
19 GB setup, instead of the merged Fixture workspace. The sizes, total, median
and free space match the final scene. The final run's `settled_seeded` is
empty because the scene was resumed after its first merge attempt. The
seeded step was still open, which the scene now finishes first. That first
pass had settled `request`, `reviewing`, `changes`, `done`, `blocked` and
`held`.

An active workspace's Report opens only from context menus, which background
presses cannot open. To reach it, the project was set to
`settle_cleanup: "keep"` and Fixture workspace was settled with
`POST /api/tasks/workspace/settle {"settled": true, "force": true}`. That
opens its pinned Report, which has no tile because the workspace is settled.
Pressing the Report's Unsettle button then kept the Report open. Settling had
cleared the measurement and unsettling measured it again. After the capture,
`/api/state` showed `workspace` merged and unsettled with 19,000,007,245
bytes, and `disk_free_bytes` 31,045,439,488.

## Prompt coverage (no capture)

The Settle merged prompt opens only from the project's context and More
actions menus, which need a foreground pointer click. The merged-last capture
waived it for the same reason. `workspaces::settle_merged::tests::prompt_lists_each_size_and_the_total`
checks the wording:

```
Format names · about 19 GB
Retry login · about 4.2 GB
Lease expiry
Tooltips · Skipped: agent working

About 23 GB in these worktrees
Settling stops their agents and shells and removes clean worktrees.
```

An unmeasured name stays bare. Skipped workspaces are not counted in the
total, and with nothing measured there is no total line.
