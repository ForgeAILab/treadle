# iPhone pairing contract

This record updates connection guidance for one-scan pairing. The task's scope
does not include ios/SPEC.md; its proposed edit was cleared as requested by the
workspace lead. The current wire contract is docs/contract.md, Pairing and
authentication.

Pair against the scanned numeric Tailscale HTTPS origin, accepting only its QR
SPKI pin before sending the pairing body. Reject redirects and changed identity
without cleartext or system-trust fallback. Disclose scope before scanning,
then show the endpoint with Connecting while the single QR POST is in flight.
The 200 response carries the machine name and device credential. Validate its
identity/scope and save the credential with its pin before connecting.

An expired or reused QR requires a new scan. A lost response is never retried
automatically; any orphan device can be removed on the Mac. Cancel/background
invalidates the in-flight generation, so a late response cannot restore it.
Bearer credentials go only in Authorization headers on HTTP and WSS upgrades,
never URLs or subprotocols. Keychain items use machine/device keys,
synchronization off and WhenUnlockedThisDeviceOnly accessibility.

The focused Core/trust run passed 41 tests. Pairing success, expiry, reuse,
changed response identity, pin refusal before submission, lost response and
late-response cancellation are covered. Existing TLS challenge tests cancel a
mismatched pin before releasing the QR body or upgrade credentials. Real
Keychain tests verify storage attributes and pin persistence.
