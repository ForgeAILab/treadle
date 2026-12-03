# I4 integration record

App composition reuses the Board, Needs, approvals, Merge and Terminal entry
points from their owners. One ConnectionModel owns the authenticated client,
snapshot store, decision session, drafts and foreground alerts. The Mac header
opens pairing/settings; project selection opens Board and narrows the shared
subscription. Entering Needs you restores All projects. Terminal is a selected
full-screen destination, with session teardown on departure, Forget, connection
failure and revocation. Background stops both transports; foreground refreshes
and the visible terminal returns to Watch.

Switching Macs resets action outcomes and in-memory drafts before loading that
Mac's local vault. Notification navigation refreshes before presenting feature
detail. Optional local delivery checks foreground state at the App sink as well
as the reducer, and the notification delegate presents only while active. There
is no background alert promise.

The design follows ios/DESIGN.md: ENERGY 1 / RHYTHM 1 / MOTION 1. Native surfaces
adapt to appearance; system type scales; flat rows retain full tap targets;
blue identifies actions. The existing feature content is the focal point.

## Historical I4 daemon pass

The retained [output](step6-daemon-pass.txt) is from a2f1611, before the direct
transport. The command then was `python3 ios/UITests/gateway-smoke.py --checks`.
It used a disposable home/project, daemon and private fixture check pool. A
seeded device digest and loopback gateway isolated route/action checks; that
pass did not test pinned TLS or a physical phone. It is historical evidence,
not setup instructions for the current app.

Observed passes were authenticated reads/events, guarded plan/review actions,
merge-when-ready, fresh-context cancel, retained real check-log reading and
checked landing. Terminal export, Type, observed pasted text, Mac takeover and
refusal of stale phone input passed. Restart retained the credential and
changed the snapshot epoch; revoke rejected the next session request.

Not verified in I4: successful QR/camera/code confirmation, pinned HTTPS/WSS
from the phone, or real-agent prompt/permission answers. Earlier incompatible
binaries and an unmarked fixture's shared-pool timeout did not count as passes.
The successful fixture cleaned up its own daemon, home and repository without
changing the user's daemon, projects or Tailscale configuration.

## Direct Tailscale delivery

The merged t312–t315 changes supply Treadle-managed TLS at the Mac's Tailscale
address. The QR carries the public-key pin; the phone checks it for HTTPS and
WSS before sending credentials. A mismatch says **Mac identity changed. Pair
again.** See [connection notes](tailscale-direct-plan.md) for setup and
[direct delivery](direct-delivery.md) for t322's current checks.

The earlier Personal Team attempts failed with Xcode No Accounts / missing
provisioning profile, exit 65, before installation. Current signing and phone
results belong to [personal install](personal-install.md), including the
seven-day re-sign note. The [simulator gallery](integration-evidence/README.md)
retains the header, largest-accessibility terminal hint, keyboard and VoiceOver
limits; those are not physical-device passes.
