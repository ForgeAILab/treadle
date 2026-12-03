---
id: core-review
type: submodule-design
title: Review
parent: module-core
status: draft
---

## Responsibility

Own review eligibility, scheduling, briefs, acceptance rulings, human verdicts,
retained evidence, reviewer release and bounded delivery of findings to workers.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `src/daemon/review/`: review handlers, scheduling, release, fixes and tests.
- `src/review.rs`: review records, policy, acceptance validation and prompts.

## Interfaces

Board supplies tasks, steps, events and scoped diffs. Merge queue and checks
prepares review trees. Computer use supplies visual capture; Agents and sessions
launches/releases reviewers and sends findings through its guarded sender.
App and CLI submit verdicts through HTTP API.

## Invariants

- Review-enabled tasks require a verdict for the current step count. Accept
  only the current reviewer's first verdict; reviewers are not reviewed.
  A pass requires one passing typed ruling for every stored acceptance item.
- A step naming a cross-module path grants scope only when its recorded origin
  is the task spec, root lead or user, or the workspace owner adding it to a
  guest task. Worker-added steps never grant scope, including in approved or
  transferred plans; Treadle-added steps and legacy steps without an origin do
  not grant scope. Permission text names the step and its origin. Each outside
  file still needs an exact numbered finding; reject a pass for an unauthorized
  non-mechanical edit. Root or workspace-owner tells remain valid allowances.
- Rounds pin the branch head when they start (human rounds when given);
  unpinned rounds keep the step rule. Commit-time `Treadle-Task:` trailers
  durably attribute shared-workspace commits. Only a task's own commits stale
  its pass or notify its running reviewer; an unattributed commit belongs only
  to the workspace owner. Treadle's own plain base integration remains exempt.
  Single-task workspaces retain their stable-diff comparison.
- A follow-up freezes only the task's commits from its passed pin to the new
  head. Its brief names the passed SHA; earlier work retains that pass. A later
  peer's first round starts at its recorded dispatch base. The frozen commit
  patch and paths govern the brief, evidence gates, module boundaries and
  acceptance rulings, excluding other peers even on overlapping paths. Retain
  these ranges across retries and daemon restart.
- Once a shared-workspace peer's passed pin is an ancestor of its base branch,
  persist it as landed and never schedule another automatic round, whether
  landed through the queue or merged by hand.
- Retain completed rounds and evidence across settlement; settling a running
  review records its interruption without replacing a completed verdict.
- A reviewer that fails to start or restore ends its round without a verdict; automatic review retries with a fresh reviewer, and manual requests replace stopped or missing reviewers while live and starting reviewers remain protected.
- Send current changes findings once to the target's own worker. Defer while
  busy, compacting or blocked; wake its saved session if hibernated. Errors
  without a verdict send nothing. Retain the delivery receipt across restart.
- Automatic fixes default on with two rounds, accept 0–5, and stop at the cap.
  Human-added/reopened work and unsettle reset the budget; repair steps do not.
- Optional `review.instructions` in global and project configuration are trimmed,
  limited to 4,000 characters per layer, and appended in that order after all
  built-in review, re-review and fix-round brief sections. Blank text adds nothing;
  evidence, finding format and module-boundary validation still apply.
- A current pass may hibernate the task's own idle automatic worker according
  to configuration. Busy workers defer; added/reopened steps invalidate the
  pass. Manual sessions, shells, Default and reviewers use their own lifecycle.
