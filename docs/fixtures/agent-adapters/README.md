# pi adapter fixture

Recorded on 2026-10-29 (America/Toronto), using installed pi 1.4.0 and the
Treadle build from this worktree. This used real pi and its configured
`zai-coding-cn/glm-5.3` provider.

- [Launch peek](pi-launch-peek.txt): pi received the root kickoff, read
  `.treadle/ROOT.md`, ran its absolute `treadle status` command, and returned
  `PI_BRIEF_OK` plus the board summary.
- [Wake peek](pi-wake-peek.txt): the native conversation reopened after explicit
  hibernate/close and wake. No new kickoff was submitted.
- [Session record](pi-session.json): agent `pi`, effective approval `yolo`, the
  same assigned session id on wake, and idle status.

The fixture was a separate Git repository under
`.treadle/fixtures/t104-pi`. Its `AGENTS.md` asked pi to include `PI_BRIEF_OK`
after reading the generated brief and running status, and prohibited creating
or dispatching tasks. The test used an isolated pi directory with its existing
provider credential. The daemon was stopped and that credential copy removed.
The credential is absent from the captured files and this repository's commits.

The profile used `approval:"yolo"` with `allow_yolo:true`, the provider/model
above, and these fixture-only arguments:

```json
["--session-dir", "<fixture>/pi-sessions", "--no-skills", "--no-prompt-templates",
 "--no-extensions", "--no-mcp", "--no-themes", "--thinking", "off"]
```

These are fixture arguments; the embedded adapter keeps a user's skills,
prompts and extensions enabled. `PI_OFFLINE=1` avoided catalogue updates, while
the adapter supplied `PI_SKIP_VERSION_CHECK=1`.

With pi installed and the chosen provider configured, create a fixture project
with that profile, start its daemon with `serve --no-root --no-restore --port 0`,
and point `TREADLE_URL` at the printed address. Then run:

```sh
treadle dispatch root --profile pi-fixture
treadle peek root --lines 70
treadle wait root --ready --timeout 30
treadle hibernate root
treadle wake root
treadle wait root --ready --timeout 30
treadle peek root --lines 70
```

The executable used in the capture is the absolute worktree build path. The
fixture's provider and model are examples; normal profiles use the user's own
configured provider/model.

## Validation

- Root: `cargo test --offline`, 329 passed and one existing ignored Codex
  sandbox test; zero warnings.
- Native app, from `app/`: `cargo test --offline -- --test-threads=1`,
  304 passed; zero warnings with the checked-in toolchain and Cargo settings.
- `cargo fmt --all --check` and `git diff --check` passed.

The root run includes the pi and configured-adapter fake-CLI cases, trust and
kickoff guards, config-error status/Settings cases, and the unchanged built-in
agent tests. The existing message TUI fixture now counts physical wrapped rows
when restoring its cursor, so its long-message receipt test also passes in the
CLI's narrower PTY.

The app wrapper's extra global process-leak inspection was unavailable in the
sandbox because `pgrep` could not list processes. The direct native Cargo test
command succeeded; the wrapper's test phase also passed.
