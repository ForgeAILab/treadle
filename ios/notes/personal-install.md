# Personal install record

The confirmed device and Personal Team inputs are private and are not stored
here. t322's signed build and installation succeeded. The user confirmed all
four areas and the icon on the combined one-scan/ATS install. Phone Tailscale
off/on behavior remains not verified. The app uses direct Tailscale with a QR-pinned certificate; see
[setup](tailscale-direct-plan.md) and [delivery evidence](direct-delivery.md).

## t322 installation

The requested installer ran with the confirmed private inputs and exited 0.
`xcodebuild` reported BUILD SUCCEEDED, then `devicectl` reported App installed
for `dev.treadle.iphone`. There was no No Accounts error. The install included
the new AppIcon catalog and direct-pairing help. The raw signing/device log
remains in ignored `ios/.build/i6-personal-install.log`; no device, Team or
account identifiers are copied into source.

Installation is verified. The icon's actual phone appearance, QR camera,
phone connection, all four areas and VPN-off failure are separate checks.
The Personal Team seven-day re-sign instructions below still apply.
The installed profile was inspected for dates only: issued 2026-11-01
21:36:50 UTC, expires 2026-11-08 21:36:50 UTC, exactly seven days later.

The ATS follow-up was also rebuilt and reinstalled successfully with the same
script and private inputs (exit 0, BUILD SUCCEEDED, App installed). The device
build's merged Info.plist was inspected: `NSAllowsArbitraryLoads` is true,
`NSAllowsLocalNetworking` is absent, and camera/AppIcon entries are preserved.
See [the ATS record](direct-delivery.md#ats-follow-up-step-7-before-step-5-resumes).
The user confirmed that the physical pairing retry succeeded. Local read-only
device/audit checks confirmed a non-revoked phone with an authenticated
last-seen timestamp; the audit is still empty. The four areas, icon and
Tailscale-off/reconnect checks remain pending. The private install log is
ignored at `ios/.build/i6-ats-personal-install.log`.

After the lead's main-only reinstall, this branch was merged with main bb5945c
and rebuilt/reinstalled again with the normal installer (exit 0, BUILD
SUCCEEDED, App installed). The combined build keeps one-scan pairing and the
ATS key; inspection of the device product confirmed the boolean key, absent
local-networking override and retained camera/AppIcon entries. The private log
is ignored at `ios/.build/i6-one-scan-ats-install.log`. The user is asked to
repeat the four-area, icon and VPN off/on checks on this install using the
existing pairing. The lead relayed the user's confirmation that Board, Needs
you, Merge, Terminal and the icon are good on this build. The existing pairing
was retained. Tailscale off/on fail-closed/reconnect remains **not verified**;
the lead explicitly instructed recording that unanswered check without blocking
delivery. Board redesign feedback is handled separately.

## Earlier I4 attempts

The installer was attempted three times with the privately confirmed inputs,
including after the user reported adding their Apple ID and Personal Team in
Xcode. Each build exited 65 before installation:

```text
No Accounts: Add a new account in Accounts settings.
No profiles for 'dev.treadle.iphone' were found: Xcode couldn't find any iOS App Development provisioning profiles matching 'dev.treadle.iphone'.
```

The selected toolchain was Xcode 27.0 at
`/Applications/Xcode.app/Contents/Developer`. No device-install command ran
after a failed build, and no signing settings changed beyond the install
script. The original private logs stayed in ignored `ios/.build` in that
worktree. I4 did not verify installation, signing or a phone connection.

The read-only device preflight found a paired available iPhone with iOS 26.7.2
and Developer Mode enabled, satisfying the app's iOS 18 minimum. Script command
doubles and `bash -n` passed, checking device preflight, automatic provisioning,
product-path lookup, build-before-install order and failure propagation. These
checks did not establish successful signing.

## Install and re-sign

```sh
bash ios/scripts/install-iphone.sh --device <iphone-identifier> --team <personal-team-id>
```

Keep automatic signing and the same bundle ID/Keychain service. A free
Personal Team profile expires **seven days after issuance**. Run the same
command to rebuild and reinstall, then open the app. If the saved pairing is
unavailable, scan the Mac's new QR to pair in one request.
Actual reinstall/Keychain persistence remains not verified.

If Xcode reports No Accounts, add the Apple ID in Xcode → Settings → Accounts
for the selected Xcode installation before retrying.

The physical check includes the installed icon, QR/camera pairing,
Board, Needs you, Merge and Terminal over Tailscale, and failure with Tailscale
off on the phone. Mac-header rendering, software/hardware keyboard and auditory
VoiceOver checks remain not verified; the earlier simulator limits are in
[the gallery](integration-evidence/README.md).
