# Diff view

Captures from an isolated `cua launch` fixture at 1440 × 920. The fixture's
live workspace edits `src/auth/session.ts` in three hunks (+7 −4); see
`app/src/fixture/session-base.ts` and `session-workspace.ts`. The diff tab was
opened by pressing the Changes row through accessibility, with no pointer input.

- [Inline](inline.png): the diff tab beside the Specs and Changes panels, about
  810 px wide. Removed lines sit above added lines with old and new numbers.
  Inspected: no patch header lines, `37`, `22`, `11` and `5 unchanged lines`
  fold rows, `−`/`+` markers, RED_SOFT/GREEN_SOFT rows, `return null;`, `{` and
  `await ` as changed words, and `+7 −4` in the header.
- [Side by side](side-by-side.png): the same tab after hiding both panels,
  about 1190 px wide. Inspected: `Base · main` and `Workspace · fixture-workspace`
  labels, aligned rows with filler cells beside the five extra added lines and
  the two removed comment lines, full-width fold rows and the header actions.
- [Expanded fold](expanded.png): the `11 unchanged lines` row pressed in the
  side-by-side tab shows old lines 74–84 beside new lines 79–89 from the live
  file.

The fixture process was closed after capture with `cua close`.

## Reproduce

Build the daemon and the release app from the same commit, then launch from the
worktree:

```sh
cargo build
(cd app && cargo build --release --offline)
mkdir -p /tmp/diff-view && dir=$(mktemp -d /tmp/diff-view/run.XXXXXX)
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch "$PWD/app/target/release/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" -- \
  --fixture "$dir" --screen workspace --select workspace --projects 1
```

Press `src/auth/session.ts` in Changes with `cua click --element`, capture with
`cua screenshot --pid <pid>`, then press Hide inspector and Hide Changes for
the side-by-side capture. Close the app with `cua close <pid>`.
