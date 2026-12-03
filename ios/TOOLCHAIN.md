# I0 toolchain gate

Attempted 2026-11-01 in task t265. **Stopped at the screenshot failure**, as
required by step 1. Steps 2 through 5 have not started. This is a minimal
toolchain probe, not the implemented iPhone foundation.

- Xcode: 27.0, build 27A266a, `/Applications/Xcode.app`.
- Simulator runtime: iOS 18.6, build 22G86,
  `com.apple.CoreSimulator.SimRuntime.iOS-18-6`.
- Created device: `Treadle-I0-t265`, iPhone 16 Pro,
  `7B02E6EE-D25F-4607-B8AF-67649277817B`.
- Deployment target: iOS 18.0. Bundle identifier: `dev.treadle.iphone`.
- No existing simulator, running Treadle server, project or Tailscale setting
  was changed. No signing account or personal phone was used.

Commands below ran from the worktree root. Build/test logs and the result
bundle are under ignored `ios/.build/`.

```sh
xcodebuild -version
xcrun simctl list devices available -j
xcrun simctl list runtimes -j
xcrun simctl create Treadle-I0-t265 \
  com.apple.CoreSimulator.SimDeviceType.iPhone-16-Pro \
  com.apple.CoreSimulator.SimRuntime.iOS-18-6
xcrun simctl boot 7B02E6EE-D25F-4607-B8AF-67649277817B
xcrun simctl bootstatus 7B02E6EE-D25F-4607-B8AF-67649277817B -b
```

All succeeded. Initial simulator boot completed in 58 seconds.

```sh
xcodebuild -project ios/Treadle.xcodeproj -scheme Treadle \
  -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath ios/.build/DerivedData CODE_SIGNING_ALLOWED=NO build
```

Exit 0, `BUILD SUCCEEDED`. Log: `ios/.build/evidence/foundation-build.log`.

```sh
xcodebuild -project ios/Treadle.xcodeproj -scheme Treadle \
  -destination 'platform=iOS Simulator,id=7B02E6EE-D25F-4607-B8AF-67649277817B' \
  -derivedDataPath ios/.build/DerivedData \
  -resultBundlePath ios/.build/Foundation.xcresult \
  -parallel-testing-enabled NO CODE_SIGNING_ALLOWED=NO test
```

Exit 0, `TEST SUCCEEDED`: one unit test and one UI launch test passed, with
zero failures. Log: `ios/.build/evidence/foundation-test.log`.

```sh
xcrun simctl launch 7B02E6EE-D25F-4607-B8AF-67649277817B dev.treadle.iphone
xcrun simctl io 7B02E6EE-D25F-4607-B8AF-67649277817B \
  screenshot ios/.build/evidence/foundation.png
```

Launch exited 0 and returned PID 93580. Screenshot exited 1:

```text
An error was encountered processing the command (domain=NSCocoaErrorDomain, code=513):
You don’t have permission to save the file “foundation.png” in the folder “evidence”.
You don’t have permission.
To view or change permissions, select the item in the Finder and choose File > Get Info.
Underlying error (domain=NSPOSIXErrorDomain, code=1):
    The operation couldn’t be completed. Operation not permitted
    Operation not permitted
```

No screenshot was produced or inspected. The toolchain gate has **not passed**.
No workaround or later implementation was attempted after this failure.
The task-owned simulator was shut down after recording the failure, retaining
the installed test app for a subsequent authorized diagnosis.

## Gate passed after lead diagnosis

The lead reproduced the failure outside the agent sandbox: the CoreSimulator
service cannot write anywhere on `/Volumes/Data`. Capturing to `/private/tmp`
works; stdout (`-`) produces an empty file. DerivedData and xcresult paths on
the worktree volume work and remain unchanged.

On the lead's instruction, resumed the same task-owned simulator and app and ran:

```sh
xcrun simctl boot 7B02E6EE-D25F-4607-B8AF-67649277817B
xcrun simctl bootstatus 7B02E6EE-D25F-4607-B8AF-67649277817B -b
xcrun simctl launch 7B02E6EE-D25F-4607-B8AF-67649277817B dev.treadle.iphone
shot_dir=$(mktemp -d /private/tmp/treadle-ios.XXXXXX)
xcrun simctl io 7B02E6EE-D25F-4607-B8AF-67649277817B screenshot "$shot_dir/shot.png"
cp "$shot_dir/shot.png" ios/.build/evidence/foundation.png
rm -r "$shot_dir"
```

All exited 0; launch returned PID 20532. Inspected
`ios/.build/evidence/foundation.png`: the Treadle navigation title and
“iPhone foundation” label are visible, with no error or clipped content.
Combined with the successful build and two tests above, the gate **passed**.
The original step 1 failure remains in history; passing evidence is reported
with step 2. The simulator-check script uses the same temporary-file capture.

## Simulator Keychain signing

Unsigned simulator apps can build and launch, but the real Keychain test
returned `errSecMissingEntitlement` (-34018) with `CODE_SIGNING_ALLOWED=NO`.
Using `CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=-` passed the Keychain
round-trip, accessibility-attribute and deletion checks. This is local ad-hoc
simulator signing, with no Apple ID, team or paid capability. The check script
uses it; the original minimal unsigned gate evidence remains valid.
