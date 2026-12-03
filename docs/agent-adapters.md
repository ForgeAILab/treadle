# Agent adapters

Treadle includes Claude Code, Codex, Smith and pi. Profiles choose an adapter by
name. You can add another terminal CLI, or patch a built-in, in
`~/.treadle/config.json` or a project's `.treadle/config.json`. Project fields
override global fields; arrays replace inherited arrays. Reloading config applies
changes without restarting the daemon. Shell sessions remain ordinary login shells.

## Run pi

Install and sign in to pi with the provider you intend to use. Then add a profile
to either config scope:

```json
{
  "allow_yolo": true,
  "profiles": {
    "pi-worker": {
      "agent": "pi",
      "model": "zai-coding-cn/glm-5.3",
      "approval": "yolo",
      "about": "Implements and tests product code"
    }
  }
}
```

The model is the provider/model used in the recorded fixture; replace it with
your configured model. A Claude subscription was refused by pi's provider in the
[original trial](research/agent-adapters.md), so choose credentials that work in pi.

```sh
treadle task create "Implement the change" --module core-board --profile pi-worker --step "Implement and verify" --prompt "Describe the change here"
treadle dispatch <returned-task-id>
treadle peek <returned-task-id>
```

Pi has no approval layer. Treadle refuses it when `allow_yolo` is false with
`pi has no approval layer; enable allow_yolo`. With the gate enabled, ask or auto
also resolves to yolo and the task reports that policy. Pi cannot be selected
for a read-only reviewer, even with yolo enabled.

Treadle passes an assigned UUID through `--session-id` on launch and wake, the
brief through `--append-system-prompt`, and the kickoff as an argument. It sets
`PI_SKIP_VERSION_CHECK=1` and removes parent-agent markers, including `AI_AGENT`.
Pi keeps its own skills and extensions. Optional quiet-worker arguments belong
in the profile, for example `"args":["--no-skills","--no-prompt-templates"]`.

A `Trust project folder?` screen reports `waiting` and blocks text sends. Read
it with `peek`, then answer deliberately with `send <id> --key <key>`.
`treadle wait <id> --idle --json` identifies the trust block; `--ready` waits
until it clears. Pi uses screen-based status in this release.

## Add a custom adapter

This Gemini example follows the CLI options recorded in the
[adapter research](research/agent-adapters.md). It uses assigned sessions, types
the kickoff after trust clears, and leaves the brief in the task file because
Gemini has no append-system-prompt flag.

```json
{
  "agents": {
    "gemini": {
      "command": "gemini",
      "approval": {
        "ask": ["--approval-mode", "default"],
        "auto": ["--approval-mode", "auto_edit", "--sandbox"],
        "yolo": ["--approval-mode", "yolo"],
        "read_only": ["--approval-mode", "plan"],
        "strip": ["--approval-mode", "-y", "--yolo", "-s", "--sandbox"],
        "dangerous": ["--yolo", "-y", "yolo"]
      },
      "model": ["-m", "{model}"],
      "brief": null,
      "kickoff": "type",
      "session": {
        "strategy": "assigned",
        "id": "uuid",
        "launch": ["--session-id", "{id}"],
        "resume": ["--resume", "{id}"]
      },
      "screens": {
        "trust": ["Trust parent folder", "Don't trust"],
        "auth": ["Opening authentication page in your browser"]
      },
      "state": "screen",
      "context_files": ["GEMINI.md"]
    }
  },
  "profiles": {
    "gemini-worker": {"agent": "gemini", "approval": "auto"}
  }
}
```

Dispatch with `--profile gemini-worker`, or select the registered name directly
with `--agent gemini`. Profiles can use any registered adapter. The profile
editor preserves custom ids and lets you enter a model id even when no native
model suggestions exist.

`command` can be an absolute path. To patch a built-in executable without
changing its flags or session behavior:

```json
{"agents":{"codex":{"command":"/opt/bin/codex"}}}
```

Adapter names use 1 to 64 ASCII letters, digits, hyphens or underscores. Argument
templates accept `{model}`, `{id}`, `{brief}`, `{kickoff}` and `{worktree}`.
Session command patterns capture the id in group 1. Discovered sessions accept
only one id that was absent before launch; Treadle never guesses a latest session.

Screens are case-insensitive, multiline regex lists named `busy`, `trust`,
`approval`, `selection`, `update` and `auth`. They control status and input guards.
An unknown placeholder, invalid regex or missing command appears in `treadle
status` and the Settings config-error banner. Treadle keeps the last good scope
until you repair or restore the file.

See the [adapter contract](contract.md#agent-adapters) for the fields and approval
rules, and the [pi fixture evidence](fixtures/agent-adapters/README.md) for the
recorded native launch. Grok, ACP, OSC 7501 state and an adapter Settings editor
remain later work.

## Existing adapter checks

Verified against local CLI help and scoped, read-only config queries on
2026-10-28. That initial verification launched no agents or Treadle daemon;
the later prompt-less Codex startup probe is described below.

| Agent | ask | auto | yolo | Resume |
| --- | --- | --- | --- | --- |
| Claude | default | `--permission-mode auto` | `--dangerously-skip-permissions` | `--resume <uuid>` |
| Codex | default | `-a never -s workspace-write` | `--dangerously-bypass-approvals-and-sandbox` | `resume <id>` |
| Smith | default | `--approval ask` fallback | `--yolo` | `--resume <id>` |

Smith help exposes `--approval ask|deny|allow-all`, with `--yolo` an alias for
allow-all. It offers no sandboxed automatic mode. Treadle deliberately retains
interactive approvals for Smith auto rather than mapping it to allow-all.

For automatic sessions, Claude `--append-system-prompt` carries the short brief,
with PreCompact and
SessionStart/compact hooks tracking compaction. Codex supports
`developer_instructions` via `-c`; it appends instructions without replacing the
built-in prompt. This is also described in the
[official config reference](https://developers.openai.com/codex/config-reference/).
Neither adapter disables automatic compaction.

Treadle adds `-c check_for_update_on_startup=false` to every Codex launch,
including native resumes and manual sessions, and `DISABLE_AUTOUPDATER=1`
to Claude agent environments. These are child-process settings; Treadle never
edits `~/.codex/config.toml` or changes a user's standalone CLI sessions.
The installed Smith help exposes no equivalent update-suppression setting;
that remains an adapter gap. Its recognized dialogs still receive the input guard.

Blocking update, folder-trust, approval and selection screens are classified
from the visible screen only. Text sends refuse them unless forced; key-only
answers pass through. Automatic kickoff and wake messages wait until the
dialog clears. Managers use `tell` for ordinary messages; `send` remains raw input.

Verified delivery uses Enter while idle or busy. Codex and Smith steer into
the running turn; Tab would defer the message until that turn ends. Claude
reads its Enter-queued messages at the next tool call. Smith's inspected
composer footer documents `enter steer · tab queue · esc interrupt`.
For Codex and Claude, `--now` interrupts with Escape, waits for the idle
composer, then submits with Enter. Codex's local `chat_composer.rs` and
`paste_burst.rs` confirm large-paste placeholders and the Enter suppression
window. Tell waits for a stable composer after pasting and retries only the
submit key once. It reads composer text only from stable frames, recognizes
Claude's queued-message hint and accepts long drafts whose visible suffix has
scrolled inside the box. A cleared composer plus fresh visible message text is
required for acknowledgement; `[Pasted Content N chars]` alone is not a receipt.
Visible pending areas distinguish `steered` from `queued` until the turn ends.
An uncertain submission is `unverified` (exit 5); peek before resending.
`peek --json` includes pending kind, preview and known receipt time, and
`tell --status <task>` prints waiting messages without sending input.

`agents versions` reads each CLI's `--version`, with six-hour cached npm
registry checks for Codex and Claude. Claude's installed help exposes only
`update`, which also installs; Treadle uses its npm package's version as the
read-only latest-version source instead. Smith's latest version is unknown.
Explicit updates use `npm install -g @openai/codex` or `claude update`, once
under a shared maintenance lock. No daemon timer runs an updater.

Codex auto workers need explicit Git metadata grants. `workspace-write` protects
both the worktree's `.git` pointer and its resolved Git directory, so even an
index lock under `.git/worktrees/<id>` is denied. The common object store and
branch refs also live outside the worker's writable checkout. This is a sandbox
boundary, rather than Git file ownership. An existing broader writable root
(including a temporary directory), a different permissions policy, or yolo mode
can explain why a session can commit while another cannot; the old worker
reports alone do not establish which exception each successful worker had.
See [Codex's protected-path rules](https://learn.chatgpt.com/docs/agent-approvals-security#protected-paths-in-writable-roots).

On every Codex auto launch and resume in a linked worktree, Treadle adds four
`--add-dir` grants, resolved by Git rather than inferred from the folder name:

- The worktree's absolute Git directory (`<common>/worktrees/<id>`): index and
  index lock, HEAD and its reflog, COMMIT_EDITMSG, and rebase/sequencer state.
- `<common>/objects`: new blobs, trees and commits.
- `<common>/refs/heads/treadle`: worker branch refs and their adjacent lock files.
- `<common>/logs/refs/heads/treadle`: worker branch reflogs.

The directories exist before launch. The common Git directory itself, other
worktrees, repository config, packed refs, and other branch namespaces are not
granted. The main checkout gets no Git grants because its Git directory is the
whole common directory. Ask and yolo launch arguments are unchanged.

The regular `codex_auto_grants_only_linked_git_metadata_and_treadle_refs` test
checks the grants against a throwaway repository and linked worktree. The
macOS sandbox regression can be run without a model session:

```sh
cargo test codex_sandbox_commits_but_cannot_write_main -- --ignored --nocapture
```

It uses a temporary `CODEX_HOME`, disables the sandbox's implicit temporary
directory grants, confirms the default policy denies `git add` at `index.lock`,
then runs `codex sandbox` with the same writable roots as dispatch (0.165.0
selects the host backend directly; older CLIs called it `sandbox macos`). It
requires a successful add/commit on `treadle/t1`, a denied `git update-ref` on
`main`, and an unchanged main ref. This test passed on 2026-10-29 with Codex
0.165.0: the ungranted index lock was denied, the worker committed with the four
grants, and main's ref could not be changed. Earlier attempts in this agent
session failed before Git with `sandbox_apply: Operation not permitted`; the
successful retry exercised every assertion. The test stays opt-in because it
requires the external Codex CLI and permission to start a Seatbelt sandbox.

Working hooks do not survive an idle composer indefinitely: Claude and Codex
must show `esc to interrupt` in the screen tail, with a 3-second output/hook
grace period before a missing indicator clears Working to Idle. The update
precedes stuck detection. Conversely, a visible busy indicator overrides a
stale Idle hook. Explicit Waiting hooks and on-screen input dialogs still win.
Smith's `render/composer.rs` and `render/tests/composer/anchored_work.rs` confirm
the same active-turn indicator, plus narrow `… · esc)` progress lines and the
`enter steer · tab queue · esc interrupt` footer. Those equivalent forms are
included in the stale-hook check. Normal output-only Smith status is unchanged.

Smith exposes persistent `profiles.<name>.instructions`. A scratch project
confirmed `.smith/config.toml` profile instructions override the selected native
profile's instructions. No per-invocation instruction flag appears in help.
Treadle preserves the resolved instructions and adds its own marked block in
that worktree's project config. It does not alter the user's home config.

Native Smith metadata comes only from `config explain profile_order`, `profile`,
`description`, `posture`, and `model --profile <name>`. The importer does not open
auth.json, accounts.json, or provider tables. Codex native import lists filenames
only; `-p <name>` layers `<name>.config.toml` over its base config.

Codex's hook inventory includes SessionStart, PreCompact, PostCompact and
SessionEnd. Its session store has dated `sessions/.../rollout-*.jsonl` files;
the first `session_meta` payload includes `id`, `session_id`, `cwd`, timestamp,
and history mode, even for paginated sessions. Read only this metadata for
identity; do not scan conversations. Smith exposes project-filtered
`smith sessions list --project <worktree>`.

Codex unload investigation: `codex agents` is an interactive browser, with no
single-thread unload subcommand. `codex archive <id>` calls thread/archive;
the installed source also archives the thread's spawned descendants. The
app-server has connection-scoped thread/unsubscribe and eventual idle unload,
but that is not an exposed standalone CLI unload operation. Treadle therefore
does not archive sessions or control the shared daemon. After graceful PTY
shutdown, a Codex thread can remain loaded until the server unloads it. The
shared app-server is never killed or restarted.

Implementation boundaries:

- Manual tasks skip every Treadle brief injection and kickoff, retaining the
  normal environment, Claude hooks and resume flags. Smith's existing project
  config is left untouched, so native/project instructions (including an existing
  owner's managed brief in a shared worktree) can still apply. Treadle does not
  remove another running agent's instructions to make a manual guest bare.
- Manual Codex startup was verified on 2026-11-09 with Codex 0.167.0 through
  Treadle's adapter and dispatch path, using a disposable repository,
  `TREADLE_HOME` and private `server --no-lease` outside the agent sandbox.
  `workspace new --agent codex` persisted `manual:true`, an empty prompt and no
  profile. After Treadle handled folder trust, the empty composer accepted the
  first human message and the assistant answered `FIRST_TURN_OK`. Default
  pause-mode hibernate/wake kept the same process and session; close-mode
  hibernate exited with code 0 and wake used `codex resume <id>` in a new process.
  Both restored the same conversation with an empty composer and no kickoff or
  injected brief. After close/wake the assistant recalled `MARIGOLD-794` from the
  first message. No prompt or picker selection preceded the first message. The
  earlier `could not create PATH aliases: Operation not permitted` failure came
  from the agent sandbox, not Treadle.
- Session discovery excludes ids present immediately before launch and reads
  only metadata scoped to the worktree. Smith's observed list format is
  `session-<uuid>\t<unix-ms>ms\t...`; the id is kept with its `session-` prefix.
- Smith's brief overlay changes only the selected project's profile instructions,
  preserves the other settings and file permissions, and replaces the project
  file atomically. Linked configs outside the worktree and unsupported inline
  or dotted profile definitions are rejected without changing their contents.
  No home configuration or credential file is modified.
- Hibernate affects the agent, leaving extra user shells running. Settling still
  stops the agent and all its shells. Automatic sleep requires nonempty completed
  work and idle status; root uses overall board progress when explicitly enabled.
- A newly discovered native session can be ambiguous if another program starts
  another native agent in the same worktree at the same time. Treadle excludes
  preexisting ids and Codex subagent/internal threads, requires exactly one new
  id, and never resumes a global last session. Ambiguous discovery stays pending
  instead of guessing. This does not claim cross-process ownership guarantees.
