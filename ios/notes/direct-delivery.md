# Direct Tailscale delivery

## App icon

Rendered from `app/assets/icon/treadle.svg` (SHA-256
`96a73e82b4998b28cbddfbe4f773941e2e89efa18d0a309cd01e74af8eb389f0`).
The woven glyph, its coordinates and thread gradients are unchanged. The
desktop background and rim rectangles are replaced by a square background
covering the full 1024 canvas, without the desktop shadow or rounded mask.
The default background retains the source gradient; the dark variant starts
at the source's #1b1e24 crossing color and ends at #131519. Both PNGs are RGB,
1024 by 1024, with opaque corner pixels and no alpha channel. Keeping the
source glyph in the central 500 by 500 area protects it from the iOS mask.
Debug and Release select `AppIcon`.

`xcodebuild build` passed on the task-owned iPhone 16 Pro / iOS 18.6 Simulator.
`FoundationUITests/testAppIconOnHomeScreen` passed after installing on the fully
booted Simulator. The first install overlapped initial Simulator migration;
it was repeated after migration finished. The test launches Treadle, presses
Home and finds the installed icon. Captured with simctl under `/private/tmp`,
then copied here and visually inspected:

- [Light system appearance](direct-evidence/icon-home-light.png)
- [Dark system appearance](direct-evidence/icon-home-dark.png)

The home-screen icon has the woven mark, dark edge-to-edge background, normal
system mask and readable Treadle label. System appearance was switched; the
Home Screen icon customization setting was left at its default. Both source
variants were also inspected at full resolution. The user later confirmed the
physical-phone icon on the combined one-scan/ATS build; see the final phone
checks below.

Visual gate for this icon change: identity/purpose PASS (existing Mac glyph
and palette); assets PASS (requested source, opaque square PNGs); runtime PASS
(successful build and home-screen test); evidence PASS (inspected captures).
The existing app direction remains ENERGY 1 / RHYTHM 1 / MOTION 1.

## Setup wording

App help and scanner text now lead through Tailscale on both devices, Remote
access in Mac Settings, QR scan, code comparison and Pair on the Mac. The QR
review explains the pinned identity. README setup/reinstall, connection and
installation notes, the research header/I4 record and the contract's delivery
record now describe the implemented direct transport. Historical I4 route
checks and signing failures remain explicitly historical.

`FoundationUITests/testLaunch` passed with the updated app. A literal scan of
App, README and notes found no obsolete DNS-origin, old transport setup or
future-transport wording. Core already supplies the exact pin-mismatch message
`Mac identity changed. Pair again.`; no Core change was needed. The t317 peer
contract additions were read; this task changes only the Remote introduction
and delivery record, outside those attention/seen fields.

[Pairing help at Accessibility Large](direct-evidence/pairing-help-large.png)
was captured under `/private/tmp`, copied in and inspected: all help wraps
within the native form, and Pair a Mac remains visible. Copy gate PASS:
concrete setup actions, existing pin-error text, and no new capability claims.

## Disposable direct connection

Built the server from this worktree with
`cargo build --bin treadle --target-dir ios/.build/daemon-target`. It passed.
Binary SHA-256:
`20de35a31816731ecf0a4bf72a441f80825faf8fc952f1e770ab5029d056dfdc`.
The candidate harness is `ios/UITests/direct-tailscale-smoke.py`; it creates
its own `/private/tmp` home/project and uses only that daemon's local socket.

The Mac's read-only Tailscale status was Running. The disposable daemon bound
the discovered IPv4 on a kernel-selected port other than 57420, reported
`listening_not_verified`, and correctly refused QR creation before verification.
Completing its local TLS self-probe returned HTTP 502 `probe_failed`.

A separate diagnostic against a new disposable daemon timed out during an
independent TLS handshake before any certificate or application bytes. A plain
disposable TCP listener bound to the same tailnet IPv4 also timed out in accept,
although the client connect completed. The user identified the cause as the
macOS Application Firewall: it allows the installed Treadle binary but blocks
the worktree binary and Python listener before accept. The earlier inference
about tailnet self-routing was incorrect. All diagnostic daemons were
stopped and temporary homes/projects removed. No user's server or Tailscale
configuration was changed.

That attempt did not verify QR pin/code approval, wrong-pin refusal, HTTPS
snapshot, WSS events, guarded action, terminal Type, revoke or reconnect.

The user authorized using `/Applications/Treadle.app/Contents/MacOS/treadle`
instead, identifying it as main e03f8b6 with the same server code. The retry
keeps a disposable `TREADLE_HOME`, project and non-default tailnet port. No
firewall rules are changed, and neither `~/.treadle` nor the user's running
server is used. The README now includes the incoming-connections prerequisite.

The installed-binary retry passed:

```sh
python3 ios/UITests/direct-tailscale-smoke.py --cli /Applications/Treadle.app/Contents/MacOS/treadle
```

Its authenticated session reported build
`0.1.0+e03f8b6f808e91b3732463bce731b3fa10d1cc1f`. Installed binary SHA-256:
`3c42b680f81aca6911fbd86926da414a3920b833f7e35c7ecbb89aca7abcf7bd`.
The [retained output](direct-evidence/direct-smoke.txt) records:

- Real tailnet-only binding on a non-default port and pinned TLS self-check.
- QR JSON containing the certificate pin; wrong-pin refusal before HTTP leaves
  that QR unconsumed. This is the harness client's pin check, not an iPhone test.
- Matching six-digit local/remote code, refusal before approval, wrong-code
  refusal, explicit local approval, credential pickup and authenticated session.
- HTTPS snapshot, WSS baseline and live changes, plus plan approval using the
  context returned with the inspected plan documents.
- Pinned WSS terminal export, Type ownership and typed bytes observed in both
  the PTY stream and screen read.
- Daemon restart/reconnect retaining the pin and device credential, with a new
  snapshot epoch and fresh WSS baseline.
- Local audit evidence for the action; revocation closes the event socket with
  4001, marks the device revoked and refuses its bearer with HTTP 401.
- Disposal of the test daemon, temporary home and project.

The firewall cause supplied by the user is consistent with the installed
binary succeeding where the worktree binary failed; no firewall rules were
inspected or changed. Camera scanning, actual iPhone TLS/WSS, phone tabs,
VPN-off failure and reinstall persistence remain **not verified** by this
desktop harness. Those are separate physical-device checks below.

## iPhone installation

`bash ios/scripts/install-iphone.sh --device <confirmed-device> --team <confirmed-team>`
exited 0. Xcode reported BUILD SUCCEEDED and devicectl confirmed installation
of `dev.treadle.iphone`. No No Accounts error occurred. The selected build
contains the AppIcon catalog and updated help. The raw private log stays at
ignored `ios/.build/i6-personal-install.log`.

This verifies signing and installation, not phone rendering or connectivity.
The installed icon, camera pairing, four areas, VPN-off behavior and reinstall
credential persistence still need the physical check. Free Personal Team
profiles expire seven days after issuance; rebuild/reinstall with the same
private command. See [personal install](personal-install.md).
The embedded profile's inspected expiry is 2026-11-08 21:36:50 UTC, exactly
seven days after its issuance.

## Phone over Tailscale

The lead confirmed that the installed Mac app and running server use e03f8b6.
This branch changes no Mac or daemon code, so the lead confirmed that no
further Mac reinstall is needed. Remote access was off before the phone test.
A Needs you question asks the user to connect Tailscale on both devices,
enable Remote access, scan the QR, compare the code and press Pair on the Mac.
The first real-phone attempt failed before pairing. The lead supplied
`/private/tmp/t322-phone-ats.log`; inspection confirmed ATS system-trust failure
(-9802) and URL loading error -1200 on the pair request. The lead independently
confirmed the pinned delegate against the server on macOS, which returned the
expected unauthorized response. That Mac result does not exercise iOS ATS.

### ATS follow-up (step 7, before step 5 resumes)

The lead authorized `App/Info.plist` containing only
`NSAppTransportSecurity.NSAllowsArbitraryLoads = true`, with `INFOPLIST_FILE`
set in both app configurations and `GENERATE_INFOPLIST_FILE = YES` retained.
`NSAllowsLocalNetworking` is deliberately absent because it would override the
arbitrary-load setting. ATS system trust must not reject the certificate before
Core's pin-only check; Core still refuses every scheme except HTTPS/WSS and
every origin except the paired pinned origin. There is no HTTP fallback.

The mobile check now inspects the built app's merged Info.plist for the boolean
ATS key and rejects `NSAllowsLocalNetworking`. Source plist lint, shell syntax
and diff whitespace checks passed. The initial rebuild then failed before
installation: Xcode's synchronized Treadle group also copies App/Info.plist as
a resource, producing a duplicate Info.plist output. A Needs you question asks
for the minimal target-membership exclusion, since the lead's project-file
allowance explicitly named only `INFOPLIST_FILE`. Reinstallation and another
phone pairing attempt remain pending until this build issue is resolved.

A focused Simulator build with temporary command-line
`EXCLUDED_SOURCE_FILE_NAMES=Info.plist` passed, confirming the duplicate-copy
cause without changing additional project settings. Its merged Info.plist
contains the boolean ATS key, no local-networking override, and the generated
camera-purpose/AppIcon entries. This was a build diagnostic only; that override
was not added to the install script.

The lead then explicitly approved the synchronized-group membership exclusion
for App/Info.plist. The app group now excludes only that file from target
membership, so Xcode uses it solely through `INFOPLIST_FILE`. A normal run of
`install-iphone.sh` with the confirmed private inputs passed: BUILD SUCCEEDED,
App installed, exit 0. The private log remains at ignored
`ios/.build/i6-ats-personal-install.log`.

Inspection of the actual device build's `Treadle.app/Info.plist` confirmed
`NSAppTransportSecurity.NSAllowsArbitraryLoads` is boolean true, with no
`NSAllowsLocalNetworking`. Generated camera-purpose and AppIcon entries remain
present. Project/plist lint, check-script shell syntax and diff whitespace
checks passed. The project exclusion is the only additional project metadata
change beyond the lead's original `INFOPLIST_FILE` allowance. No t334 pairing
hunks were edited. The updated app is installed; phone pairing must be retried
before reporting that the iOS TLS error is resolved.

### Pairing retry

The user reported successful pairing after the ATS rebuild/reinstall. The
authorized read-only local checks independently confirmed one phone device,
not revoked, created at 2026-11-02 05:17:37.140 UTC and last seen at
05:17:38.540 UTC. Only `/api/remote/devices` and
`/api/remote/audit?offset=0&limit=100` were requested on the user's server.
The audit returned zero records, EOF true and next offset 0. That is evidence
of no audited actions so far, not a failure of pairing; the device's last-seen
value confirms an authenticated phone request. No user-server mutations ran.

The user also said Board is “not good” and should be more like cmux. The lead
is handling this in a separate redesign task. This delivery records that
feedback without changing Board layout or behavior.

Needs you questions now request the user's check of all four areas and the
installed icon, plus failure with Tailscale off on the phone and reconnect
after turning it back on. Those checks remain pending until answered. Cached
content alone does not demonstrate a live connection while Tailscale is off.

### Main bb5945c integration (step 8)

The lead reported reinstalling an iPhone build from main without the ATS fix,
and explicitly requested merging main into this branch. Main bb5945c includes
t334's one-scan pairing and t332's automatic QR, matching the updated Mac app.
The existing phone device remains paired; another scan is not a prerequisite.

Merge conflicts in ConnectionView, FoundationUITests and README were resolved
by keeping the one-scan behavior, pairing disclosure/progress/error states and
pairing tests from main, plus this task's setup/pin help and home-screen icon
test. ConnectionModel matches main. The ATS plist, synchronized resource
exclusion, built-plist check and AppIcon settings are retained. Current setup
and reinstall wording now describe one scan and an automatically shown QR.

The normal installer rebuilt and reinstalled this combined app successfully
(BUILD SUCCEEDED, App installed, exit 0). Its actual device-build Info.plist
still has `NSAllowsArbitraryLoads = true`, no `NSAllowsLocalNetworking`, and the
generated camera/AppIcon entries. The private log is ignored at
`ios/.build/i6-one-scan-ats-install.log`.

The disposable smoke was updated for the single POST and repeated against the
installed bb5945c server with its own temporary home/project and non-default
port. The [current output](direct-evidence/one-scan-direct-smoke.txt) passes QR
pin/credential issuance and local paired status, wrong-pin refusal, HTTPS
snapshot, WSS baseline/live events, guarded plan approval, terminal Type,
restart/reconnect and revocation. All disposable state was removed. The earlier
e03f8b6 output above remains historical evidence for the pre-one-scan flow.

New Needs you questions request all four areas, the icon, Tailscale-off failure
and Tailscale-on reconnect specifically on this combined reinstall. Previous
pairing success does not count as completion of those repeated phone checks.

### Final phone checks on the combined build

The lead relayed the user's response: “the app looks ok, icon is good,” and
explicitly confirmed Board, Needs you, Merge, Terminal and the icon on this
combined build. Those four areas and the physical icon are **user confirmed**.
The existing pairing is retained. The earlier local device/audit checks
confirmed the non-revoked authenticated phone; no further user-server changes
were made.

Tailscale off/on fail-closed and reconnect behavior on the physical phone is
**not verified**. The user has not answered that check. The lead explicitly
instructed recording it as unavailable without blocking delivery. The
disposable server reconnect/pin/refusal checks remain separate evidence, not
a substitute for the missing phone VPN check. Reinstall/credential persistence
is confirmed by use of the existing pairing on this combined reinstall.

Board's earlier “not good / more like cmux” feedback remains assigned to the
separate redesign task; no Board design work was done here.

## Committed-tree verification

The first merged-tree `treadle check` ran the mobile suite. All 9 UI tests
passed, including one-scan pairing and the home-screen icon test. Of 127 unit
tests, 126 passed; the sole failure was the older
`ServerTrustTests.testAppTransportSecurityUsesDefaults`, which asserted that
the built app must have no ATS dictionary. That expectation directly conflicts
with the lead-authorized ATS fix.

The existing test is updated to inspect the built app for
`NSAllowsArbitraryLoads = true` and an absent `NSAllowsLocalNetworking`, matching
the required pin-only policy. Core transport and pin-verification code remain
unchanged. Step 9 names this focused test file explicitly. The final
committed-tree `treadle check` is step 6; its result is recorded on the Treadle
board for the exact tested tree.
