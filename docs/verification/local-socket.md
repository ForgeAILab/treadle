# Local socket verification

Task t120 uses private Unix sockets for project traffic. TCP is available only
with `serve --tcp host:port` and a newly generated token.

## Sandbox probe

The probe ran from the task's actual Codex `workspace-write` sandbox, against a
disposable daemon launched through the installed app's `cua launch`. The socket
was `/tmp/tr120-sandbox/home/run/be15670b221e.sock`; the project was a plain folder.
No Codex launch flags or user configuration were changed.

| Command | Result |
| --- | --- |
| `cua apps` | Exit 0; enumerated windows through the socket daemon. |
| `send <shell> ...` | Exit 0; input reached the disposable shell PTY. |
| `peek <shell> --json` | Exit 0; returned the shell's screen, cursor and size. |
| `review pass --summary ...` | Exit 0 using a disposable valid review round; appended its file-backed verdict. |
| `terminals --json` | Exit 0; returned the live shell and workspace. |
| `wait <shell> --text ... --timeout 5` | Exit 0; matched PTY screen text. |
| `snap --pid ...` | Exit 1: no Screen Recording permission inside the sandbox. This command uses native capture directly, without daemon IPC. |

No command failed to connect to the Unix socket. The daemon was app-launched so native computer-use work ran with the app session's
permissions. A daemon launched inside the worker sandbox cannot enumerate windows.

Full command evidence is retained in `.treadle/verification/t120/sandbox.json`.
The fixture workspace was captured through `cua screenshot` and inspected at
`.treadle/verification/t120/workspace-socket.png`: the live terminal, workspace
selection, Specs and Changes panes are visible, with no text clipping or overflow.

## Input-to-frame measurement

The opt-in `daemon::transport_bench::input_to_frame_round_trip` app test uses the
real `TerminalInput::Key` path, terminal websocket, daemon PTY in raw mode with
`cat`, Ghostty engine and `FrameSink`. Each sample ends when the app engine's
frame text changes from the echoed key. It excludes physical display latency.
There are 20 warm-up keys followed by 200 measured keys at a 120 by 36 grid.
Both transports use the same app client and engine in the same test process.

The TCP baseline daemon is the installed `main` build at
`e2c52fff05d017093e56a29d1aae77706b019713`, matching `main` when this work started.
The Unix daemon is this branch's disposable fixture. The benchmark accepts JSON
label/endpoint pairs in `TREADLE_BENCH_ENDPOINTS`, for example:

```sh
TREADLE_BENCH_ENDPOINTS='[["unix","unix:///path/to/daemon.sock"],["tcp-main","http://127.0.0.1:PORT"]]' \
  app/target/debug/deps/treadle_app-<test-hash> \
  --ignored --exact daemon::transport_bench::input_to_frame_round_trip --nocapture
```

| Transport | p50 | p95 |
| --- | ---: | ---: |
| Unix socket | 21.839 ms | 22.232 ms |
| TCP on main | 21.769 ms | 22.245 ms |

The median differs by 0.070 ms; the Unix p95 is 0.013 ms lower. This run showed
no material latency regression. It ran during automated verification on the same
machine. Raw output is retained in `.treadle/verification/t120/latency.log`.

## Automated coverage

- `transport` tests cover permissions, canonical path hashing, path length,
  rejection of live listeners and stale-socket replacement.
- `socket_transport` starts real daemons, inspects the TCP listener table,
  verifies marker/token permissions and CLI discovery precedence, and tests
  authorization against the real TCP API while its Unix socket remains usable.
- TCP middleware tests cover HTTP and websocket missing/wrong tokens, foreign
  Origins, valid tokens, same Origin and absent Origin, plus websocket query auth.
- App HTTP, diff, deadline, terminal input/output and resize tests use Unix socket
  fixtures. A Darwin regression covers timeout updates after the Unix peer closes,
  allowing the final response drain and EOF read despite Darwin's `EINVAL`.
- CLI command, lifecycle, fixture and cross-project update suites use sockets.
  The review brief requires the reviewer to capture a workspace with a live terminal.

Cargo defaults to four test threads, overridable through `RUST_TEST_THREADS`,
to keep concurrent PTY fixtures within their wall-clock deadlines. The required
root and app suites run through `treadle check --all`; the app runner
also checks test-daemon cleanup. Final check results are recorded on the task board.


## Review round 1

Long homes now fall back to `/tmp/treadle-<uid>/<hash>.sock`. The marker remains
the single source of the selected path. Unit and real-daemon coverage verify the
short path, its 0700 directory, the 0600 socket and token, and CLI marker discovery.
The app integration test launches the real app from a directory created with
`mktemp -d /tmp/treadle-review.XXXXXX`, starts a workspace shell, sends input,
waits for actual PTY output, and checks that the fixture daemon exits.

State, diff, Sessions and report polling now back off to 30 seconds after repeated
errors. Repeated selection notifications cannot bypass the delay. Initial load
errors are readable immediately; sustained failures show the readable error with
Reconnecting while retaining prior data. Tests cover capped delays, reset after
success, and recovery while duplicate selection messages arrive.
