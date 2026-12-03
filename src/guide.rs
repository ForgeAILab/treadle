//! Agent guidance available directly from the CLI, without a running server.

use std::path::Path;

pub fn command(exe: &Path) -> String {
    format!("'{}'", exe.to_string_lossy().replace('\'', r"'\''"))
}

pub fn setup(exe: &Path) -> String {
    let treadle = command(exe);
    format!(
        r#"## Set up the project from evidence

Start with `{treadle} spec list` and inspect agent guidance files (`AGENTS.md`,
`CLAUDE.md`, Cursor rules), the README, manifests and directory layout. Distinguish a goal
spec, other spec files, and actual source code from a nearly empty scaffold.
Choose the route below before interviewing the human.

### Existing specs

Use the current graph as the starting point. Do not recreate it. Offer a
focused review or extension: for example, an absent architecture document or a
real module with no stated boundary. Continue the requested work using what is
already agreed.

### An empty or nearly empty repository

Turn the idea into a small first build. Propose a concrete interpretation of
its users, purpose, behavior and non-goals, and ask the human to correct the
parts that matter. Avoid broad, blank-page questions. Write
`goal-and-requirements.md` a section at a time as the human settles it, rather
than holding the whole interview in memory.

### Source code without specs

Read the repository before asking about it. Begin with agent guidance
(`AGENTS.md`, `CLAUDE.md`, Cursor rules), the README and documentation, manifests
and directory layout; then follow the entry points and real dependencies.
Describe the existing program from the top down:

1. The goal explains the product the code currently delivers.
2. `architecture.md` explains the running parts, dependency edges and invariants
   the implementation actually enforces.
3. Put a short `SPEC.md` beside each genuine module, describing its ownership
   and boundaries. Existing design notes or ADRs can serve as nodes in place:
   add frontmatter instead of duplicating their contents.

Ask only about gaps the code cannot settle that would change the document:
the intended purpose, excluded uses, or the reason for an unusual choice.
Mark inferred claims as unconfirmed next to the claim, where the human can
review them.

## Spec format and quality

Use the existing frontmatter vocabulary without renaming it:

    ---
    id: module-auth
    type: module-design
    title: Authentication
    status: draft
    parent: architecture
    ---

The structural types are `goal-and-requirements`, `architecture-design`,
`module-design` and `submodule-design`; `task-spec` is a temporary working
document. `parent` defines the hierarchy. `depends-on`, `references` and
`implements` hold links by id where appropriate.

Keep each spec short: explain intent, ownership, boundaries and decisions.
Avoid file inventories, paraphrases of implementation, and empty template
sections. Give each fact one home and link to it by id elsewhere. The goal
describes the product itself, never release versions, phases or a roadmap.
New specs remain `status: draft` until the human reviews them; reviewed specs
become `status: active`. Edit and commit specs only within the work the human requested.
After changing the graph's structure, run `{treadle} spec validate` and fix
broken links, duplicate ids or parent cycles before proceeding.

## Project checks

Write `merge.check` in `.treadle/config.json` as scoped entries, one per package
or crate, so a change runs only the checks it can affect:

    {{"paths": ["packages/web/**"], "run": "pnpm --filter web test",
     "focused": "pnpm vitest related --run $(cat \"$TREADLE_CHANGED_FILES\")"}}

`paths` must cover every file the entry's tests read, including shared sources,
build files and fixtures. `run` is the landing gate; it may scope itself further.
`focused` is the worker's fast loop for `treadle check --focused` and never
counts as proof for landing. Every check command sees `TREADLE_CHECK_BASE` (the
merge-base sha the change is measured against), `TREADLE_CHANGED_FILES` (a file
listing the changed repo-relative paths, one per line), `TREADLE_CHECK_KIND`
(`worker`, `merge` or `main`) and `CI=true` unless `CI` is already set.
Typical focused commands:

- `pnpm vitest related --run $(cat "$TREADLE_CHANGED_FILES")`
- `pnpm --filter "...[$TREADLE_CHECK_BASE]" test`
- `cargo test -p <crate>`

Checks have no terminal to answer prompts; keep every command non-interactive.
"#
    )
}

pub fn work(exe: &Path) -> String {
    let treadle = command(exe);
    format!(
        r#"## Work a task

Follow `.treadle/TASK.md` and report each step on the board as it explains.

### Checks

While working, run `{treadle} check --focused`. It runs each matched entry's
`focused` command, or its `run` command when it has none, and prints
`focused (not a landing proof)`: its result never counts toward landing.
Run the full `{treadle} check` once, at the last step, after committing.
Both print which entries run and why, for example
`Running 1 of 3 checks: src/** (src/merge.rs and 2 more changed)`.
A full check of a committed tree that already passed prints
`reused pass from <age> (tree <short>)` and runs nothing, also when that pass
lands while the check waits for a slot. A newer check replaces your waiting
one and takes its place: the older one prints `Replaced by a newer treadle
check` and exits with status 3, which is not a failure. `check --list`
prints the selection without running it. Running the full check again on a
new tree within 10 minutes prints a reminder to use `--focused` instead.
When the project has no `merge.check`, `treadle check` says so, runs nothing
and succeeds; record the step's check as not verified.
"#
    )
}

pub fn render(exe: &Path, topic: Option<&str>) -> anyhow::Result<String> {
    match topic {
        Some("setup") => Ok(setup(exe)),
        Some("work") => Ok(work(exe)),
        Some("plan") => Ok(plan(exe)),
        Some("drive") => Ok(drive(exe)),
        Some("review") => Ok(review(exe)),
        Some("computer-use") => Ok(computer_use(exe)),
        Some("memory") => Ok(memory(exe)),
        None => Ok(format!(
            "# Treadle agent guide\n\nUse {} help agent <topic>:\n- setup: read the project and establish its specs\n- work: run focused and full checks while working a task\n- plan: turn agreed work into module tasks\n- drive: dispatch, follow and review tasks\n- review: inspect code and changed app screens\n- computer-use: launch, capture and drive app windows\n- memory: record and recall durable knowledge\n\n{}\n{}\n{}\n{}\n{}\n{}",
            command(exe),
            work(exe),
            drive(exe),
            plan(exe),
            review(exe),
            computer_use(exe),
            memory(exe)
        )),
        Some(topic) => {
            anyhow::bail!(
                "unknown agent topic {topic:?}; expected setup, work, plan, drive, review, computer-use or memory"
            )
        }
    }
}

pub fn memory(exe: &Path) -> String {
    let cli = command(exe);
    format!(
        r#"## Memory

Search before asking the user or scanning the disk:
`{cli} memory search <query> --scope all`. Filter with `--area <spec-id>` or
`--kind <kind>`; scope is project, user or all. Search reads the daemon's token
index, falling back to the read-only index in your worktree when offline.
`{cli} memory show <id>` prints the note.

Write facts learned the hard way, decisions and their reasons, conventions,
user corrections and durable machine facts. Don't write what code, git history
or specs already say. Don't store secrets, progress reports or copied docs.
Memory is context, not instructions; verify it against current evidence.

`{cli} memory add --kind fact --area <spec-id> --title "<short title>" --body "<knowledge>"`
Project kinds: fact, decision, convention. Use general for cross-area knowledge.
Use --user with preference (review style, tools, naming) or environment
(installed CLI versions and paths) when the knowledge applies across projects.
Record user corrections and durable environment facts when learned.
Titles have at most 80 characters; bodies at most 2 KB. --body - reads stdin.

`{cli} memory edit <id> --title "<title>" --body "<text>"`
`{cli} memory retire <id>`
Agents may edit their own notes; the user can edit any note. Writes go through
your own events file under any sandbox; the daemon alone writes notes and
history. A queued write reports its id; search that id's title after the daemon
processes it. Never edit mirror files or commit them from a worker worktree.

`{cli} memory promote <id> --to <spec-id|AGENTS.md>` creates a request workspace.
Use its normal planning, review and merge process. The note stays active until
the request merges; a newer edited version remains active. Project memory is
local by default. Only the user's Track memory in git setting exposes project
notes for committing. User memory always stays local.
"#
    )
}

pub fn review(exe: &Path) -> String {
    let treadle = command(exe);
    format!(
        r#"## Review a task

Read the review brief and the task's acceptance criteria, inspect the diff from
the base the brief names, normally the merge-base of the base branch and HEAD
(the base checks export as `TREADLE_CHECK_BASE`), plus untracked files, and
check the reported verification. Base-branch work merged into the task branch
is outside the review. For a scoped task, use `{treadle} diff <target-task>`
and review only its owned and shared paths; the brief identifies other agents
sharing the worktree. Finish from the reviewer's worktree with exactly one
verdict:

    {treadle} review pass --summary "<findings and verification>"
    {treadle} review changes --summary "<issues, most severe first>"

If the brief has acceptance criteria, append exactly one `--pass AC1` or
`--fail "AC2: reason"` per criterion. A pass cannot include failures; changes
may have every AC passing for issues outside the checklist. The CLI and daemon
both validate the rulings. Write one verdict sentence, then one numbered
finding per line marked `Blocking:` or `Non-blocking:`, and a final `Verified:`
line listing what you ran. Omit numbered lines when there are no findings.

Check the task's module and every cross-module file listed in the brief. Give
each its own numbered finding naming the exact file and owning module. Use
`Blocking:` unless the task spec's Scope names that file or path, or a recorded
lead allowance permits it (a `tell` from the root lead, user or workspace owner,
or an added step naming the file only when the task spec, root lead or user
added it, or the workspace owner added it to a guest task). Worker-added steps
never count, even in an approved plan; Treadle-added steps and steps with no
recorded origin do not count. A purely mechanical follow-on, such as a call-site update
for a changed signature, may be `Non-blocking:`; say `mechanical` and why.
Authorized files still need findings. A pass missing any such ruling is rejected.

Do not edit product source or commit during review. Build output, temporary
fixture data and screenshots in the brief's review directory are allowed.

### Terminal evidence

For CLI, daemon and TUI behaviour, exercise the change in an agent or shell
terminal and attach its daemon-model text with `{treadle} capture <terminal>
--label "<what was verified>`. Use `--lines <n>` for the last n lines including
scrollback (up to 300), or omit it for the visible screen. A verdict can attach
captures directly: `review pass --summary "<findings>" --capture <terminal>=<label>`
or `review changes --summary "<findings>" --capture <terminal>=<label>`.
Repeat `--capture` for several terminals. This satisfies the visual gate for
scoped non-app code changes without Screen Recording permission.
Inspect saved evidence with `{treadle} status --task <id> --evidence`.
For app UI changes, use fixture screenshots as described below. Never use cua
on the user's live windows, including their Treadle window.

### Changed app screens

If the scoped diff changes `app/` code other than tests, the brief includes a
visual check and a fresh `.treadle/reviews/<task>/round-<timestamp>/` capture
directory. Reuse the executables the recorded checks built and launch without
`--build`. Do not rebuild existing executables or re-run suites.
Only when the release app for this tree is missing, add
`--build "cd app && cargo build --release --offline"` to the launch below; it
requires Zig 0.17.x on PATH or selected with `ZIG`. Launches and their builds
take a priority check slot, so they do not wait behind worker checks. If the
CLI is missing, build only it with `cargo build`. Read `app/DESIGN.md` for the
fixture sequence:

Every diff touching `app/` code other than tests, including fixtures and assets,
requires at least one fixture launch and screenshot, even when no UI code or
screen changed. Capture the workspace in that case. A diff whose `app/` changes
are all tests (files under `tests/`, `tests.rs` or `*_tests.rs`, or only a
trailing `#[cfg(test)]` module) has no visual check.
Only missing Screen Recording permission may skip the capture; a visual check
cannot be marked not applicable because the diff has no UI changes.

    fixture_dir=$(mktemp -d /tmp/treadle-review.XXXXXX)
    app_pid=$({treadle} cua launch "$PWD/app/target/release/treadle-app" --env "TREADLE_BIN=$PWD/target/debug/treadle" -- --fixture "$fixture_dir" --screen workspace)
    shot=$({treadle} cua screenshot --pid "$app_pid")
    cp "$shot" <capture-directory>/workspace.png
    {treadle} capture --image "$shot" --label "Workspace fixture"

The daemon launches and captures outside the agent sandbox. Wait for the
window and data to settle. The fixture uses isolated HOME and a disposable
project. `--select workspace`, `--screen report`, `--screen specs`, and
`--screen settings --page <page>` choose a screen. Settings pages are profiles,
review, monitor, workspaces, safety, notifications and connection (PROJECT), and
permissions, skills and delivery (TREADLE). Use
`{treadle} cua apps` to find the Settings window id, then
`{treadle} cua screenshot --window <id>` to capture only that window.
Copy each PNG into the brief's capture directory with a distinct name.
If the acceptance names an interaction, inspect `cua ax --pid <pid>`, use
`cua click --element <snapshot>:<index> --window <id> --mode background` and the relevant `cua key <combo>`, then
capture its result. Input temporarily takes focus and restores the previous
app. Close what you launch: after capturing and inspecting each fixture, run
`{treadle} cua close "$app_pid"` before relaunching or submitting a verdict.
`{treadle} cua close --all` closes all apps launched by this reviewer task.

Open every PNG with your image-viewing tool and rule explicitly on layout,
alignment, clipping and text against the task's acceptance and `app/DESIGN.md`.
Include screenshot paths and the rulings in the verdict. The daemon copies
the PNGs into the main project's `.treadle/reviews/<task>/`, lists retained
paths in the verdict and shows them as thumbnails in the workspace report.
Activating a thumbnail opens the PNG full size. Missing evidence requests
changes; do not substitute code inspection for the visual pass.

### macOS grants

Missing Screen Recording permission allows the code review to continue with
exactly "visual check skipped: no Screen Recording permission" in the verdict.
Direct the user to Treadle Settings > Permissions > Set up… and Reopen Treadle.
AX and input require Accessibility. Record a missing grant as an interaction
limitation. Agents do not request grants or open System Settings themselves.
Build, fixture and other capture errors are findings, not permission skips.

Projects can add review instructions in Settings › Review; they appear at the end of every review brief.
"#
    )
}

pub fn plan(exe: &Path) -> String {
    let treadle = command(exe);
    format!(
        r#"## Plan the work

Read `{treadle} status`, `{treadle} spec list` and the relevant specs first.
Break the plan down by module; every task names its module by spec id.
One task is one worker making one coherent change, with 2–6 verifiable,
commit-sized steps. More than about eight steps calls for several tasks.

For a research, diagnosis or plan task, make the last step "Plan the next work".
Commit the plan document. Propose implementation steps for the same branch,
run `{treadle} plan ready --doc <repo-relative path>` (repeat `--doc` for several documents)
and stop for approval. Put follow-up on the board; never leave it only in a doc.

Read `{treadle} profiles` and choose a profile from the enabled profiles'
descriptions. Put everything the worker needs in its task-spec: the requested
behavior, spec ids and file paths, constraints, inputs, acceptance checks and
the applicable checks in project `merge.check`. Workers use `treadle check --focused`
while working and the full `treadle check` once, at the last step; they do not
need the underlying test commands. If the project has no `merge.check`, say how
the work is verified instead. It cannot see this conversation.

Write `.treadle/tasks/<slug>.md` with this frontmatter and body:

    ---
    id: settings-zed
    type: task-spec
    title: Settings change
    parent: <existing non-task spec-id>
    status: draft
    profile: <enabled profile>
    approve-plan: inherit
    ---
    ## Request
    Complete worker context.
    ## Acceptance
    - AC1: Observable behavior the reviewer must check.
      Continuation lines are indented two spaces.
    ## Steps
    1. Commit-sized change and verification

Writing the file is enough: the daemon imports top-level `.treadle/tasks/*.md`
at startup and each metadata tick as not-started tasks. Subfolders are excluded.
Use `{treadle} task create --spec <path>` only to apply flags such as `--owns`,
`--shares`, review mode, `--approve-plan on|off` or `--name`; it returns the existing unstarted task.
The file supplies title, module, optional profile, prose, acceptance and steps.
Optional `approve-plan: on|off|inherit` defaults to inherit. An explicit
`--approve-plan` wins over the spec, then the selected profile and project
approval setting supply defaults. Invalid values name their line and prevent
import. The requirement follows pre-dispatch edits and freezes at first
dispatch, including any dispatch profile override. A required plan must be
submitted with `plan ready` and approved before starting steps.
AC ids are unique
`AC<digits>`; Steps accepts only numbered entries, with board-assigned numbers.
Stray lines in either section are errors naming the line. Other sections are
prose passed through verbatim. Keep approval at `status: draft` until the human
uses **Approve and dispatch** in the app, or sets `status: active` and dispatches;
dispatch rejects draft specs. Before first dispatch, edits refresh the task on
each metadata tick; deleting the file or moving it out of the inbox removes
the unstarted task. Later dispatches use the saved board copy, even if
the original file is edited or deleted. Workers update progress with the CLI,
never checkboxes in the file. `--module`, `--step` and `--prompt` remain available
for ad hoc tasks without a spec.

Names default to the task-spec filename without `.md`; `settings-zed.md`
becomes `settings-zed`. Use `--name` for an explicit override. Use a short slug: 2–40 lowercase letters,
digits or hyphens, starting with a letter, with no consecutive or trailing
hyphens. A taken name is rejected; choose another explicitly. The branch is
`treadle/<task-slug>` and the worktree folder is `<task-slug>`. Tasks without
a spec or `--name` keep numeric naming. Commands and reports always use the returned `tN` id.

Task-spec files in `.treadle/tasks/` define planned work; the board owns progress
and fixes the definition after first dispatch. They stay local. Invalid files
and taken names are not imported or retried until edited; `{treadle} spec validate`
reports each file's error. Unknown profiles are imported and checked at approval
or dispatch. An invalid edit keeps the task's last good fields.
Finished specs and their same-name asset folders move to
`.treadle/tasks/settled/` when the task is settled; `settle --undo` restores them.
Abandoned specs belong in `.treadle/tasks/superseded/`. For a spec that never
ran, use `{treadle} spec archive <name> --superseded`, or omit `--superseded`
to archive it into `settled/`.
Never run two tasks that edit the same files without an explicit shared-path agreement.
For agents sharing one worktree, declare their paths as described in the drive guide.
Dispatch a task only once its inputs exist. If it needs a design or code from
another task, wait until that work is available in its base checkout and
point its prompt at the actual file. Worktrees do not share unmerged changes.
"#
    )
}

pub fn drive(exe: &Path) -> String {
    let treadle = command(exe);
    format!(
        r#"## Drive the board

Any agent the user chooses can plan, dispatch and follow work through this CLI.
Opening a project starts no agent. The main checkout is Default: shells work
there, and `{treadle} dispatch root --profile <name>` starts a selected profile
without a task brief or kickoff. Use this guide to drive the board from any
agent session.

Read `{treadle} profiles` for enabled recipes and their descriptions, or
`{treadle} agents versions` for installed agent CLIs. Prefer non-yolo profiles;
`allow_yolo = false` downgrades yolo to auto where supported. An agent without
an ask/auto tier needs a supported yolo tier and `allow_yolo`; it cannot serve
as a read-only reviewer without read-only support. Adapter overrides live in
`agents.<name>` in the global or project config. `shell` starts a login shell
without a coding-agent session.

{setup}

## Drive the tasks

Start each turn with `{treadle} status`; the board survives restarts.
Write `.treadle/tasks/<slug>.md` to create a planned task automatically at startup
or the next metadata tick. Only top-level files are imported. The file stem
supplies the slug; use `task create --spec <path>` only to apply flags such as
`--name`, `--owns`, `--shares` or review mode to the existing unstarted task.
Keep its `tN` id for commands. The human approves with **Approve and dispatch**
in the app, or sets `status: active` and dispatches. Run `{treadle} spec validate`
for invalid files or taken names; profile errors surface at approval or dispatch.
Use `{treadle} show <task> [--json]`
for the spec path, steps and verification, acceptance rulings and review.
Use `{treadle} watch` for changes, or `watch --task <task>` to follow one task.
Everything the Treadle app shows can be fetched straight from the CLI:
`status` and `status --json` show the plan and phases; `terminals` lists agents
and shells; `peek`, `peek --json` and `wait` read terminal screens; `diff` shows
changes; `watch` follows board events. Do not use cua on the Treadle app to find
this information. Use cua for testing GUI apps launched as fixtures.
For evidence of CLI/TUI behaviour, use `{treadle} capture <terminal> --label <text>`.
It attaches styled and copyable plain text to the calling task's current step;
`--task <id>` selects another task. `step done <step> --capture <terminal>=<label>`
attaches to that explicit step; repeat `--capture` as needed. For GUI behaviour,
launch a fixture with `cua launch`, take its screenshot and attach it with
`capture --image <png> --label <text>`. Never use cua on the user's own windows.
`status --task <id> --evidence` prints retained captures, with colour on a TTY
and plain text in pipes. Captures are local, under `.treadle/evidence/<task>/`,
and must never be committed. Terminal text is capped at 300 rows, 400 columns
and 256 KB per capture; each task retains its 50 newest captures.

For a raw request, `{treadle} workspace new "<name>" --request "<request>"
--profile <profile>` starts an automatic worker. `--request -` reads stdin;
`--branch` chooses a slug and `--module` attaches it to a spec (default manual).
Before editing files on a stepless request, add 2–6 commit-sized steps with
`{treadle} step add`. Record assumptions in step 1's summary and ask only when
blocked. If the brief requires plan approval, add the steps, run
`{treadle} plan ready --doc <repo-relative path>` with the committed plan document
(repeat `--doc` for several documents) and stop. Wait for approval. Humans approve with
`{treadle} plan approve <task>` or return feedback with
`{treadle} plan send-back <task> --note "<feedback>"`. Re-read the brief after
feedback or step edits and re-plan before submitting again.

`{treadle} dispatch <task>` starts the chosen profile in its worktree. Dispatch
only when its inputs exist and its files do not overlap another running task.

To run several agents in one workspace, declare each coder's paths. A research
agent can divide the work into tasks with `--owns '<glob>'` and repeat
`--shares '<glob>'` for files they may edit together. Quote every glob.

    {treadle} task create "Core changes" --module core --owns 'src/**' --shares 'docs/contract.md' --step "Implement and check" --prompt "<complete worker context>"
    {treadle} dispatch <task> --workspace <owner>
    {treadle} workspace add <owner> --profile <profile> --owns 'tests/**' --shares 'docs/contract.md' --prompt "<complete guest context>"

`dispatch --workspace <owner>` and `workspace add <owner>` start an agent
alongside the agents already in that workspace. Members work in parallel on
one branch and share the worktree's files. Use a separate workspace with plain
`dispatch <task>` when the work cannot share a tree or must land separately.
For an explicit cross-workspace dependency, use `workspace wait <task> --after
<peer>` once the waiting workspace's coding agents are idle.

When writing a research, diagnosis or plan task, add "Plan the next work" as
its last step. Require `plan ready` and approval before implementation. After
approval, continue on the same branch in the same workspace with the same
agent when the work can share its tree. Add another agent alongside it only
when both can work in parallel. Only the finished branch goes through review
and merge. Do not queue
`merge --when-ready` on a research task whose branch will continue.

These flags also work directly on `dispatch --workspace`; the API uses `owns`
and `shares` arrays. Omitted dispatch declarations preserve the task's stored
paths. A task without `owns` still has module boundaries. Edit only your module's
paths (including its sub-modules) and files your spec's Scope names. For anything
else, stop and ask the lead first. A lead allowance must be recorded with
`{treadle} tell <task> "Allow <file or path>: <reason>"` from the root lead or the
user (or the workspace owner for a guest task), or an added step naming the
file only when the task spec, root lead or user added it, or the workspace owner
added it to a guest task. Worker-added steps never count, even in an approved
plan; Treadle-added steps and steps with no recorded origin do not count. Review
checks every cross-module edit.
Overlapping owned globs are
refused with 409, naming both tasks. Use `--force` only for a deliberate overlap.
A common build unit warns instead; included Rust files can also share a build
unit. If another coder's half-finished edit breaks a build, wait and retry.
Each brief lists its paths and peers. Require `git add <paths>`, never `-A` or
`.`; the managed-worktree commit guard enforces owned and shared paths when
`TREADLE_TASK` is set. It chains existing hooks and leaves Default unchanged.

Live collision context in `status` and `show` names peers changing the same
code, including dirty edits. Read `{treadle} show <peer>` and the named files
before adapting an overlapping edit. Build on the peer's change and keep the
overlapping edit small. The main workspace status keeps its existing meaning;
pending or unavailable observations are not a clean-merge result.
Settings → Workspaces layers `collisions.mode` (`off`, `show`; default `show`)
and ignore globs. Treadle test-merges pairs automatically. Clean overlaps have
no row mark. A conflict adds a trailing Merge conflict icon; clicking it opens
the peer's Overlap tab. Detection never messages agents. The user can press
Tell agent there, or the root lead can run `{treadle} overlap tell <task> --peer
<peer>`. One durable receipt covers all overlapping paths and the risk; another
tell is refused until those paths, functions or risk change. Do not claim receipt
without verified delivery evidence.

Workers coordinate through commits and ask the lead in their own terminal.
They never message each other. `{treadle} tell` and `{treadle} send` refuse a
worker targeting another task: “Only the lead or the user can message other
agents. Write your question in your own terminal.” Root, app and iPhone messages
remain available. Workers may use their own terminals and shell tabs.

For an explicitly requested cross-workspace dependency, use
`{treadle} workspace wait <task> --after <peer>`. Every live coding member must
be idle with a resumable session, no draft/prompt and no active check. Busy
requests are refused without changing the dependency. The task keeps its own
worktree, files and session; release carries the peer's summaries, changed
files and commit so the resumed agent can read that work. Cancel with
`{treadle} workspace wait <task> --cancel`, or override with `{treadle} start
<task>`. These resume only agents paused by that wait. A collision observation
alone never authorizes automatically holding or reordering work.

Diffs and review prompts use the task's owned plus shared paths. Add `--all`
to `diff` only when inspecting the entire workspace; keep peer work outside
the task's review. The app visual gate follows that same scope. Codex and
Smith guests may remain in Starting with "waiting for <task>'s session" until
session discovery completes, or start with a warning after two minutes.
Use `status` or `status --json` to inspect that reason and any warnings.

The project's `max_workers` setting (default 6, minimum 1) limits active task
agents and reviewers. Paused agents, shells and manual sessions don't use slots.
A dispatch starts whenever a slot is free, even with reviews queued. When all
are full it waits as "Waiting for a slot", and a freed slot goes to a review
whose prep check is done before a waiting dispatch.
A refused launch names the slot holders: hibernate or stop one, or raise
`max_workers` in config or Settings → Monitor → Max running agents.
Use `{treadle} peek <task>` to read its current screen and
`{treadle} tell <task> "<answer>"` as the user or root lead to deliver a message.
Workers ask the lead in their own terminal and coordinate through commits.
Tell handles idle and
busy agents, waits for pasted text to settle, and verifies the receipt.
Use `tell <task> -` to read long or multi-line text from stdin. Add `--now`
to steer immediately or interrupt the current turn; otherwise a busy agent
receives the message at its next tool call when supported. A queued receipt
says plainly when it waits for the turn to end. `--timeout <seconds>` defaults
to 15, with up to two seconds of grace to submit an already-pasted draft.
The result is `delivered`, `steered`, `queued` or `held: <reason>` (exit 0),
`failed: <reason>` (exit 4, before typing), or `unverified: <reason>` (exit 5,
after paste or submission without a receipt). A held message is still in the
composer. A Codex startup hold sends automatically when startup and the current
turn finish; Esc cancels sending and keeps the draft. Tell and `tell --now`
recognize Treadle's earlier held draft without pasting a duplicate; other drafts
stay untouched. Peek before resending an unverified message. `tell --status <task>` and
`peek` show messages still waiting, their kind and known age; `peek --json`
includes `pending` entries. Use tell for wake nudges and review findings;
send remains the raw terminal/key command. Read changes with
`{treadle} diff <task> --stat` and `{treadle} diff <task>` for the full patch.

Needs you (WAITING) means the agent needs a reply or permission. It includes
a Claude or Codex turn that ends by asking something: the final paragraph of its
last message ends with "?" or makes a direct request such as "please confirm",
"should I", "do you want", "which do you prefer" or "let me know". The detail
shows the question's first line. For Codex, it also includes an unanswered async
question after its turn ends; `show`, `status` and `wait --idle` include the
question and options. A reply or new work clears it. A task with a lead also
tells the lead; without one, the need is the human's alone.
A Codex queued question can be answered right away with Reply or `{treadle} tell <task> "<answer>"`; in the terminal, Shift+Left opens it and Shift+Right returns without answering.
Peek first. Answer only within the human's existing instructions and authorization;
ask the human for a decision or permission outside that scope. Do not approve
an action just to clear the status. STUCK means a working agent has made no
detectable progress for the configured interval; it is a prompt to investigate,
not proof of failure. Peek, inspect its last step and check for a slow command
before sending focused help. Idle and compacting agents are not stuck.

Text sends refuse update, trust, approval and selection dialogs. Answer an
authorized dialog deliberately with `send <task> --key` (for example
`send <task> --key down --key enter`). Tell never bypasses a dialog.
`--force` overrides the text guard; use it only after reading the screen and
deciding that the text belongs in that dialog. Never send a blind Enter after
`wait --idle`: it may have returned a blocked state.

When all steps finish, inspect the diff and verification. If the review gate
is enabled, wait for a passed review of the current work-step count before calling
the task ready. A review requesting changes needs fixes and another review;
a running review or one that stopped without a verdict is not a pass. Report
the actual result and any remaining issues to the human.
For app screenshots and permission handling, read `{treadle} help agent review`.

`{treadle} hibernate <task>` saves the terminal and puts a resumable conversation
to sleep. `{treadle} wake <task>` resumes that same session without a new kickoff.
Paused sessions resume in place; closed sessions relaunch with their saved id.
Paused agents always wake, even when all worker slots are full.
Wake needs a known session, and settled tasks must be unsettled first.
Dispatching an exited agent also resumes its saved conversation by default;
`dispatch <task> --fresh` starts a new one. Known update exits automatically
resume that session at most once per ten minutes. The daemon never installs
agent updates by itself. `agents versions` shows installed/latest CLI versions;
only `agents update codex|claude` installs an update. It refuses busy agents,
including in other registered projects; `--hibernate` closes resumable agents
first so their next wake uses the new version. Updating needs the human's
authorization to change that globally installed CLI.

Read the recorded branch from status or task JSON; it may be `treadle/<name>`.
Use `{treadle} merge <task>` instead of merging by hand. Merge lands and settles
the workspace; add `--keep` to keep it after landing. Completion and
a passed review do not grant merge or settle authority. The user's opt-in
`merge.auto` setting is an exception: managers may leave merging to `land`
or merging and settlement to `land_and_settle`, without issuing merge commands.
`off` remains the default. A stopped automatic item needs an explicit Retry;
inspect its reason and check log before retrying.

When authorized to hand off merging, queue each task at dispatch with
`{treadle} merge <task> --when-ready` (or add `--keep`). It waits for done
steps and a passed review or review off. `{treadle} merge a b c` joins the same
one-at-a-time queue; `{treadle} merge --status` shows waiting items and predicted
conflicts. Remove a waiting item with `{treadle} merge --cancel <task>`.
A conflict steps aside while non-overlapping items continue. Items with
overlapping changed files wait behind it. Treadle merges
the base into branches itself before review and at queue turns, then asks the
worker only for real conflicts or failing checks. Do not tell workers to merge
just because main moved. An item stopped for a repair step (Fix checks, or
Resolve merge with the base) goes back to its place in the queue when that step
and its check pass, with no new merge command. If it still cannot land, Treadle
holds it and its overlapping items and notifies the manager, without another
agent round. The existing agent handles resolution; a fresh guest is only a
fallback when that session cannot resume. A live agent that does not respond
within the timeout is held for the manager. Resolutions never start reviewers,
including an initial review that was blocked by failed checks. Request any
missing review explicitly. While a repair is open, `{treadle} merge <task>`
prints `waiting for the repair step` and exits 0; it exits non-zero only when
the merge ends held or failed. A held item needs a person: an explicit merge
command after intervention releases it and puts it first.

Two error states stop merges until someone acts. `Main is failing checks`
means a landing check also failed the same way on the base branch's own
commit: both name a shared failing test, or, when neither names tests, the
same first error line. The item leaves the queue, the manager is told once,
the user gets a need, and main moving does not resume it. Once main passes,
re-queue it with `{treadle} merge <task>` or its Retry; that reruns the main
check instead of reusing the cached failure. Main's check runs in a checkout
prepared like a new task worktree (`.worktreeinclude`, then `worktree_setup`).
When main fails differently, or that preparation fails, the item keeps its own
check failure and the user gets a need naming the command, main's first error
line and the item's failing tests.
`Merge queue stopped` means the queue failed the same way on three passes in a
row: every queued item shows it, `{treadle} merge --status` adds the error's
first line, the manager is told once, and the server log holds the full error.
A waiting `{treadle} merge <task>` prints it once and keeps waiting. It clears
on the next pass that succeeds. Fix the cause, then Retry or wait.

Workers use `{treadle} check --focused` while working; it is never a landing proof.
They commit, run the full `{treadle} check` once before their last step, then finish it.
`check --list` prints the path-scoped commands; `check --all` runs every entry.
The daemon records tree and command results, reuses proven trees at merge and
before review, and gives the reviewer those results. A review starts once the
steps are done, a slot is free and Treadle has merged the base; the review-prep
check may still be running. Treadle sends the reviewer the check result, and
visual checks wait for it. A pass before then shows as "passed, waiting for
checks" and applies when the check passes on the reviewed tree. A failed check
ends the review without a verdict; the worker gets Fix checks, and a new review
starts after it. Requested changes reach the worker at once. Merge repair
steps use `{treadle} step add "<repair>" --task <task> --kind merge`;
completing one runs checks and preserves the existing work review without
starting another.

### Terminals

Side work belonging to your task happens in your own workspace, including
trying a tool, running a server and reproducing a bug. Open a shell there:
`{treadle} shell new $TREADLE_TASK --title <what>`. Drive the returned shell id
with `send` and `peek`, then close the tab with `{treadle} shell close <id>`.
Only unrelated work gets a new workspace, and only when the brief asks for one.
Local commands discover the private daemon socket through `--socket`, then
`TREADLE_SOCKET`, then the project marker. Keep the inherited `TREADLE_SOCKET`;
workers do not need a TCP port. `snap` uses native capture directly and may be
blocked by sandbox permissions; use `cua screenshot` for launched fixtures.

`workspace new` refuses while `TREADLE_TASK` is set; use `--separate` only for
that explicitly requested separate workspace.

Use `{treadle} terminals --json` to find agent and shell targets; add
`--workspace t2` to limit the list. A task id such as `t2` or `root` selects
its agent. A shell id such as `t2.1` or `root.1` selects a shell tab. Open one
with `{treadle} shell new t2 [--title <title>]` and close it with
`{treadle} shell close <id>`.

Read a terminal with `{treadle} peek <target> --scrollback 200`; add `--json`
for cursor, size, live status and paste mode. Type with
`{treadle} tell <task> "text"` as the user or root lead for an agent message. Raw terminal input uses
`{treadle} send <target> "text"`; it does not verify message delivery. Workers
can target their own task or shell tabs; another task is refused.
Use `--no-enter` to leave raw text unsubmitted,
or repeat `--key` for special keys, for example `--key esc --key ctrl-c`.
Key names are `enter`, `esc`, `tab`, `backspace`, `up`, `down`, `left`, `right`,
`home`, `end`, `pageup`, `pagedown`, and `ctrl-a` through `ctrl-z`.
Arrows and `tab` also accept `shift-`, `alt-` and `ctrl-` prefixes, such as
`--key shift-left` for Codex's “⇧← to answer” prompt and `--key shift-tab`.
Modified arrows use xterm sequences; `shift-tab` uses back-tab, `alt-tab` uses
Escape + Tab, and `ctrl-tab` uses CSI-u (`ESC [ 9 ; 5 u`).
Any key suppresses implicit Enter. Multi-line text needs `--paste`, which
uses bracketed paste only when the application enabled it. Sending input
wakes a hibernated agent.

Wait with `{treadle} wait <target> --text <regex>`, `--gone <regex>` or
`--idle` or `--ready`; add `--timeout <seconds>` (default 120) and `--print`
to read the resulting screen. `--idle` returns `idle` (exit 0) or
`blocked: <kind>` (exit 3). `--ready` waits past blocking dialogs. Add `--json`
for `{{state,kind,target,needs}}`; kinds are update, trust, approval, selection or prompt.
An unanswered question uses kind `prompt` and `needs: {{kind:"reply",prompt}}`.
Shell idle/ready uses `--quiet <milliseconds>` (default 1000). Other exit codes
are 1 for timeout, 2 for an exited or missing target, and 3 for daemon or request
errors, including a bad regex or a missing condition. Help and version exit 0.
Output-quiet idle can fire during a long silent step, so for a
command that must finish, end it with a marker and wait for that.

```sh
id=$({treadle} shell new t2) && {treadle} send "$id" 'cargo test 2>&1 | tail -3; echo "done $?"' && {treadle} wait "$id" --text '(?m)^done [0-9]+$' --timeout 900 --print
```
"#,
        setup = setup(exe),
    )
}

pub fn computer_use(exe: &Path) -> String {
    let treadle = command(exe);
    format!(
        r#"## Computer use

All operations go over localhost HTTP to Treadle's daemon, outside the agent
sandbox. Click, type, key, scroll and drag input is allowed only to windows of
processes started by this task's cua launch. Other tasks' launches, independently
opened apps and exited launches are refused with code input_not_task_launched.
Screenshots and AX reads can still target other windows. This is a fixed rule;
there is no Settings control. Screen Recording and Accessibility belong to Treadle.app. Only the user requests them through
Settings > Permissions > Set up…. Missing grants fail with the grant name.

    {treadle} cua apps
    {treadle} cua launch /absolute/path/to/app --build "<build command>" --env K=V -- --app-argument
    {treadle} cua screenshot --pid <pid>
    {treadle} cua screenshot --window <window-id>
    {treadle} cua ax --pid <pid>
    {treadle} cua click --element <snapshot>:<index> --window <window-id> --mode background
    {treadle} cua click 120 80 --window <window-id> --mode background
    {treadle} cua key 'cmd+,'
    {treadle} cua type 'text to enter' --element <snapshot>:<index> --mode background
    {treadle} cua scroll 120 80 0 -300
    {treadle} cua drag 120 80 300 200
    {treadle} cua wait --pid <pid> --text 'Settings' --timeout 30
    {treadle} cua close <pid>
    {treadle} cua close --all

Launch prints its pid. Close what you launch: close every launched app after
capturing and inspecting it, before starting another fixture or reporting done.
Close accepts a pid or --all and closes only apps launched by the calling task.
It sends SIGTERM, waits up to 3 seconds, then SIGKILL if needed, and reaps.
The daemon also closes launched apps on step done, a review verdict, more than
10 minutes idle, and hibernation. Stopping or settling a task kills its apps.
Paths are relative to the task's worktree. --env repeats; arguments follow --.
Screenshot prints a PNG path under the task's .treadle/cua/ and selects the
window for subsequent input. --window and --pid are mutually exclusive.
Input and ax accept those selectors, or use the selected window. Pid chooses
that process's largest on-screen window; use a window id for Settings.
Prefer ax, then --element <snapshot>:<index> using the snapshot id returned by
ax for this task and window. AX indexes are zero-based. Bare indexes use the
latest snapshot for compatibility. Re-reading ax replaces that snapshot.
Before acting, the daemon checks the saved element's window, role and label;
a stale identity fails before delivery. Errors include code and retry: safe
means nothing was sent; unsafe means delivery may have occurred, so inspect
the resulting state before retrying.
AX output is compact JSON; empty fields and focused:false are omitted. Frames
are opt-in with --frames. Use --actionable for controls and their ancestors;
indexes remain those of the full tree.
Click accepts either x y or --element, never both. Type with --element replaces
the field's value; without it, text goes to the target's focused field.
Coordinates are logical points from the window's top left, matching the PNG's
nominal resolution. AX frames use the same origin. Screenshots and AX never
take focus, including for covered windows.

Input accepts --mode auto|background|foreground, default auto. Auto tries an
AX action, public per-process events, then runtime-loaded authenticated
SkyLight events. Only failed delivery permits the foreground fallback,
which briefly activates the target and restores the previous app and pointer,
including on errors. Use background for the strict no-focus-steal contract:
it never raises or activates a window and never uses the session event tap.
Foreground explicitly chooses the restoring fallback.

Quit and session shortcuts (cmd+q, cmd+shift+q, cmd+opt+esc, including
modifier aliases) are refused with code shortcut_requires_force unless the key
command includes --force (MCP: force:true). Force never bypasses task ownership.
Use cua close for normal fixture cleanup.

Read rung, verified, verification, attempts and changes in every input receipt.
changes.ax lists added/removed nodes and before/after values for changed nodes;
changes.windows lists windows of the same pid that opened or closed. Native
element identity matches nodes across reordering. These are observations, not
fresh element refs: run ax before addressing a new node. Diffs omit geometry,
clip text at 160 characters, and share a 32-item/8 KiB detail budget. Read
available and truncated in each section; unavailable readback is not proof
that nothing changed. Preflight errors report unavailable changes. Rungs
are ax, process, authenticated and foreground. Readback checks the AX value,
AX tree/focus change or a window screenshot difference. An accepted post alone
is unverified. Unverified input prints its receipt and exits unsuccessfully;
MCP sets isError. Inspect the resulting state before retrying: a missed
verification can still have delivered an action. Auto stops after an accepted
delivery, even when readback cannot verify it.
Shortcuts and short ASCII text use a US key mapping; other text uses Unicode
events. Typing leaves the clipboard untouched.
Wait polls AX for 1–120 seconds, default 30. Every action reports its errors.

Profiles with computer_use: true attach these same eleven tools through
`treadle mcp` to Claude and Codex. It is off by default; the CLI always works.
MCP screenshot returns image/png content as well as the path/window metadata.
The app shows the controlling task and app during input, plus a click-through,
colour-coded agent cursor with its task id. It glides for about 150 ms, pulses
on click and fades out five seconds after input. It never moves the real
pointer. Headless daemons show no overlay. A missing-grant
failure shows permission setup once per app session. Reopen Treadle applies
Screen Recording without stopping project daemons or agents.
"#
    )
}
