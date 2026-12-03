---
id: module-ios
type: module
title: iPhone
parent: architecture
status: active
---

# iPhone

Native SwiftUI companion for iPhone and iPad, iOS 18 and later. The app
target's device family is iPhone and iPad (`TARGETED_DEVICE_FAMILY = "1,2"`),
with all four orientations on iPad, as multitasking requires; iPhone
orientations are unchanged. Uses the frozen
[Remote v1 contract](../docs/contract.md#remote-v1) and
[approved Lean v1 plan](../docs/research/mobile-app.md). The Mac daemon remains
the authority for status, needs, approvals, merge and terminal control.

Owns `ios/**` exclusively: app composition, Core, shared views, feature views,
unit/UI tests, fixture copies, Xcode project, documentation and scripts. Changes
to targets, dependencies and signing defaults go through the foundation owner.
The checked-in project has synchronized source groups and one shared Treadle
scheme containing app-hosted unit tests and UI tests. Core stays in the app
module while it uses iOS services directly. There are no external packages in
I0; the committed empty `Package.resolved` records that baseline. I3 adds and
pins its terminal dependency after its compatibility spike.

## Connection and identity

Pair only against the scanned HTTPS DNS origin, with normal certificate trust,
no redirects and no cleartext fallback. Display origin before submitting the
QR, then machine name, exact six-digit code and disclosed scope. The user
compares the code and explicitly approves on the Mac; the phone cannot approve
it. QR and pickup secrets stay in memory. Confirm identity with authenticated
session before saving a picked-up credential. Changed machine/origin is an
error requiring new pairing. Bearers go only in Authorization headers on both
HTTP and WebSocket upgrades, never URLs or subprotocols.

Keychain items use machine/device keys, synchronization off and
WhenUnlockedThisDeviceOnly accessibility. Forget Mac closes subscriptions,
clears state and local drafts, including terminal messages and their images,
and deletes its credential. It does not promise
server-side revocation; the Mac device list provides that separate operation.
No account, token, team, device ID or private endpoint is checked into source.

## State and actions

Every task, need and terminal key includes project identity. Preserve the full
canonical workspace status and source task, exact options and opaque revisions.
Never infer status from progress or terminal text. A verified snapshot is the
baseline; loading and cached/disconnected data must be visibly distinct.

The reducer applies whole-record replacements and cascading removals atomically.
Ignore duplicate/older same-epoch changes; gaps, changed epoch/scope and
snapshot_required replace state from a fresh snapshot. Ready/heartbeat metadata
never skips unapplied changes. Refresh on foreground and scope change. Close
sockets on background, Forget and revocation. Retry connection failures with
jittered exponential delay up to 30 seconds and a 60-second receive deadline;
401 and socket 4001 stop retries. A network-path change resets the backoff.

Each deliberate authorization gets a fresh UUID. Encode only the required
expected fields, including nulls. A pending result is pending; queued means
queued, never delivered or merged. Preserve drafts on failures, held/unverified
delivery and unknown outcomes. A lost result can be looked up by request ID;
never automatically POST again. Refresh after stale/unknown/lost results before
another deliberate authorization. The daemon's in-memory cache is not a durable
exactly-once guarantee.

`RemoteTask.chat_title` is an optional, additive Remote v1 field: the agent's
own terminal title, sanitized and capped at 80 characters by the Mac, as on
`/api/state`. It is a label only, never a command, path or identity. A missing
field means no title or an older Mac; the app treats both alike and shows
none. `RemoteTerminal` doesn't carry it.

Image upload is a controlled terminal action.
`POST /api/remote/v1/terminals/:target/attachments`, project-qualified with
the device bearer, carries one image as raw bytes with `Content-Type: image/png`
or `image/jpeg`, and answers 200 `{"path": "<absolute path>"}`. As with
terminal input, only the device holding control of `:target`, its selected
terminal, may upload; otherwise 409 `control_required`, and an exited target
is 410 `terminal_gone`. A body over 10 MiB (10,485,760 bytes) is 413
`attachment_too_large`, an empty body 400 `invalid_request`, and a type or
magic bytes other than PNG or JPEG 415 `unsupported_media_type`. The Mac
names the file itself and saves it under the owning workspace directory's
`.treadle/attachments/`, which is never committed; it never converts. The
phone converts HEIC and other formats to JPEG first, attaches at most 4 images
to a message, and sends uploads as their own request, outside the 64 KiB
action body cap. Send takes control, uploads the images in order, then sends
their paths in one message. A failure sends nothing more and keeps the draft;
a retry uploads every image again.

## Screens and shared components

I0 supplies connection/pairing, fixture loading, canonical status/row/control
primitives and a test harness. I1 owns the workspace list and detail, I2 owns
Needs you, approvals and Merge; I3 owns the visible terminal. The primary
destinations are the Workspaces and Merge tabs. Needs you sits behind the Inbox
button on Workspaces, and its count covers every project. Workspaces is one
list of every unsettled workspace from every project, in activity order, with
the rows whose mark shows attention in a Needs you section on top. Each row
shows its agent's chat title after the name. Search finds terminals as well
as workspaces. A row tap opens the workspace's agent terminal, a full-screen
destination on iPhone; a workspace without a terminal opens its status page.
A terminal search result opens that terminal. Workspace details live in the
terminal menu. The terminal also opens from workspace status pages and from
notifications. Its key row has ⇧Tab, ^C and an arrow pad, and an agent
terminal's message box can carry photos. On iPad in regular width, the list
sits in a 380 pt left column and the selection opens in the right column;
compact width uses the iPhone navigation. DESIGN.md §5 and §6 give the
details.
Follow [DESIGN.md](DESIGN.md), whole-row tap areas and independent trailing
controls. Do not add decorative assets or simulated product success states.

Row times come from the snapshot's optional `RemoteTask.last_progress_at`, an
additive Remote v1 field: Unix ms rounded down to the minute by the Mac, or
null when the task never made progress. A workspace's time is the newest among
the workspace and its agents. A missing field means an older Mac and shows no
time; the app never requires it.

Terminal control stays with one owner. Send or a key takes control first when
the phone lacks it, then sends; a Send counts as typing. Tapping the terminal
doesn't take control. Hiding the input area gives control back to the Mac at
once; showing it doesn't take control. Mac typing and 60 s idle still
return control to the Mac, and the input area stays as the user left it.
An agent terminal gets a multi-line message at once. A shell asks "Paste
multiple lines?" before a message of more than one line. Bytes go only through
the existing guarded terminal input paths, and images only through the
attachments route. Dictation runs on the device only,
with on-device speech recognition; audio never leaves the phone. It fills the
message box and never sends by itself.

## Foreground alerts

Accept the transport-independent AttentionEvent/navigation envelope. The first
snapshot establishes a silent baseline. Deduplicate semantic identities and
suppress the task currently being answered. Local notifications are optional,
with observed permission, and only while the app is foregrounded. A tap is a
refresh/navigation hint, never approval authority. No APNs, background modes,
BGAppRefresh, relay registration or paid capability.

## Verification and personal installation

`scripts/check.sh` owns a temporary iPhone simulator chosen from an available
iOS 18+ runtime and runs the shared scheme once. Missing simulator access is
failure. iPad layouts are captured separately on an iPad simulator for review.
It names that device `Treadle-check-<pid>-<uuid>` and, before creating it,
deletes each `Treadle-check-*` device a killed check left behind (its PID no
longer runs `check.sh`, or for a legacy `Treadle-check-<uuid>`, no other check
runs), warning instead of failing when a removal fails and never touching other
devices.
Retain xcresult, DerivedData and copied simulator screenshots in ignored
`.build/`. CoreSimulator captures into `/private/tmp` before copying evidence
onto this worktree volume. Test shared `docs/mobile/` fixtures, project-qualified
identity, gap replacement, auth, pairing/Keychain and action outcomes.
A Treadle check whose changed files include `app/DESIGN.md` and nothing under
`ios/` or `docs/mobile/` skips the simulator and exits 0 when the status-marks
block, marker lines included, is identical at `TREADLE_CHECK_BASE` and in the
tree; missing check variables, an unreadable base or a missing marker run the
full suite.

Personal installation uses automatic signing with a free Apple ID Personal
Team, without push entitlements. Team and bundle overrides are local. Read app
paths from build settings and install only after successful signing/build.
Profiles expire after seven days; reinstall deliberately with the same script.
Real phone signing, camera and reinstall credential behavior require a physical
device pass. No system-wide tools or weekly jobs are installed.
