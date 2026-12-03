# I2 feature entry points

I4 can place `NeedsView` and `MergeView` in the primary tabs. Each accepts a
`DecisionSession`, the selected Mac name and an explicit sample-data flag.
Needs also accepts the project-qualified terminal navigation callback and the
shared `ForegroundAlerts` instance. Create a session with the existing
`SnapshotStore`, shared `ActionCoordinator` and authenticated `RemoteClient`.
Both tabs observe that store; neither creates a second status subscription.
Needs selects all projects when entered. Keep feature sessions scoped to the
selected Mac and recreate them when that selection changes.

`NeedDetailView`, `ApprovalDetailView` and `MergeDetailView` are additional
navigation/test entries. Plan loads the bounded `/api/tasks/:id/plan` snapshot
and its `task.remote_context`; review loads task detail, report and evidence. Merge loads
the preview and its context. Cancel uses only the inspected queue context, so
an unavailable preview cannot prevent cancellation. Privileged writes require
the store's verified connected state. The coordinator blocks simultaneous
writes; every deliberate authorization creates a fresh request ID.

Refresh reloads context and requires another deliberate decision. Result
lookup only GETs the retained request ID. The screen displays all six tell
states. Need drafts are keyed by project and need ID, so a new prompt does not
inherit an old answer. Only verified delivered/steered responses clear them.
Plan/review notes are retained in the shared draft vault on failures.

## Remote plan documents (t300)

Remote v1 now allows a read-only, project-qualified `GET /api/tasks/:id/plan`.
It returns `{task, documents}`; the task carries the context for the documents
actually read. The model makes this single read for plans and uses that
context for both decisions. It never combines a separate detail context with
document bodies. Snapshot events still supply canonical status and invalidate
an inspected revision; refresh never submits a decision.

Each body is limited to 256 KiB of UTF-8, with 1 MiB across successful bodies.
Missing/unreadable documents, a per-document overflow and a total overflow
return an empty body with an explicit error. Both decisions remain disabled
while loading, after a failed read, when a document is unavailable, or after
a context change. Draft feedback survives those states. The daemon checks the
revision again under the lifecycle lock and refuses stale decisions.

`PlanDocumentSection` renders one document at a time. A native menu picker
keeps long filenames usable at accessibility sizes; labels contain only the
basename, with numbered suffixes for collisions. `PlanMarkdownView` uses
Foundation's Markdown parser, preserving block headings, lists, code, quotes
and inline emphasis/links. Native selectable text uses Dynamic Type; code uses
monospaced body text and a system background. Proposed steps remain below the
document and plan notes. Loading, Retry, missing and oversized states occupy
the document section. No remote file browser or new write endpoint is added.

The wire examples are shared under `docs/mobile/plans/` and mirrored in
`ios/Fixtures/mobile/plans/`. `PlanDocumentTests` exercises the snapshot,
selection, Markdown parsing, unavailable/loading/error states and draft guards.
Existing decision tests still cover delivery verification, fresh request IDs,
pending writes, stale results and retained drafts. Core, shared primitives,
project configuration and app navigation remain owned by I0/I4.

## Remaining evidence limit

Image evidence likewise has a local path rather than a permitted remote image
download. I2 shows its identity/label and states that the image is on the Mac;
terminal evidence's plain text is readable on the phone. Comments can reference
the exact listed step or evidence ID without fetching local paths.

## Design reasons

Native Form/List sections keep questions, evidence and decisions readable at
Dynamic Type sizes. Flat full-width rows follow `ios/DESIGN.md`; system type,
surfaces and label colors adapt to both appearances. Blue marks actions;
destructive roles mark denial/change/cancel decisions. The merge glyph with
an Auto capsule matches the established Mac control. Native navigation,
pressed states and confirmation dialogs provide the only motion.

## Original I2 verification

The four focused feature suites contain 24 tests. Their passing runs and the
20 inspected light/dark accessibility-size simulator captures are documented
in [the approvals evidence](approvals-evidence/README.md). The final configured gate is
`'/Applications/Treadle.app/Contents/MacOS/treadle' check`, selecting the frozen
`bash ios/scripts/check.sh`. Its observed result is recorded on the Treadle
board against this committed tree, including the full shared simulator suite.

Handoff notes and captures live outside the synchronized source groups. Xcode
copies Markdown and images under `Treadle/` and `Tests/` into flat bundle
resource paths, where repeated filenames collide when feature branches merge.

## t300 verification

The final focused simulator run passed 27 tests: five approval action tests,
13 decision-flow tests, eight plan-document tests and one screen-state test.
The Rust fixture compatibility test also decodes both plan examples as full
`TaskView` payloads. All 34 shared fixture byte counts and SHA-256 hashes match,
and `docs/mobile` matches `ios/Fixtures/mobile` exactly.

The screen-state test hosted the actual plan view on a task-owned iPhone 16 Pro
with iOS 18.6, at Dynamic Type `accessibility3`, in both appearances. All 14
captures were taken with `simctl io screenshot` under `/private/tmp`, inspected,
then copied into the test evidence directory. Content is explicitly Sample data.
The XCTest result bundle retains matching image attachments. The capture
watcher follows Xcode's replacement data container and acknowledges each frame
before the test changes screens.

| View | Light | Dark |
| --- | --- | --- |
| Proposal Markdown and filename menu | [Light](../Tests/Approvals/PlanCaptures/t300-proposal-light-large.png) | [Dark](../Tests/Approvals/PlanCaptures/t300-proposal-dark-large.png) |
| Second document and ordered list | [Light](../Tests/Approvals/PlanCaptures/t300-validation-light-large.png) | [Dark](../Tests/Approvals/PlanCaptures/t300-validation-dark-large.png) |
| Steps and guarded decisions below documents | [Light](../Tests/Approvals/PlanCaptures/t300-steps-light-large.png) | [Dark](../Tests/Approvals/PlanCaptures/t300-steps-dark-large.png) |
| Oversized document and Retry | [Light](../Tests/Approvals/PlanCaptures/t300-oversized-light-large.png) | [Dark](../Tests/Approvals/PlanCaptures/t300-oversized-dark-large.png) |
| Missing document and Retry | [Light](../Tests/Approvals/PlanCaptures/t300-missing-light-large.png) | [Dark](../Tests/Approvals/PlanCaptures/t300-missing-dark-large.png) |
| Read error in document section | [Light](../Tests/Approvals/PlanCaptures/t300-read-error-light-large.png) | [Dark](../Tests/Approvals/PlanCaptures/t300-read-error-dark-large.png) |
| Loading in document section | [Light](../Tests/Approvals/PlanCaptures/t300-loading-light-large.png) | [Dark](../Tests/Approvals/PlanCaptures/t300-loading-dark-large.png) |

The first visual pass caught a filename crowded by the picker's redundant
visible label. The final picker hides that label, keeps the native accessibility
label, and uses the full row for the basename. Text remains scalable. Partial
rows at scroll boundaries are intentional; the last actions scroll fully clear
of the home indicator.

Interaction evidence: selection binding switches to `validation.md` and survives
reload; Retry reloads without posting; Approve and Send back post the inspected
revision; stale replies retain feedback and require refresh without replay;
loading, read errors and document errors prevent a POST. These are controller
and hosted-view tests, not a physical-device tap or VoiceOver audit.

Delivery gate for this change:

| Gate | Result and evidence |
| --- | --- |
| Honest content and copy (R-02, R-17, R-18, R-23, R-36, R-38) | PASS: new copy has no em dashes or claims; screenshots say Sample data and use shared synthetic fixtures. |
| Mobile, appearance and states (R-03, R-25, R-27, R-34, R-35) | PASS: all 14 light/dark accessibility-size captures inspected; native semantic colors, wrapping prose, loading and error states; 27 simulator tests passed. |
| Controls and navigation (R-24, R-26, R-32) | PASS by code inspection and controller tests: native menu, buttons and text input retain system focus/navigation; no new navigation destination; guarded actions and Retry are exercised as described above. |
| Purpose gates (R-01, R-04, R-06 through R-14, R-19, R-22) | PASS: no custom decoration; error symbol identifies a document failure; system fonts scale; code alone uses monospace and a secondary background. |
| Identity and consistency (R-05, R-11, R-15, R-16, R-20, R-21, R-29 through R-31, R-37) | PASS: follows ios/DESIGN.md's flat native rows, semantic system palette and exact decision verbs. The document is the focal point; whitespace separates it from authorization. |
| Implementation and completeness (R-28, R-33, C-1 through C-5) | PASS: source edits use native components and Foundation parsing; no FAQ or added assets; required states and both decisions have test coverage. |
| Liveliness | PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 from ios/DESIGN.md; native transitions/loading only, blue for actions, repeated full-width rows. |

The committed-tree `treadle check` result is recorded by step 3 on the board.
