# I0 verification

Step 3: Xcode 27.0 / iOS 18.6, dedicated iPhone 16 Pro
`7B02E6EE-D25F-4607-B8AF-67649277817B`.

```sh
xcodebuild -project ios/Treadle.xcodeproj -scheme Treadle \
  -destination 'platform=iOS Simulator,id=7B02E6EE-D25F-4607-B8AF-67649277817B' \
  -derivedDataPath ios/.build/DerivedData \
  -resultBundlePath ios/.build/CoreFinal.xcresult \
  -parallel-testing-enabled NO CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- test
```

Exit 0: 27 unit tests and three UI tests passed. Coverage includes fixture
digests/raw bytes, colliding tenant IDs, canonical inherited needs, all action
shapes/tell outcomes, null guards, pending/unknown/stale handling, gap refresh,
scope/duplicate/removal reduction, HTTP/WSS auth, identity/revocation stop,
leading-zero pairing, mismatch/expiry/lost pickup/cancellation, actual Keychain
attributes/deletion, protected cache/drafts, local alert baseline/dedup and
binary/text frame preservation. UI tests exercise row activation, task status,
secondary picker, Retry, Forget confirmation, empty/loading and unavailable
states. Logs: `ios/.build/evidence/core-final-test.log`.

Captured via `/private/tmp` then copied and inspected:
`ios/.build/evidence/core-light.png` and `core-dark-large.png`. The latter uses
dark appearance and accessibility-extra-extra-extra-large Dynamic Type. Text
wraps within the scrollable Form; no overlap or horizontal clipping observed.
The simulator was restored to light/large after inspection.

## UI delivery gate

- Hard gate PASS: native controls and explicit loading/empty/error states;
  UI-test click-through of shipped sample controls; inspected light/dark large
  text captures; no fabricated product success, decorative assets or claims.
  Sample state is explicitly labeled. Native VoiceOver/keyboard semantics and
  44 pt minimum targets are in the shared controls. Metadata contrast formula
  yields 9.29:1 light and 9.26:1 dark with the documented 72% ink token.
- Purpose gate PASS: DESIGN records the reasons for flat rows, system fonts,
  spacing, blue actions and status symbols. No shadows, gradients or animation
  beyond native navigation/progress. No generated visual assets.
- Liveliness PASS: ENERGY/RHYTHM/MOTION 1/1/1; a single connection decision is
  focal, whitespace separates facts and authorization, Treadle's factual
  status-row language repeats, and actions use one restrained accent.
- Craftsmanship PASS: shared reusable controls follow DESIGN; native Form
  reflows and scrolls at accessibility size; separate trailing controls avoid
  nested buttons. Canonical words/symbols carry status without relying on hue.

Physical camera scanning, Personal Team signing/install/reinstall and a live
Remote v1 daemon have not been tested. The shared fixtures describe the
contract, not live daemon availability. No user's server or Tailscale settings
were changed. I1–I3 implement the feature tabs and terminal renderer.

## Step 4 scripts

`bash ios/scripts/check.sh` exited 0. Run `ios/.build/check.bTSn98/` retained
Results.xcresult and light/dark accessibility-size captures, both inspected.
All 30 tests passed in one suite invocation; the script selected iOS 18.6 /
iPhone 16 Pro, created `59044624-9F1E-4957-8D58-966DA76D60B5`, and deleted that
device after capture. Confirmed its UDID is absent from the simulator inventory.

`python3 ios/scripts/test-scripts.py` passed command-double checks for unavailable
simulator/runtime, one suite invocation, real suite exit status, capture failure,
private temporary capture, task-only cleanup, device/build failures, automatic
signing flags and build-settings-derived install path (including spaces).
`bash -n` and `git diff --check` passed. No physical device was installed.

Path-selector demonstration against the new JSON entry: `src/main.rs`,
`tests/api.rs` and `Cargo.toml` do not match `ios/**`; app/core/test Swift paths
do. Existing Rust and Mac entries remain unchanged. The lead must add the new
entry to live configuration before the final `treadle check`.

## Forget lifecycle follow-up

Final review found that a manually requested HTTP snapshot or action could
finish after Forget Mac and restore local state. Added operation-generation
checks, including between session and snapshot requests, and guarded delayed
notification navigation. Refresh also leaves a pending action disabled.
`Lifecycle2.xcresult` passed three focused tests: a late action leaves drafts
and outcome cleared, a late snapshot leaves state/cache callbacks untouched,
and refreshing does not enable another submission while the outcome is pending.
These tests are included in the final shared-scheme suite.
