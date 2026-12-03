# Workspace stages fixture

This fixture runs two shell agents in one worktree without model calls.
Research writes `docs/research/storage.md` and marks its step done. Build starts
automatically, reads that document, checks that its brief includes the path and
research summary, writes `implementation.txt`, and marks its own step done.

Build the root CLI and app, then launch the isolated app fixture described in
[app/DESIGN.md](../../../app/DESIGN.md), selecting `workspace` with one project:

```sh
fixture_dir=$(mktemp -d /tmp/treadle-stages.XXXXXX)
target/debug/treadle cua launch "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" -- \
  --fixture "$fixture_dir" --screen workspace --select workspace --projects 1
```

Find the new `treadle-fixture-*/treadle` directory beneath `fixture_dir` and pass
it as `project` below. The helper supplies the owner marker omitted by the
static seed, starts research and queues build with `dispatch --after`'s API.
It asserts that build has no worktree, dispatch time or terminal while queued.

```sh
python3 docs/fixtures/workspace-stages/run.py "$project"
# Wait until the sidebar shows Queued, then capture the workspace window.
python3 docs/fixtures/workspace-stages/run.py "$project" --release
```

Use `treadle cua apps` to find the app's 1441 by 920 workspace window and capture
its window id explicitly. The same process also owns a Settings window, so
`--pid` can select the wrong window. Wait for the sidebar to reflect the API
response before capturing. Close the app with `treadle cua close <pid>`.

The recorded pass also stopped research while it was waiting, checked that
build stayed queued with a stopped-predecessor reason, then restarted research
before releasing it. The receipt records the final automatic handoff.

- [Queued](queued.png): the full muted `Queued · after Shell` label, retained
  shell identity, trailing clock glyph, and only one terminal tab.
- [Blocked](blocked.png): amber stopped-predecessor reason while the build
  stage remains unstarted.
- [Done](done.png): two completed agents in the same workspace, the research
  document and implementation visible in Changes.
- [Receipt](receipt.json): the completed build and the predecessor summaries
  and changed paths supplied in `TASK-t3.md`.

The captures come from disposable runs of these scripts and use the existing
workbench spacing, palette and typography. The
waiting label occupies the row's text slot so it fits the 250px sidebar. The
agent logo remains visible; status occupies the trailing column. No new assets
or motion are introduced. ENERGY 1 / RHYTHM 1 / MOTION 1 follow `app/DESIGN.md`.
