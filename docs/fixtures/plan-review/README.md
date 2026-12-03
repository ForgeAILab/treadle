# Plan page fixture (t343)

Captured and inspected from the rebuilt release app in one isolated `--fixture`
project. The peer uses a shell stub that simulates a working Codex session;
no model is called. The stub and fixture app were stopped after verification.

| Capture | Verified content |
|---|---|
| [Pending with shared files](t343-pending-shared.png) | Plan tab/checklist mark, documents, steps, owns/shares, Codex runner and existing peer branch as default lead |
| [Pending without shared files](t343-pending-unshared.png) | Settling the peer removes Shared files; pending plan, scope, runner and actions remain |
| [Project approval off](t343-project-approval-off.png) | Header switch off while the existing pending plan still offers Approve |
| [Runner picker](t343-runner-picker.png) | Enabled profiles; another profile was selected and Codex restored |
| [Workspaces setting](t343-workspaces-setting.png) | Same confirmed project value, coding-plan label and `shared: Never` override |
| [Creation form](t343-new-workspace-approval.png) | Project default / Always / Never choices |
| [Send-back validation](t343-send-back-validation.png) | Empty note rejected inline; Cancel retains the proposal |
| [Approved tab closed](t343-approved-tab-closed.png) | Approval removes the Plan tab |

The lead picker was changed to the proposed branch and back to the peer using
keyboard navigation. Long-document scrolling reached the lead control above
the fixed action bar. Turning Workspaces approval back on updated the open Plan
header while the proposal stayed pending. The peer was restored and approval
used the proposed Codex profile and peer lead.

[Verification data](t343-verification.json) records the approved state, queued
first-step input, saved ownership and peer guard comparison. The fixture
proposal has no worker terminal: verification checks the queued
`Plan approved. Start step 1.` message rather than executing product work.
Native/daemon tests cover successful send-back and alternate-runner transfer.

## Reproduce

Build the CLI and release app from the same tree, then launch:

```sh
mkdir -p /private/tmp/t343-plan-fixture
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/release/treadle-app" \
  --env "TREADLE_BIN=$PWD/docs/fixtures/plan-review/seed-plan.py" \
  --env T343_SHARED=1 -- \
  --fixture /private/tmp/t343-plan-fixture --screen specs --select request --projects 1
```

The seed starts in Planning. Against its isolated daemon, dispatch `workspace`
with `{"profile":"codex"}`, then submit `request` through `/plan/ready` with
`{"documents":["docs/research/login-plan.md","docs/research/login-checks.md"]}`.
Its `.treadle/daemon.json` supplies the socket and project ID. Click the pending
workspace mark. Settle the peer with `{"settled":true,"force":true}` and reopen
Plan for the no-overlap capture. Close the returned PID with `treadle cua close`.

## UI gate

- Hard gate PASS: controls, keyboard picker selection and note validation
  exercised; both pending states inspected. Used TEXT/MUTED surface pairs
  measured 7.66:1–14.48:1 contrast.
- Purpose PASS: checklist identifies a plan page; existing native controls and
  tokens provide the decisions without new decoration or visual assets.
- Liveliness PASS: document is the focal point, spacing separates scope and
  decisions, and semantic ink retains ENERGY 1 / RHYTHM 1 / MOTION 1.
- Craft PASS for task surfaces: eight inspected captures, accessibility-active
  Plan render tests (3 passed), picker tests (19 passed), Plan tests (15 passed)
  and persisted-state/guard checks.

The [baseline debug accessibility finding](debug-ax.md) is recorded separately.
The Plan mark collision is fixed and active-accessibility tests pass. Remaining
non-Plan baseline rows motivated the lead-authorized release captures.
Diagnostic dependency edits remain outside the repo. Earlier `pending.png` and
send-back images in this directory describe the previous Plan-review UI.
