# Remote v1 shared fixtures

These fixtures freeze the [Remote v1 contract](../contract.md#remote-v1) for D2
(daemon), M2 (Mac settings) and I5 (Swift), alongside the existing mobile features.
All machines, projects, prompts, credentials, revisions and output here are
synthetic. Nothing in this directory proves a running listener, phone connection,
adapter support or SwiftTerm rendering.
Content validation evidence is recorded in [VALIDATION.md](VALIDATION.md).

Attention fields are optional additions to v1: `RemoteNeed.since` is Unix ms
from the daemon's first observation of that need identity, and
`RemoteTask.unseen` distinguishes current attention from what the human has
seen. The snapshots and need catalog include both present and missing fields
for compatibility with older daemons. False is an acknowledged identity;
true is new attention. Reading a snapshot never acknowledges it.

Start with [fixture-manifest.json](fixture-manifest.json). It gives the protocol
version, fixed clock origin, identities and every data asset's byte count and
SHA-256. Paths in the index
and scenario references are relative to this directory. Never read `.vt` as
Unicode text or normalize its line endings. No network, token generation,
timestamps from the test host, live projects or signing capabilities are needed.

The transport examples use `https://100.101.102.103:57420`. The QR pin is
`AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA`, a synthetic SHA-256 value (32
zero bytes encoded as unpadded base64url), not a certificate for a live Mac.
The daemon generates its own P-256 certificate. A phone verifies the leaf SPKI
pin before sending the first pairing secret and on every HTTPS/WSS connection.
`RemoteSettings.origin` and `tailscale_address` are observed, read-only fields;
PATCH accepts only `enabled` and `port`. The fixture admin cases include every
availability state, a failed pinned self-probe and a rejected origin edit.

## Loading the data

| Shape | How to consume it |
| --- | --- |
| `RemoteSession`, `RemoteSnapshot`, `RemoteNeed[]`, `RemoteEvent`, `RemoteEvent[]`, `AttentionEvent[]`, `TerminalScreen`, `RemotePlan` | Decode the whole JSON document directly as that wire payload or array. A snapshot file is the HTTP response body, without a test wrapper. |
| `exchange_cases` | Decode `fixture_version` and `cases`. Each case has a name, precondition, request, response, and optional effects. Pass only `request.body` to the wire encoder, and decode only `response.body` with the endpoint model. |
| `event_scenarios`, `terminal_scenarios` | Test instructions with file references and expected reducer/parser/control effects; these are not protocol messages. |
| `RemoteActionLog` JSONL | Decode one record per newline; offsets count raw UTF-8 file bytes, including newlines. |
| VT bytes | Feed raw bytes to a fresh terminal initialized to the scenario size. The SHA-256 in the scenario detects accidental edits. |
| `workspace_status_cases` | Decode each case's `workspace_status` as the canonical payload. `needs_you` and `merge_icon` assert the shared presentation helpers. |

Exchange `response.headers` asserts a subset of headers, not the entire HTTP
response. A request's `upgrade:"websocket"` tells a test transport to construct
the normal WS handshake; HTTP 101 has no JSON body. Its `effects.stream_protocol`
describes the subsequent stream. `request.body_generator` means exactly `count`
repetitions of the single ASCII character; it avoids committing a huge request
just to test the body cap. It is test metadata, never a wire property. Effects,
preconditions, file references and names are also test metadata.

Unless explicitly described as an ordered sequence, cases reset independently.
They can reuse request IDs because they do not share a cache. Pairing's happy
exchanges are ordered, with the fixed times in their preconditions. The admin
and error cases reset independently. The dedup cases share one cache until the
explicit restart/eviction. Test transports must not retry a mutation merely
because its example result is pending, failed, unverified or unknown.

| Assets | Coverage |
| --- | --- |
| `snapshots/` | All-open baseline, narrowed project, verified empty machine. Alpha and Beta both contain `root` and `t42`; Alpha's host inherits guest `t43`'s single need. Saved `t50` has a preview without a live PTY. |
| `needs/catalog.json` | Every need kind, exact permission labels and opaque selection IDs. Unsupported dialogs have only Open terminal with action null. The synthetic adapter's labels are not a claim about any current agent's dialog. |
| `actions/dispatch.json`, `actions/tell-outcomes.json` | All nine named actions, review changes with step/evidence references, prompt-specific text answer and all six tell delivery states. |
| `actions/dedup.json` | Pending/complete lookup and duplicates, changed body using the same ID, restart/eviction requiring refresh. |
| `pairing/` | Off/enable/probe/readiness, QR, one-request credential response, local qr/paired device status, reuse refusal, pairing audit, device list/revoke, cancel and disable. |
| `errors/` | Every frozen error code/status, 409 current context for all nine actions, HTTP/WS auth, tenant routing and local-only/relay rejection. Error conditions may require the test setup described in precondition. |
| `events/` | Every event type, complete replacements, every removal entity, duplicate reduction, empty filtered change, all gap reasons, heartbeat and baseline alert suppression. |
| `logs/` | Running/failed/settled/removed-worktree reads, byte offsets, replacement/truncation reset, plain append-only secret-free action records and local audit read. |
| `terminal/` | Synthetic export with color/Unicode/cursor/paste mode, query suppression, split UTF-8 output, keys/paste bytes, Type/Mac typing/idle release, resize clamps and saved-terminal watch. |
| `status/merge-attention.json` | Agent rows/tabs use `agents[].status` (each agent's own state). Active conflict resolution is ordinary work with no separate resolving label, by design per the user (lead-approved); unattended merge needs belong to the workspace. The branch icon changes to a merge icon only after landing. |
| `plans/` | Two rendered Markdown documents with one inspected task context; missing, per-document and total size errors; closed-project and stale-decision exchanges. |

The sample VT tests basic portable sequences; it is not an exhaustive Ghostty
export conformance recording. D1/I3 must additionally test real captured exports,
alternate-screen/reconnect behavior and parser-query suppression in their
implementations. The reducer treats response records as complete replacements,
keeps project-qualified identity and does not derive workspace status itself.

## Phone screen to handler map

Existing symbols below are implementation anchors in the current source. Names
marked **addition** describe the responsibility D1 must implement, not existing
code. Reuse canonical handlers behind the new guards; do not create a second
review policy or merge queue.

| Screen / destination | Contract and handler |
| --- | --- |
| Pair / Mac connection / Forget Mac | `remote::admin_inner` handles local settings, QR/device status and revocation; `remote::bootstrap` handles one-request remote pairing, and `remote::remote_inner` provides session identity/capabilities. Mac Remote access settings uses only the local management routes. Forget Mac deletes the phone Keychain item. |
| Tailscale connection / TLS identity / Verify | `remote::transport::{find_cli,status_address,refresh,apply_address}` discovers and watches the Tailscale IPv4, binds only that address and filters peers before TLS. `transport::Identity` persists the private P-256 key/certificate and SPKI pin. `remote::complete_probe` and `transport::https_probe` connect to the advertised origin with pin-only trust. Address loss stops the listener; a changed address, port or key revokes credentials before the new identity is advertised. |
| Needs you / answer detail | **Addition** `remote::snapshot` projects `daemon::workspace_status` and the adapter-owned need catalog; `remote::events` replaces/removes records. **Addition** `remote::answer_need` revalidates the actual prompt before calling terminal input or guarded `daemon::tell::tell`. Route inherited needs to `source_task`, not the host. |
| Board / workspace / Steps / Changes | **Addition** snapshot/events hub supplies project/task summaries. Existing `daemon::get_task`, `get_report`, `get_diff_options`, `workspace_files::get_file` and `terminals::get_evidence` provide lazy detail. Their remote wrappers add context/size limits and preserve confinement. |
| Plan / Review detail | Plan reads use `GET /api/tasks/:id/plan` through `remote::details`, returning bounded documents and `task.remote_context` from one snapshot. Decisions use `daemon::plans::approve_with_agent`, `plans::send_back` and human verdict branch of `daemon::request_review`, through `remote::actions` with plan/work/tree revisions. |
| Merge / preview / check log | Existing `daemon::merges::queue::{status,get_record}`, `merges::preview::preview`, `merges::check_position` and canonical workspace status. **Addition** `remote::read_log` resolves retained task-owned check/merge bytes; no local path is a phone URL. |
| Terminal / preview / Watch / Type | Existing `terminals::{get_terminals,get_screen}`, `daemon::{term_ws,shell_ws}`, `terminals::{send_input,key_bytes,write_checked}` and existing wake/input FIFO. **Addition** `remote::terminal_control` guards human input/resize and publishes controller metadata without generations. |
| Foreground notification tap | **Addition** `remote::AttentionSink` emits `AttentionEvent`; decode target, connect and refresh. No background/APNs registration; relay capability remains false. |

## Dangerous action to handler map

All task actions use POST `/api/remote/v1/actions`, with the expected fields in
the contract's action table. Every case must exercise both canonical policy and
the precondition guard. A 409 changes no input, verdict or queue authorization.

| Authorization | Named action / implementation anchor |
| --- | --- |
| Answer a permission/selection or supported text prompt | `answer_need` -> **addition** adapter-owned `remote::answer_need`; re-read screen/run/need/catalog. `Open terminal` only navigates. |
| Send a reply/message, including Send now | `tell` -> `daemon::tell::tell`; preserve delivered/steered/queued/held/unverified/failed and retain uncertain drafts. |
| Approve plan and start work | `plan_approve` -> `daemon::plans::approve_with_agent`. |
| Send plan feedback | `plan_send_back` -> `daemon::plans::send_back`, nonblank note. |
| Approve or request review changes | `review_verdict` -> human `daemon::request_review`; validate tree/work revision and same-task step/evidence references. |
| Merge inspected owner branch | `merge` -> `daemon::merges::queue::enqueue_one`, when_ready false. |
| Authorize unfinished work to merge later | `merge_when_ready` -> same enqueue, when_ready true; the confirmation discloses future commits/readiness policy. |
| Cancel a merge authorization | `cancel` -> `daemon::merges::queue::cancel`, not agent kill. Show canonical pending/in-flight outcome. |
| Retry a held/conflicted/failed merge | `retry` -> same canonical enqueue after a fresh preview; no force or automatic retry loop. |
| Settle after landing | Explicit `settle:true` on merge/merge_when_ready/retry -> existing queue settlement; never implied by review pass. |
| Type, accessory keys, raw text, multiline paste, resize | **Addition** terminal controller guard -> existing terminal input/resize and wake path. Type takes control; Mac human input takes it back; multiline paste requires deliberate confirmation. No reconnect replay. |
| Enable/disable access, create/cancel QR, revoke device | Local-only `remote::admin_inner` and `remote::complete_probe`. Verify observed readiness before pairing; persist revocation before returning and close affected streams. These actions have no phone administration route. |

Raw terminal input is not in the action outcome cache and can execute commands;
its label is Sent on transport acceptance. A lost action result requires state
refresh and another deliberate authorization. The append-only action log does
not recover outcomes or guarantee exactly-once execution across daemon restarts.
