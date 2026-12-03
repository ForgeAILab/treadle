---
id: core-merge
type: submodule-design
title: Merge queue and checks
parent: module-core
status: draft
---

## Responsibility

Own merge readiness, preparation, previews, queued landing and the merge train.
Run configured checks in shell terminals, retain their results and coordinate
machine-wide check slots and conflict-repair workers.

Shared overlap parts use the configured scoped checks and machine-wide slots in
temporary detached worktrees. They remain on `treadle/shared/*`, off main, with
no separate review or queue landing; normal workspace reviews cover their shared
history. `land-part` cherry-picks one self-contained overlapping-file commit onto
main's current commit in isolation, refuses conflicts without changing the shared
ref, and rechecks it. Check failures and logs remain durable for lead-selected help.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/daemon/merges.rs`, `src/daemon/merges/`: merge handlers, preparation,
  queue, train, previews and their tests.
- `src/merge.rs`: check configuration, result records, CLI requests and the
  check shell runner.
- `src/check_slots.rs`: machine-wide check concurrency.
- `docs/merge-checks.json`: this repository's scoped check recipe.

## Interfaces

Board supplies task/workspace records and git/worktree helpers. Review supplies
current verdicts; Agents and sessions launches repair workers. Terminals hosts
check output. CLI and App request checks, previews and landing through HTTP API.

## Invariants

- Serialize landing through the merge gate; readiness includes workspace
  members whose own commits have not landed on the base and their current
  work/review state. A reviewed head on the base is landed, even if its old
  verdict is stale or requests changes, unless that member has new unlanded
  commits. Hand-landed peers use the same rule and existing merged display.
- A kept, Merged workspace starts a fresh round on an explicit merge command,
  `--when-ready` or app Merge action when its branch has new task commits.
  Readiness, check proofs, landing, keeping and settlement follow the normal
  queue path. Prior landings remain in `merge.history`, with commit, time,
  check log and attempt; the active commit/time clear until the next landing.
  No review round or pin is changed to make the workspace mergeable.
- With no new task commits, refuse explicitly with
  `Nothing new to merge; <name> merged at <sha>` through the existing error
  response and leave no persisted queue authorization. Treadle's own plain
  base integrations do not count as new task commits; recognize them by their
  message, second-parent ancestry and exact merge tree, as review pins do.
- Reuse checks only for the recorded committed tree. Dirty-tree checks remain
  visible but cannot certify a committed tree. A full worker `treadle check`
  on a clean tree with a recorded pass prints the reuse and runs nothing, both
  before its slot wait and when it reaches its slot.
- Focused checks (`check --focused`, each entry's optional `focused` command
  or its `run`) are the worker's inner loop: never reusable, not stored as the
  task's check or as tree proofs, and never a landing proof.
- Every check command sees the change it measures: `TREADLE_CHECK_KIND`
  (`worker`, `merge`, `main`), `TREADLE_CHECK_BASE` (merge-base sha with the
  task's base) and `TREADLE_CHANGED_FILES` (a `<log stem>.files` list beside
  the log), plus `CI=true` unless already set. The kind maps from the check's
  recorded kind; commands never infer it.
- Select configured checks by changed paths, respect timeouts and shared
  check slots, and retain output and failures for inspection.
- Checks remain direct server-owned PTYs. The machine update transaction closes
  admission in the machine-wide slot pool before observing running checks. All
  slot entry paths (worker/focused, review preparation, train, landing, shared
  parts and main baseline) honor that barrier, including inherited check leases.
  A closed barrier admits no queued runner and takes no worker check lock.
  Keep its guard through server lock release; dropping it abandons the update
  and reopens eligibility without replaying a check command. Machine server owns
  the actual update transaction; `daemon::check_admission` supplies its narrow
  guard. A check never survives an update: it finishes or is stopped first.
- An admitted slot covers command sequencing and final result/proof persistence.
  A runner lease also covers each direct child's final reader drain. Cancellation
  kills the owned check process group and retains that lease independently of
  the dropped future until exit is sealed. Only a closed barrier with no live
  slot or draining runner can yield an update permit. Update preparation itself
  never stops checks, restarts commands or creates proofs; focused reports stay
  non-reusable, and abandoned HTTP callers retain the existing run-once policy.
- Landing and settlement follow explicit requests or configured automatic
  policy. Conflicts retain a repair path rather than discarding either side.
- Worker, train and landing checks record their kind at the start, including
  slot tickets. Worker checks display accent `checking`; only train/landing
  checks display green `merging`. Check commands and stage strings never
  decide the kind.
- Stored queue authorization is distinct from a numbered landing order.
  Before readiness, the merge status is `armed` with no position; readiness
  loss clears numbering, and cancellation reads `cancelled`. `/api/state`
  and `/api/merges` publish the same daemon-derived merge presentation.
- Pending plans across workspace members block review/merge readiness.
  Settled wins over merged and any active overlay in workspace display.
- The merge worker stores the blockers and reason it evaluated for each queued
  item, with `blockers_at`, when they change; state reads never run git for
  them. A queued merge with a stored blocker reads `Waiting` with that first
  blocker as its detail in the API, CLI, watch and app rows. Base-checkout
  tracked changes name up to five paths and say `Default` for the project's
  own checkout; a running Default agent is told once per path list.
- Landing re-checks passed review pins against the exact head it lands, using
  the review pin rules; a task commit after the pass blocks landing until a new
  round passes, while Treadle's own base integration does not.
- The scheduler releases `merge_running` on drop, including a panicking or
  cancelled tick. A server panic flushes `server exit: panic` and exits 101;
  the app restarts it once and reloads the board. Hosted terminals survive;
  unfinished checks are reported as interrupted from their durable markers.
- Git commands default to 120 seconds and support an explicit timeout. Timeout
  or cancellation kills the process group; timeout errors name the command.
  Changed-file and overlap queries use the asynchronous runner. Request-work
  permits cover one future poll, never an asynchronous wait. Lifecycle order
  is workspace owner, task, then PTY blocking slot.
- Landed-member facts are computed asynchronously and keyed by captured base
  and topic commits plus member review pins. Synchronous readiness and status
  projections only read completed facts and never wait for git while holding
  the board cache. Concurrent queries share one result; failures remain retryable.
  The queue ticker and explicit async readiness checks refresh facts; reads
  schedule no work. Publishing changed landed facts invalidates cached rows.
- Re-observing the same item error retains its original blockers_at and task
  record. A changed error or a new attempt still records a transition.
- An item queued before dispatch, with no branch or no commits, waits with
  `Waiting for the task to start`. Readiness, changed-file and overlap errors
  belong to that item's `merge.error`; healthy items still land. Queuing again
  and starting a new merge attempt clear the item's previous error. Main's
  failing baseline retains its existing stop behavior.
- An internal queue error is never only a log line. Three identical failed passes stop
  the queue in daemon memory: queued items read `queue_stopped` with the
  error's first line, the manager is told once, and the error is logged once,
  then at most every 10 minutes. The next pass that succeeds clears it.
- Main's baseline check, and a shared part's check, run in a detached
  checkout prepared like a new task worktree: the `.worktreeinclude` copies,
  then `worktree_setup` within `worktree_setup_timeout`, with the output at the
  head of the check's log. A cached main result is keyed by the command, the
  setup command and the `.worktreeinclude` contents, so a result from a
  differently prepared checkout is never reused. A failed preparation runs and
  caches nothing.
- Main takes the blame only for the same failure: a failing test name both
  logs share when either names tests (cargo `test <name> ... FAILED` lines and
  its `failures:` list, Go `--- FAIL:`, pytest `FAILED`), otherwise the same
  first error line after stripping ANSI codes and normalizing digits and
  absolute paths. Then the item leaves the queue, held at `main_failing`, and
  the manager is told once. Main moving never resumes it; only an explicit
  merge or Retry re-queues it, after dropping that commit's cached failing
  baselines.
- When main fails differently, or its checkout's preparation fails, the item's
  own failure stands: it takes the normal landing-check failure path and is
  never held at `main_failing`.
- Each of these outcomes stores `main_note` on the merge record: the command,
  main's first error line (or the setup error) and the item's failing tests (or
  its first error line). `main_failing`, and `check_failed` with a note, carry
  a `blocked` need with that text as its reason and detail, so it shows in
  Needs you and notifies. A new failing main commit gives the need a new
  identity. An explicit merge clears the note.

Worker checks run independently of the HTTP caller, including slot waits, and
record their results as usual. A request whose caller disconnects keeps its
place and runs once.

A task has at most one waiting worker check of each kind. A new full request
replaces all of the task's waiting worker requests; a new `--focused` request
replaces only waiting `--focused` ones, never a waiting full check. The new
request takes the oldest replaced place in the slot line. A replaced request
ends at once with `replaced` and no report; `treadle check` prints
`Replaced by a newer treadle check. This is not a failure; the newer check
reports the result.` and exits with status 3. A started check is never
replaced; newer requests wait for it.

A waiting worker request holds neither the task's check lock nor a slot. At its
turn it takes both together. While the lock is busy its ticket is held: it keeps
its place and later tickets may start, so no slot idles and review preparation,
landing and main checks never wait behind a worker request that has not
started. With its slot and lock, a full request first reuses a recorded pass of
the clean worktree's tree for the same commands, as `--list` does: it returns
that report with `reused`, runs nothing and records nothing.

If the caller drops before consuming the response, the task's agent may receive
one result through normal tell delivery, held while busy. A pass, stating the
command count, is sent only while the task has a step in progress. A failure,
naming the first failing command, a short summary and the log path, is sent only
while the worktree's tree is still the failed tree. Received, reused and
replaced responses, user-stopped checks, train checks and landing checks send
nothing.

## Check inputs

The tracked recipe is `docs/merge-checks.json`; the effective settings live in
the excluded `.treadle/config.json`. Path selection must cover files read by
tests and their build/scripts, including shared sources and fixtures outside
the check's own tree. This audit records inputs outside the original core
(`src/**`, `tests/**`, `Cargo.*`), app (`app/**`, `src/**`) and iOS (`ios/**`)
selections. Paths below are repository-relative.

| Check | File read | By which test or script |
| --- | --- | --- |
| Core: `cargo test --offline` | `app/src/**`, `app/tests/**/*.rs` | `spec_ownership_tests::every_core_and_app_source_file_has_exactly_one_spec_owner` walks every file in `app/src/`; `test_wait_tests::fixture_waits_use_the_shared_budget` reads Rust sources in both app trees. `workspace_status::tests::surfaces_cannot_restore_removed_status_derivations` also embeds app status surfaces; `cua::overlay_model_tests` imports the app cursor model. |
| Core | All unignored `**/*.md`, including `docs/modules/*.md`, `app/SPEC.md`, `app/src/**/SPEC.md`, `README.md` and `docs/research/*.md`; `**/.gitignore`, `**/.ignore` control the walk | Both `spec_ownership_tests` tests call `specs::scan`, which opens Markdown throughout the repository before parsing frontmatter. `daemon::review::module_scope::tests::repository_ownership_uses_existing_explicit_code_paths` scans the same graph and reads ownership documents. |
| Core | `docs/mobile/snapshots/all-open.json`, `docs/mobile/events/replacements.json` | `daemon::remote::state::tests::replay_replacement_removal_and_scope_match_fixtures` |
| Core | `docs/mobile/plans/two-documents.json`, `docs/mobile/plans/unavailable.json`, `docs/mobile/actions/dispatch.json` | `daemon::remote::action_tests::{shared_plan_fixtures_decode_as_full_task_snapshots, wire_bodies_are_closed_and_require_null_preconditions}` |
| Core | `docs/mobile/pairing/admin.json`, `docs/mobile/status/merge-attention.json` | `daemon::remote::tests::settings_and_pairing_shapes_match_contract_fixtures`; `workspace_status::tests::mobile_merge_attention_fixtures_keep_merge_state_off_agents` |
| Core | `app/assets/icon/treadle-256.png` | PNG includes in evidence, snap, review, daemon archive/review/tasks tests and `tests/computer_use.rs` |
| Core | `app/docs/fixtures/review-status/report-reviewing.png`, `app/tests/data/fixture_app.py` | Capture/evidence test in `tests/terminals_cli.rs`; fixture lifetime tests in `tests/fixture_cli.rs` |
| Core | `.worktreeinclude` | `worktree_setup::tests::directory_negations_skip_lock_and_pid_files` |
| Core | `app/vendor/gpui-cn/src/terminal/png.rs` | `src/main.rs` imports the shared PNG decoder exercised by the terminal/screenshot PNG tests. |
| Core and app: `bash app/scripts/test.sh` | Root `build.rs` (app also reads root `Cargo.toml` / `Cargo.lock`) | Cargo builds both binaries for app tests; `app/build.rs` imports root `build.rs`, which reads the root package version. App project-store, settings and socket tests launch the freshly built core CLI. |
| App | `tests/support/mod.rs`, `tests/data/message_agent.py` | `app/src/daemon.rs` imports socket-test support; `fixture/collisions.rs` embeds the agent script for collision fixture scenes. |
| App | `docs/mobile/pairing/admin.json`, `docs/mobile/pairing/exchanges.json`, `docs/mobile/logs/audit.json`, `docs/mobile/status/merge-attention.json` | Remote fixture server, `remote` and settings remote-page tests; the shared `src/workspace_status.rs` fixture test also runs in the app crate. |
| iOS: `bash ios/scripts/check.sh` | `docs/mobile/**` | `check.sh` runs `diff -qr` against `ios/Fixtures/mobile`; Swift `MobileFixtures` tests read the bundled copy. `ios/scripts/test-scripts.py` also links these trees when exercising `check.sh`. |
| iOS | `app/DESIGN.md` | `StatusMarkTests.testStatusMarksMatchMacTable` resolves the Mac status table relative to `#filePath`. |

The app script also calls `test-daemons-test.sh` and `check-test-daemons.sh`;
both read `app/scripts/test-daemons.awk`, already covered by `app/**`.
The cleanup gate judges only the checking build's own leftovers, found through
that build's recorded fixture provenance and process tree. Other builds'
roots, PTY hosts and daemon logs are reported as warnings; the gate never fails
on them or deletes them.
Other Rust reads use covered fixtures or files generated in temporary projects.
iOS icon/catalog, notice, terminal-capture and fixture reads stay under `ios/`.
Its Python scripts read iOS files, generated build settings/captures or a supplied
daemon binary; `check.sh` calls only `build-product.py`, not the daemon smoke or
capture generators.

Markdown is a deliberate exception to docs-only skipping: even an ordinary
README or research document is read by the core graph tests and could introduce
spec frontmatter. Narrowing that selection requires changing the scanner/tests.
Unread docs such as `docs/research/notes.txt` still select no check; do not use a
blanket `docs/**` or repository-wide `**` pattern.
