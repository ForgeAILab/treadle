# Review blocked: release fixture

Captured for t131 review round 1 on 2026-10-30 using
`app/target/release/treadle-app`, built with `cargo build --release --offline`
from `app/`. The fixture uses an isolated HOME and disposable projects, with no
agent processes. It was closed after capture.

- [Overview](review-blocked.png): **Review blocked fixture task** has an amber
  half-circle in Specs and an amber activity dot in the sidebar.
- [Selected task](review-blocked-selected.png): the title bar names the
  **Review blocked** phase and repeats its amber mark.
- [Task tooltip](review-blocked-tooltip.png): hovering the Specs row shows the
  blocked phase. The compact tooltip truncates the reason; the
  [accessibility extract](review-blocked-accessibility.json) retains the full
  `set a review profile or provide {profile}` reason and **Needs you** label.
- [Project activity](review-blocked-needs-you.png): the project tooltip shows
  **2 needs you**, covering the blocked review and changes-requested fixture.

Reproduce from the worktree root, using the installed CLI to reach the project
daemon when its build differs from this worktree:

```sh
fixture_dir=$(mktemp -d /tmp/treadle-review.XXXXXX)
app_pid=$('/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/release/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" -- \
  --fixture "$fixture_dir" --screen specs)
'/Applications/Treadle.app/Contents/MacOS/treadle' cua screenshot --pid "$app_pid"
'/Applications/Treadle.app/Contents/MacOS/treadle' cua ax --pid "$app_pid"
# A zero-distance scroll positions the pointer for the managed tooltip.
'/Applications/Treadle.app/Contents/MacOS/treadle' cua scroll 1250 276 0 0 --pid "$app_pid"
sleep 1
'/Applications/Treadle.app/Contents/MacOS/treadle' cua screenshot --pid "$app_pid"
'/Applications/Treadle.app/Contents/MacOS/treadle' cua close "$app_pid"
```
