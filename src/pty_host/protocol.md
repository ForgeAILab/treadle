# PTY host protocol V1

This is the private server/host boundary from the
[approved host design](../../docs/research/pty-host.md). The codec, negotiation,
controller fencing, checkpoint ordering and input ledger are implemented here.
The runtime owns native Unix PTYs, headless models and child reaping, including
the 60-minute orphan output-idle close and private disk checkpoints.
The separate treadle-pty-host executable serves authenticated Unix-socket
clients. Current machine-server terminals move to it in B2; they do not yet
use this runtime automatically.

## Frames

Every frame starts with an unsigned big-endian 32-bit payload length, excluding
the four-byte prefix. The payload is between 1 and 1,048,576 bytes inclusive.
The receiver checks this limit before allocating or reading the body. Clean
EOF is valid only before a new prefix; a partial prefix/body is an error.

| Kind byte | Remaining payload |
| --- | --- |
| 1 | UTF-8 JSON `Control` object |
| 2 | Input: big-endian u32 JSON-header length, `InputHeader` JSON, raw bytes |
| 3 | Output: big-endian u32 JSON-header length, `OutputHeader` JSON, raw bytes |
| 4 | Checkpoint part: big-endian u32 JSON-header length, `CheckpointHeader` JSON, raw bytes |

Byte headers are nonempty and at most 4,096 bytes. Their size and the body
must fit the frame limit together. Input/output are arbitrary bytes, including
NUL, split UTF-8 and terminal sequences. JSON encoding is bounded while it
writes; an oversized outbound object fails before any prefix reaches the socket.
Unknown frame/control/command variants fail closed. Unknown optional JSON
fields are ignored. After a framing error, discard the connection rather than
trying to recover a boundary in untrusted bytes; do not terminate its child.
Frame debug output omits payloads, and credentials redact their debug value.

## Negotiation and identity

`hello` carries the expected machine/host incarnation, server incarnation,
credential, version ranges, supported capabilities and required capabilities.
`welcome` returns the same identities, host build ID, selected version and
capabilities, and a nonzero controller epoch. A build ID is diagnostic; it is
not a version-compatibility condition.

Choose the highest shared major and highest shared minor in overlapping ranges.
Both sides' required capabilities must be in the supported intersection.
An unknown optional capability is omitted; a missing required capability or
non-overlapping major/minor rejects negotiation. Each offer has at most 16
ranges and 64 capabilities. V1.0 requires the core operation set, live
checkpoints, host-only query replies, input receipts, pause, and orphan idle close.
The client also verifies that the welcome identifies its expected host/server
and selects only offered versions/capabilities. A newer server must retain V1
support to attach to a V1 host; choosing an incompatible build never stops it.

Identity strings are bounded ASCII names, not authority or PID proofs. Fresh
host, terminal and run IDs must be generated as unguessable incarnations by
the runtime. A terminal target always contains both terminal and run IDs.
Decoding and version selection do **not** authenticate a peer. The socket
runtime must verify the same-UID peer and reconnect credential before installing
or fencing a controller. Credential generation, comparison and private socket
discovery belong to the authenticated discovery step.

## Ordered commands and input receipts

Each command/input frame carries the bound machine/host, server, controller
epoch and a nonzero command sequence. Fresh commands in a connection are
strictly contiguous, starting at 1; duplicates are identified without being
admitted for execution. Gaps, another host/server or an unfenced epoch fail.
A takeover requires a strictly greater epoch and resets command sequencing.
The host serializes takeover with its terminal write lanes before installing it.
The controller lives in the host process, not in each accepted socket. A
reconnection authenticates and fences the existing controller; it must not
construct a second controller at the same epoch with a reset sequence.

The typed operation set covers create/list, attach/read/export, resize,
pause/resume, stop/kill, configure, bind-session, exit acknowledgement and
retire-when-empty. Create includes its stable nonce, kind (agent/shell/Run),
owner and launch recipe. Checks have no host kind. Operation-specific response
data, observations and setting keys are interpreted by the runtime handlers;
unknown required behavior needs a negotiated capability. There is no process
adoption or migration command.

A duplicate command may only look up a result; it must not call its handler
again. For input, look up the matching terminal ledger's receipt. If that
receipt is gone, report expired/uncertain instead of executing the bytes.
Do not run a duplicate through another terminal's fresh-write path.
`Controller::input` combines admission and receipt handling: duplicates can
only look up a receipt, including when they name a different terminal ledger.

`InputLedger` retains 256 receipts per terminal plus a high watermark, never
the input text. It fingerprints bytes/source/expected generation and rejects
reuse of an operation ID with different input. The watermark survives receipt
eviction; an old operation can never become a fresh write. Nonempty fresh input
advances generation once before PTY I/O, matching current typed-input behavior;
empty input does not write or advance generation. Automated input can require
the observed generation, so a later human edit prevents stale delivery.

An uncertain receipt is reserved before the write, including a partial I/O
failure or unwinding writer. Success changes it to applied. Retrying either
returns the same receipt without writing again; uncertainty is never converted
into an automatic retry. Query replies are host-local writes, outside this
ledger, and never advance human input generation. Epoch fencing preserves
generation, rejects old input, and clears old receipts. Never replay input
whose outcome is uncertain across a controller change or host death.

## Checkpoint and tail

The optional `canonical-attach-v1` capability adds `attach_canonical { target }`.
It selects the live grid inside the same ordered terminal lane as export, so a
stale client grid cannot cause a resize or fit the canonical stream incorrectly.
B2 requires this capability alongside `kind-history-v1`. Original `attach` and
`export` with an explicit view grid remain supported. The facade's `presentation`
result includes the canonical grid captured at the checkpoint cut for B6 viewers.
`terminal-reset-v1` adds `reset_modes { target }`, also required by B2. It resets
the authoritative model and emits reset bytes in that terminal lane without
writing to the child or advancing input generation.

`checkpoint` declares ID, terminal/run, canonical grid, output cut S and total
presentation bytes. Parts identify that checkpoint/target and have contiguous
byte offsets starting at zero. There are at most 4,096 nonempty parts and at
most 128 MiB per exported checkpoint. The tracker stores offsets/counters only;
it never allocates the declared export. Consumers can stream parts into a
display-only model or bounded sink.

The export cap is a wire bound, separate from the 64 MiB retained-history
budget. Exceeding it reports an export error; it cannot refuse agent creation,
trim a live screen or close the child. Future larger exports require an
explicit compatible export capability. The runtime preserves its full live
model regardless of an attachment/export error.

Complete the checkpoint before accepting tail output/events. Tail sequences
must then be S+1, S+2, and so on, for the same terminal/run. Wrong IDs, reordered
or duplicate parts, early tail output, gaps and overflow invalidate this
attachment and require a new checkpoint. They never replay input or query
responses. Checkpoint contents are presentation state, not an opaque Ghostty
model from another version or raw lifetime history. Viewers never answer queries.

Cold agent previews and archived `@snapshot` blobs use a separate `TREADLE2`
envelope, not a wire message. Its header bytes 16..20 name the native model
format as a little-endian u32; 0 still means ghostty-vt 0.8.0. Writers retain 0
while the model format is unchanged so older hosts still accept new snapshots.
Readers keep portable screen/history when the tag differs or model decode fails;
terminal restore logs the reason and rebuilds from VT at the saved grid. Current
host disk checkpoints use `TREADLE-HOST-CHECKPOINT-1` with presentation VT bytes
and metadata, so they require no native-model migration. The native decodes in
engine/retention/presentation fitting are same-process copies.

Exit events carry actual optional code/signal and a typed close reason,
including `closed_when_idle`. The runtime implements the fixed
60-minute no-output orphan close and disk checkpoint. Shortened-timeout runtime
tests also cover output/reconnect cancellation and release of the closed model.

## Discovery and client API

The launcher creates a fresh host directory, a 256-bit credential file and a
private log, then starts the host in a separate Unix session with a cleared
environment. Host directories are 0700; records, credentials and sockets are
0600. The host holds an exclusive incarnation lock and refuses to reopen an
existing manifest. Manifest/process birth information is diagnostic; the
socket UID, credential and echoed machine/host incarnation authenticate control.
Credential comparison uses the cached subtle implementation. Credentials and
launch environments never enter process-list arguments or frame debug output.

Discovery reads manifests without claiming control. Client::connect claims a
new controller epoch and fences the previous server; it is not a passive
health probe. Client commands are serialized on a packet writer task, so
canceling a caller cannot leave a partial frame on a connection that is reused.
The frame reader also owns complete reads. A full or abandoned event consumer
does not block the PTY/model workers; lag requires a fresh checkpoint.

The host serializes per-terminal mutations and snapshot cuts, while unrelated
terminal operations may finish independently. Create/configure/retire operations
and controller takeover use a global barrier. An old connection disconnecting
cannot orphan terminals already taken over by a newer controller.

Creation nonces retain a digest and target. A matching retry returns the same
child, a changed payload fails, and a duplicate command can only look up an
existing creation. Acknowledged nonces stay as small disk tombstones until the
incarnation retires, so a delayed fresh command cannot recreate an acknowledged
child. No active PID is reconstructed from disk after host death.

An attachment streams one checkpoint before its tail; a replacement cancels
the prior subscription for that target. Fitting uses a temporary same-version
model inside the host, discards its events and leaves the live PTY grid intact.
Closed records export their saved screen and actual exit metadata. Exit ACKs
must match the final sequence, release records only after the server's durable
acknowledgement, and permit retire-when-empty only after the last ACK.

The process integration test uses an independent Python V1 implementation and
the actual host executable. It verifies separate sessions, lost create/input
acknowledgements, PID/birth-token/session continuity, passive-grid fitting,
rejected handshakes, actual signal status and acknowledged retirement. It uses
only disposable directories and fake agents.

## Shared retained-history budget

The optional `kind-history-v1` capability adds change C and `read_history`.
The B2 server facade requires it; V1 clients that do not require it can still
negotiate the original core operation set. Read-history requests carry the
terminal/run target, `before` (zero means newest) and 1–1000 lines. Responses
contain plain-text rows, an absolute next `before` cursor and `has_more`;
concurrent output does not shift that cursor. Response framing caps still apply.
Initial presentation checkpoints carry memory history, not the disk archive.

Agent grants are capped at 1 MiB each. Shells and Run tabs share the remaining
64 MiB grant and spill evicted rows to independent zstd records in a private
per-terminal file capped at 100 MiB. The file holds VT and text; paging returns
text. Oldest records are removed first without touching the live model. Records
are scanned on disk, with no growing in-memory index. Exit ACK deletes the
archive after the server durably removes the tab/task association; disconnect
does not delete it. List metadata separates memory/disk bytes and storage errors.

Both host generations share a 64 MiB retained-history allocator in their
machine-private host root. An exclusive file lock protects grants identified by
machine, host, terminal and host process birth identity. A host trims its old
allocation before returning it to the shared pool, and publishes a grant before
using an increase. A generation without a server freezes its live grants;
terminals still start with a zero grant if another generation holds the pool.
Reconnection rebalances fair shares. Unknown process-liveness observations never
reclaim a live grant; confirmed death or a different birth token can do so.

History stores formatted VT and plain text, counting their allocated bytes and
deque storage. Eviction removes the oldest batches and releases excess deque
capacity. Ghostty scrollback is bounded per-read scratch and is cleared after
exporting discarded rows. Both live screens, parser state, modes and images
remain in the authoritative model. Alternate-screen paints use the same history
budget. There is no raw lifetime replay buffer. Exported snapshots and live
socket queues are bounded transport work, not a second retained-history store.

History limits never refuse a terminal or resize/trim its live screens.
Allocator errors retain no new history and are reported while the child stays
live. Closed terminals save their last checkpoint to disk and release their
in-memory history. List observations expose actual retained-history bytes,
per-terminal grants and all current machine grants for measurement.

The measurement helper runs 1, 6 and 24 fake terminals and repeats 24 across two
host generations. It reports exact counted history bytes and per-process RSS
separately, validates successful starts and live screen/mode preservation, and
records the executable hash. RSS includes live models, runtime/allocator overhead,
and scratch allocations; the 64 MiB history cap is not a total-RSS claim.

## Executable publication and retirement

The macOS bundle includes treadle-pty-host with signing identifier
dev.treadle.pty-host. The bundle script signs it before sealing the app and
verifies its signature strictly. Developer fixtures also accept the Rust
linker's ad-hoc host identifier. Publication checks the host's signing
identifier and team against its launcher, including the absent team identifier
in ad-hoc developer builds. Platforms without macOS code signatures retain the digest, build and
private-file checks, with an explicit absent signature in the artifact record.

The launcher copies the verified build into a private staging directory under
run/pty-hosts/bin, checks its signature, SHA-256 and reported build identity,
then publishes bin/<build-id>/treadle-pty-host atomically. The executable and
artifact manifest are read-only. A matching build can reuse an identical copy;
different bytes under that build ID are an error and never overwrite it.

A cache lock spans publication, the startup reference and process creation.
The reference is written before spawning and gains the PID/birth token before
the lock is released. The host records its actual executable identity in its
manifest. It uses the copy's self-contained code and system libraries, so
replacing the source bundle cannot alter a running host's executable or resources.
The cache directory is excluded from host discovery.

Cleanup retains the selected current build and any copy referenced by a live
host, unresolved startup, unknown liveness, unacknowledged terminal record or
unconfirmed retirement. A referenced copy is removed only after the host's
birth identity is confirmed dead, its retirement marker exists and all terminal
records have been acknowledged. Routine cleanup deletes only the known binary
and artifact manifest; unexpected files cause an error. It does not repair a
corrupted cache or infer adoption from a PID.

The packaging probe verifies actual signed copies, source-bundle replacement,
PID/session continuity, tamper rejection, pending startup retention, exit-ACK
retirement and retention of unacknowledged exits after host shutdown. The
fixture bundle uses ad-hoc signing; production certificate/notarization policy
continues to follow the existing macOS bundle workflow.
