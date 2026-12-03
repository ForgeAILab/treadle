# Remote v1 contract and fixture validation

Validated on 2026-11-01 with Python standard-library assertions and Git diff
checks. This is documentation/fixture validation, not daemon or iOS execution.
The original C0 content checks are recorded below. D2 updates the transport
fixtures for Treadle-managed TLS; its final Treadle check is recorded on task
t313 step 4.

| Check | Result |
| --- | --- |
| Manifest integrity | PASS: all 35 indexed assets exist, have the declared byte counts/SHA-256, and no JSON/JSONL/VT data asset is unindexed. JSON parses without duplicate keys. |
| Snapshot references | PASS: three snapshots have complete context/status fields; project-qualified task identities, guest ownership, need links and terminal references are consistent. Alpha and Beta's duplicate task IDs remain distinct. |
| Actions and stale guards | PASS: all nine action kinds are present; each example's expected fields/values match its declared snapshot context. Every action has a stale-context 409 example with current context and no side effects. |
| Errors and tell outcomes | PASS: the error codes/statuses match the contract table; all six tell delivery states are represented. Cap errors carry Retry-After. |
| Event reduction | PASS: applying replacement, duplicate, removal and heartbeat examples produces sequence 12, five needs, no removed guest, no inherited host need and no closed-project records. Duplicate application does not advance the cursor. |
| Pairing examples | PASS: single-use 120-second QR yields the device credential in one 200 response; local status identifies the paired phone; reuse is refused; device listing, audit and revocation are represented. |
| Retained/action logs | PASS: decoded log lengths match byte offsets and limits; resets are explicit; audit next_offset matches JSONL bytes; action records contain only allowed fields and no fixture secrets. |
| VT assets | PASS: export SHA-256 and intended color, Unicode, bracketed-paste and query bytes match scenario metadata. Rendering/query suppression remain implementation acceptance tests. |
| Documentation scope | PASS: relative Markdown link targets exist; the shared contract defines numeric Tailscale origins and pin-only TLS; fixture changes stay under docs/mobile/ and its ios/Fixtures/mobile/ byte copies. |
| Whitespace | PASS: staged Git diff check reports no whitespace errors. |

The manifest integrity check can be repeated without dependencies:

```sh
python3 - <<'PY'
import hashlib, json
from pathlib import Path
root = Path('docs/mobile')
manifest = json.loads((root / 'fixture-manifest.json').read_text())
for entry in manifest['files']:
    data = (root / entry['path']).read_bytes()
    assert len(data) == entry['byte_length'], entry['path']
    assert hashlib.sha256(data).hexdigest() == entry['sha256'], entry['path']
    if entry['format'] == 'json':
        json.loads(data)
    elif entry['format'] == 'jsonl':
        for line in data.splitlines():
            json.loads(line)
print(f"{len(manifest['files'])} fixture assets: integrity and JSON syntax pass")
PY
```

No listener, Tailscale configuration, live credential, agent, terminal, phone,
notification service or project state was exercised by these content checks.
D1, M1 and the iOS tasks must test their implementations against the fixtures
and complete their own runtime acceptance gates.

## D2 transport fixture update (2026-11-01)

The numeric origin is `https://100.101.102.103:57420`; QR/settings examples use
the synthetic pin `AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA`. QR payloads
have exactly the six contract fields, including the pin. Session examples use
the numeric origin; session carries no certificate pin field. Settings examples
cover `off`, `tailscale_not_connected`, `listener_failed`,
`listening_not_verified` and `available`. PATCH examples accept `enabled`/`port`
and reject a read-only origin. The error catalog removes `invalid_origin` and
replaces the old transport preconditions with pinned TLS checks and a bind on
the Tailscale address.

D2 content verification: all 35 manifest entries parse and match byte counts
and SHA-256; every file in docs/mobile/ matches its ios/Fixtures/mobile/ copy;
QR and session origins agree, pins decode to 32 bytes, settings fields and
availability states match the contract, and the error-code set matches its
table. These content checks do not prove phone reachability or device signing.
Runtime transport checks use fake Tailscale status and isolated homes, with
local test sockets only: private certificate persistence, SPKI pin equality,
TLS 1.2/1.3 without SNI, wrong-pin rejection, pre-TLS peer rejection, exact-address
bind failure without fallback, and listener teardown on disconnect/change.
Use the daemon task's recorded test and final-check results for execution evidence.

## One-request pairing update (2026-11-02)

The QR POST returns the persisted device credential once. Local status reports
`qr` or `paired` with nullable device ID/name before pairing. The ordered
examples include QR reuse refusal, device listing, the `pair` audit entry and
revocation. The error catalog uses the expired QR POST and canceled local
status. Its removed confirmation-flow cases are no longer supported.

Python content assertions passed for all 35 asset byte counts, SHA-256 values,
JSON/JSONL syntax, and byte parity with ios/Fixtures/mobile/. Daemon execution
is recorded in task t334 step 1; iOS execution is recorded in its later steps.
