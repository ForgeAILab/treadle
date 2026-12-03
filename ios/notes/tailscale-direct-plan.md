# Direct Tailscale connection with managed TLS

The direct connection is implemented by t312–t315, with one-scan pairing in
t334 and the automatic Mac QR in t332. The
[Remote v1 contract](../../docs/contract.md#remote-v1) defines the interface;
[direct delivery](direct-delivery.md) records runtime checks separately.

## Setup

Connect Tailscale on both devices. In Treadle Settings on the Mac, turn on
Remote access; its QR appears automatically. On iPhone, choose Pair a Mac,
review access and scan the QR. The phone receives its credential in that one
pinned request and connects. No certificate setup or network configuration
command is needed.

The daemon discovers the Mac's Tailscale IPv4 through read-only local status
and binds only that address. It makes and retains its TLS certificate/key in
private machine storage. The QR carries the exact numeric address, port and
SPKI SHA-256 pin. The phone checks that pin before sending pairing secrets or
bearers on HTTPS requests and WSS upgrades. It never uses system trust or a
cleartext fallback. A pin mismatch says **Mac identity changed. Pair again.**

Changing the address, port or key requires pairing again. Losing Tailscale
stops remote connections; returning on the same address allows reconnect with
an existing device credential. Reconnect starts terminals in Watch and never
replays input. Revoke on the Mac removes authorization; Forget Mac removes the
phone's local credential, drafts and cache.

## Delivery checks

t322 covers the app icon and wording, a disposable worktree-built server on
a non-default tailnet port, signed installation, and the user's phone checks.
Its disposable pass covers QR pin/credential issuance, wrong-pin refusal,
snapshot/events over WSS, one guarded action, terminal Type, revoke and
reconnect. It must not use the user's server for mutations or change Tailscale
configuration.

After the lead reinstalls the Mac app, the user enables Remote access and
pairs the phone. Only the local device list and audit log are read to confirm
the connection. The user checks Board, Needs you, Merge and Terminal, the
installed icon, and failure with Tailscale off on the phone. Unavailable
checks remain **not verified**. Free Personal Team signing requires re-signing
seven days after profile issuance; see [personal install](personal-install.md).
