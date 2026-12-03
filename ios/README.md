# Treadle for iPhone and iPad

Native SwiftUI companion for iOS and iPadOS 18 or later. A unified workspace
list groups Needs you items ahead of active work, alongside search, Inbox,
Merge, and live terminals (full-screen on iPhone, side-by-side split view on
iPad) with a quick key row, on-device dictation, and photo/screenshot
attachments. The Mac header opens pairing/settings and project filtering.
See [SPEC](SPEC.md), [DESIGN](DESIGN.md), [Core handoff](CORE.md) and
[I4 delivery evidence](notes/integration.md). No APNs or paid capability is required.

Connect directly over Tailscale with Treadle-managed TLS. The Mac makes its
certificate; scanning the QR pins its public key on the iPhone. There is no
certificate setup. Requests use HTTPS and events/terminal streams use WSS,
with the same pin checked before sending credentials. See the
[connection notes](notes/tailscale-direct-plan.md).

The app disables ATS system-trust enforcement so the self-signed certificate
can reach Core's pin-only trust check. Core still permits only HTTPS/WSS to the
pinned origin, with no HTTP fallback. `NSAllowsLocalNetworking` is deliberately
absent because it would make iOS ignore `NSAllowsArbitraryLoads`.

Installation and phone reachability are separate checks. The
[personal-install record](notes/personal-install.md) and
[direct delivery record](notes/direct-delivery.md) state what was verified.

## Simulator

Install full Xcode, select it with Xcode's Locations settings, accept its license
and install an iOS 18+ simulator runtime in Xcode Settings > Components. Run:

```sh
bash ios/scripts/check.sh
```

The script selects an available runtime and compatible iPhone type, creates its
own simulator, boots it, runs the shared scheme **once**, captures light/dark
large-text sample screens, and deletes only that simulator. Missing access or
runtime is an error, never a passing skip. Local ad-hoc simulator signing needs
no Apple account and allows the real Keychain test. Fixture copies must match
`docs/mobile/`; their byte counts/digests are tested without normalizing VT.

DerivedData stays in `ios/.build/DerivedData`; each `ios/.build/check.*/` retains
the xcresult and evidence. `ios/.build/latest-check.txt` gives the latest passing
run. CoreSimulator writes screenshots under `/private/tmp`, then the shell
copies them to evidence: the service cannot write onto `/Volumes/Data` on this
Mac. Do not replace this with stdout, which produced empty files. See
[TOOLCHAIN](TOOLCHAIN.md) for the original failure and passing gate.

Open `ios/Treadle.xcodeproj` and choose shared scheme **Treadle** for interactive
work. Debug launch argument `--fixtures` shows labeled shared sample data;
`--fixtures --offline` shows an unavailable Mac. These flags use no live network
or real Keychain and are absent from Release composition. SwiftTerm and its
dependencies are pinned in the checked-in Package.resolved. Build caches, user
schemes/state and `Local.xcconfig` are ignored.

## Free Apple ID / Personal Team

1. Add your free Apple ID in Xcode Settings > Accounts. Open this project and
   choose your **Personal Team** under Signing & Capabilities. Keep automatic
   signing. No paid enrollment, App Store archive or TestFlight is needed.
2. Connect your iPhone, unlock it and trust the Mac. Enable Developer Mode when
   iOS asks. Confirm the phone runs iOS 18 or later before the first install.
3. Find its install identifier with `xcrun devicectl list devices`. This is not
   its Tailscale address. Find the ten-character Team ID in your Xcode signing
   account/team settings.
4. If the default bundle ID is unavailable, copy `ios/Local.xcconfig.example` to
   ignored `ios/Local.xcconfig` and set a unique `TREADLE_BUNDLE_ID`. You may also
   set `DEVELOPMENT_TEAM` there for Xcode; script arguments supply the team for
   command-line installs. Do not commit account, team or device data.
5. Run the personal install command:

   ```sh
   bash ios/scripts/install-iphone.sh --device <iphone-identifier> --team <team-id>
   ```

The script checks Xcode/device/team input, builds Debug for iOS with automatic
signing and provisioning/device-registration updates, and reads
`BUILT_PRODUCTS_DIR` plus `FULL_PRODUCT_NAME` from Xcode build settings. It runs
`xcrun devicectl device install app` only after a successful build/sign. It does
not export an archive, install tools or create a weekly job. A failed device,
signing, build or installation command returns failure.

Personal Team provisioning expires **seven days after profile issuance**.
Rebuild/reinstall with the same command, then open Treadle on the phone. Keep
the bundle identifier and Keychain service stable. If pairing is unavailable,
scan a fresh QR to pair again. Reinstall does not deliberately
delete pairing, but credential persistence must be checked on your phone.
Read the [personal-install result](notes/personal-install.md) before treating
the phone build as installed or signing as verified.

For script edits, `python3 ios/scripts/test-scripts.py` checks command ordering
and failure propagation in an isolated tree with command doubles. It never
installs to a real phone or overwrites real check artifacts.

## Pairing and local alerts

1. Connect Tailscale on the Mac and iPhone to the same tailnet.
2. In Treadle Settings on the Mac, turn on **Remote access**. Its QR appears
   automatically.
3. On iPhone, choose **Pair a Mac**, review the disclosed access, and scan the QR.
   The phone shows the pinned address with **Connecting…**, saves the credential
   and pin from that one request, and opens your work.

Tokens use this-device-only Keychain storage while unlocked. An expired or
reused QR needs a new scan; a lost response can leave a device record to remove
on the Mac. A pin mismatch shows **Mac identity changed. Pair again.** Scan a
new QR after checking the Mac. There is no cleartext or alternate-route
fallback. Both devices need Tailscale connected when using the app.

If the macOS firewall is on, allow Treadle incoming connections.

Forget Mac removes local credentials, drafts and cache. Revoke the device in
the Mac's device list to remove its server authorization record. Foreground
alerts are optional local notifications; new alerts require the app open.
There are no background/APNs notifications in v1.

## Verification record

The [I4 integration record](notes/integration.md) documents the simulator pass
across light/dark and Accessibility Large appearances, along with observed
rendering, keyboard, and VoiceOver limits. It is not a clean physical-device
visual pass.

The historical [I4 daemon pass](notes/step6-daemon-pass.txt) verified authenticated
reads/events, plan/review actions, cancel, real check-log reading, canonical
checked landing, terminal Type/Mac takeover, restart and revoke. It used a
temporary home/project and a private fixture check pool, with a seeded device
digest. It did not verify pinned QR pairing or a phone connection. Current
direct-Tailscale results belong to the [direct delivery record](notes/direct-delivery.md).
Real-agent prompt and permission round trips remain not verified.

## Merge checks

`docs/merge-checks.json` includes this iOS entry:

```json
{"paths":["ios/**","docs/mobile/**","app/DESIGN.md"],"run":"bash ios/scripts/check.sh"}
```

The script compares all of `docs/mobile/` with `ios/Fixtures/mobile/`, and
`StatusMarkTests.testStatusMarksMatchMacTable` reads `app/DESIGN.md`. Those inputs
must select the iOS check too. A Rust-only path such as `src/main.rs`, `tests/api.rs`
or `Cargo.toml` does not select this entry. The recipe also covers shared inputs
for the core and Mac checks; see [Check inputs](../src/daemon/merges/SPEC.md#check-inputs).
The excluded project's `merge.check` must be updated from the recipe before
`treadle check --list` reflects these selections.
