# Running a recoverable host

## Ownership and upgrades

Run a single transport owner per account set. The binary obtains an exclusive
`OwnerLease` next to the configured session file before constructing the SDK.
Use a local filesystem with working advisory locks, atomic rename and directory
sync. Two independent data directories cannot exclude each other. Keep state
and receipt directories private to the host user.

An embedding host can acquire the lease itself or supply equivalent lifetime
exclusion. Construct one `ApiOwner::new` around the existing `Arc<PrayerSdk>`.
If the host has already assembled the HTTP core, pass it and the same SDK to
`ApiOwner::with_core`. Expose `owner.router()` once. Call `owner.restore()` once, or use
`owner.initialize(future)` when the embedding host owns restoration and
worker startup. Keep the listener, SDK, admissions index, request locks and
workers alive across compatible changes.

`/health` reports process liveness. `/ready` reports host restoration and the
serving revision, including the owner UUID. Failed initialization leaves
admission closed. Check the selected bot's connection separately. During
maintenance one disconnected account need not stop the others.

For a compatible upgrade, capture `owner.revision()`, then call
`owner.replace(&expected, name, HANDLER_SCHEMA, budget, prepare)`. The trusted
factory wraps the supplied router. Build code outside the owner and supply a
nonblocking, cancellation-safe preparation future. During preparation only
the health probe can reach the core. A failed probe, elapsed budget, schema
mismatch or obsolete revision leaves the serving generation unchanged.
Requests already admitted retain their router. New requests see the published
revision immediately, without a tick boundary or socket handoff. The response
headers identify the generation and revision.

Rollback prepares the previous handler against the current revision and
publishes a higher generation. The reference supervisor uses the same rule
for `replaceTurn`. Existing child payloads stay pinned. The host supplies
trusted handler code and decides when to call these hooks. There is no
remote code loader. Replacing the transport binary itself requires stopping
admission, draining work, shutting down the SDK and releasing the lease before
starting the successor. That path reconnects. Never restore a pre-cutover
snapshot over newer admissions.

### Selecting a local revision

On Unix, set `PRAYER_LOCAL_PROFILE` to a host-owned file before starting
the API. Write `1 compact` and send SIGHUP to the owner process. A successful
`GET /api/v1/meta` with `Prefer: return=minimal` now returns 204 without a
body. Other metadata requests retain their usual response. Write
`2 standard` and signal again to restore the previous behavior as generation
3. Read the current generation from `/ready` before each change.

For the reference server, set `PRAYER_LOCAL_JOB_PROFILE` to a separate file.
Use `1 patient` then `2 standard` with SIGHUP on that process. Patient turns
poll every two seconds and standard turns every 500 ms. Each script or plugin
action records its policy before submission. A running child keeps its
interval across changes and restart. The next child of the same job can use
the newly selected policy. Both selectors accept only compiled choices and
an expected generation. Generations start at one per owner lifetime.

## Durable state and recovery

Back up the session and knowledge files, legacy API index, and all sibling
`.lanes`, `.receipts`, `.admin-receipts`, `.aliases` and `.keys` directories together while
quiescent. Keep the reference job file with that backup. Existing session and
API index files remain readable. Per-session lane files supersede legacy
entries. Each new API binding and displaced execution has a separate record.
Receipt history has no automatic expiry. Monitor disk space and retain
history while any key may recur. Older binaries that only understand the
legacy files cannot safely take over these directories.

Use a stable bot ID and a unique key per business intent. Save the key and
original payload before submission. Embedded Rust callers can use
`BotHandle::start_keyed_actions` and `BotHandle::start_keyed_script`. A retry with a different payload conflicts.
The action lane is checkpointed before key publication, and publication
precedes scheduling. An interrupted empty reservation becomes a failed run
without dispatch. A script stores its key and source with the execution before
its runner starts. A dropped HTTP caller does not cancel an accepted run.
After a client restart, use the existing run ID or call `reattachActions` or
`reattachScript` with the original key and payload. Python exposes
`reattach_actions` and `reattach_script`. Generated keys cover retries within
one call. Explicit keys are necessary for caller crash recovery.

Legacy v1 indexes may contain names. The host checks original run ownership
across the restored roster. A canonical ID takes precedence over a matching
display name. Missing or multiple owners, reassigned names and conflicting
records block admission. New alias submissions bind the normalized name to
its owner before scheduling. The authenticated action and script receipt
GETs use the same resolution. Use the canonical ID when a name changes.
A null receipt gives no authority to submit another command. Preserve old
indexes even after successful retry.

For recovery that may cancel or credit a child, use the authenticated HTTP
`QUERY` method on the same action or script receipt path. Send the original
`Idempotency-Key` and the same JSON body as admission. The server deserializes
the typed request with the admission defaults and compares the persisted
fingerprint without scheduling work. It returns a run ID with
`intentVerified: true` only on a match. A mismatch returns 409. A missing
run, unavailable method, missing authentication or unverified response
retains the claim. Do not substitute a GET or a submission. Proxies must
forward QUERY with its body and authorization header. The OpenAPI 3.1
document describes the standard GET endpoint. The TypeScript SDK supplies
the additional method through `lookupRun`.

The owner checks the index, session lanes, receipts and administrative
checkpoint before initialization and on readiness probes. Checks include
directory write access and scale with retained history. Startup preserves a
disconnected session's runner until attachment with matching identity and
checkpoint. Superseded or held queues cannot resume this way. Use Tokio's
multithread runtime so synchronous checkpoints can yield the worker to
other lanes. Single-thread runtimes still block during filesystem commits.

A mutation is fenced before transport dispatch. The request UUID correlates
native evidence. SpaceMolt does not promise deduplication of a new command
using that UUID. A crash between the fence and send can therefore leave a
hold even if nothing happened. Uncertain results never authorize resubmission.
The host can promote a final, matching normal transfer using a validated native
receipt. A confirmed refusal is distinct from missing proof. Partial batches,
interrupts, unsupported results, missing evidence and conflicts stay unresolved
when safe completion cannot be established. A durable hold blocks further
mutations on the affected account. Inspect the original receipt and reconcile
with authoritative evidence before releasing custody or making a new intent.
Balances and prose alone cannot establish which command took effect.

Confirmation checks the typed intent, operation, endpoints, subject and
quantities. Supported proof includes personal and faction item movements,
faction credits, player gifts with exact station, source and recipient, and
complete bulk results with a target and one successful line per requested
item. Unsupported shapes, ambiguous all-cargo transfers and contradictory
proof stay on hold. Refusal requires a recognized rejection code.

A one-line item list uses scalar evidence. An action result can include
typed player, ship, cargo and credit changes beside its details. Conflicting
balances, identities or pending/error fields invalidate proof. Only the
live buy planner can consume a confirmed withdrawal after conflicting
orders are cancelled. It buys any remainder separately. A late withdrawal
alone cannot complete an interrupted buy.

Administrative writes and reads share a gate. A checksummed `admin.json`
checkpoint contains the movement ledger, active claims, reservation order,
virtual orders and recorded HTTP outcomes. The owner syncs a temporary
file, renames it and syncs the directory before returning success.
Restart restores the ledger together with its outcomes. A failed commit
closes the gate until recovery. Legacy receipt-only records return
`unresolved_effect` because the response alone cannot restore missing claims.
This file grows with retained administrative outcomes. Use a single
administrative writer and retain the complete directory.

## Consumers

Use `progress.reason`, `disposition`, `requestId`, `actionId`, `actionIndex`,
`operation`, `tick`, `upstreamCode` and `interrupt` for monitoring. `transfer`
describes the intent. `nativeSuccess` reports the validated native result.
An unresolved disposition takes precedence over a terminal local failure.
Read the same run again after a late receipt. Status callbacks coalesce
unchanged observations. Retryable transport failures use bounded backoff on
reads and keyed admissions. Cancellation, registration and overrides never
enter the submission retry loop. For long-lived jobs, TypeScript
`followRecovery` and Python wait option `follow_recovery` keep following
recoverable transfers with capped polling intervals. Use an abort signal or
cancel the waiting task to stop observing.

The default startup budget is 120 seconds. TypeScript accepts
`startupTimeoutMs` and an abort signal. Python accepts `startup_timeout`
in seconds and propagates task cancellation. The reference host allows
150 seconds for metadata within a 180-second connection and roster budget.
For authenticated lookup, configure the reference process with
`PRAYER_CLIENT_API_TOKEN` for its trusted API origin. This must match the
host's `PRAYER_API_TOKEN`.

### Job store ownership

The reference server supports Linux, macOS and Windows with Node's built-in
SQLite. Other platforms fail before admission. Use a trusted local directory
with SQLite locking and atomic same-directory replacement. Network mounts and
independent copies of state do not provide a shared owner.

`await store.claim()` resolves the snapshot or its existing parent to a real
path, holds an exclusive SQLite transaction on the adjacent `.lease.sqlite`
file, then loads the JSON checkpoint. The sidecar contains no job records.
Directory aliases and existing file symlinks resolve to the same target.
Hard-linked snapshots and linked sidecars are rejected. Keep paths stable
and reserve the sidecar for SQLite. Never remove it, replace it, retarget
links or move the directory while a host may be running.

Simultaneous SQLite lock upgrades can both report busy. Each contender
closes its failed connection before retrying with jitter. Six attempts
request at most 119 ms of delay in total.
Only SQLite busy errors are retried. A held lease never expires.
Process exit releases the OS lock. For an orderly handoff, quiesce work
and await `store.close()` to drain writes before
claiming with a new store. Writes require ownership.

Linux also holds the previous abstract socket names for the configured and
resolved paths. Stop older hosts before upgrading, especially if they use
other aliases. SIGHUP profile changes are Unix-only.

Each save writes a unique temporary file, syncs and closes it, then renames
it over the snapshot. File sync and rename failures always propagate. Linux
requires directory sync. macOS tolerates only EINVAL or ENOTSUP from the
directory sync itself. Windows Node cannot open a syncable directory, so
the rename has no directory flush there. Process crash recovery does not
guarantee that the latest rename survives a power loss.

The reference runner restores job
and helper claims before serving, and persists each child key, payload and
run ID before advancing. Legacy children with run IDs are read directly.
Open children settle before plugin recovery. Plugins retain intent generation,
authorization, accounting and stop policy. A missing plugin cannot silently
substitute another implementation. An owner change interrupts the job.
Outstanding children can still settle by read-only lookup. A replacement
plugin or built-in cannot resume the original job.

The runner resolves names to stable IDs and persists the roster used by
the job, including potential helpers. A canonical ID wins over a name.
Legacy names require a stored owner binding or a matching original run
under the resolved ID. Unknown, reassigned or ambiguous identities block
restoration before admission. Restore the correct roster and checkpoint
before restarting. Retain the original keys even if the old key contains
a name.

The fuel watcher starts after lease acquisition and restoration. It skips
claimed accounts and submits a keyed navigation and refuel job on the
normal lane. It never interrupts another job. The stored trip survives
a lost response and restart. A settled trip suppresses another dispatch
until a fuel observation reaches the threshold. Unresolved trips retain
the bot claim.

Use `context.execute(botId, actions, { idempotencyKey })` for plugin actions.
Reuse the logical step key and exact payload on resume. Unkeyed calls get
durable per-job sequence keys. After interruption the child settles and
the job requires an explicit continuation. A failed child prevents new work
while active siblings settle. Immediate stop persists the stop mode, looks
up the original ID and sends cancellation only for a running child. A lost
cancellation reply leads to status reads. A stopped job never recreates
a missing child. Missing receipts and uncertain effects retain their claims.

Fleet entries carry a projection revision, tick and section observations with
source, local observation time, dirty time, section revision and last known
tick. Revisions are local to an account cache. Compare ticks within a section
and connection generation. Reconnect invalidates old watermarks. Delayed
full replies can refresh unrelated sections while preserving newer pushes.
A field patch preserves a prior dirty marker. Both storage query and
projection check station and family. Faction storage must also match
the authenticated faction. Logout and login invalidate storage views
and outstanding reads from earlier authentication generations. A stale
or mismatched player read leaves wallet reconciliation pending.

Nearby presence is a separate observation stream. Its tick and roster can
advance while an earlier movement or location read is in flight. The bridge
updates the displayed roster without moving the location watermark. A change
of system or POI discards the old roster. Market and observation queries
capture socket, login, movement and request generations. A different scope,
a newer subscription or an intervening update prevents an old answer from
seeding the cache. Numeric refuel ticks order fuel changes and are removed
from the strict typed payload. Raw listeners retain the original envelope.
A missing upstream tick conveys no ordering guarantee. Socket epochs reject
retired callbacks. Lean reads respect intervening section changes, and storage
reads are scoped by owner and station. Conditional world versions are equality
tokens. An aggregate read is not a global transaction across accounts.

## Synthetic verification

From a checkout with dependencies installed, build the clients and run the
assembled loopback drill. It uses an injected socket, an ephemeral HTTP
listener and temporary state. It needs no game login.

```sh
(cd prayer-sdk-ts && npm run build)
(cd reference-client-ts && node_modules/.bin/tsc -p tsconfig.server.json)
cargo test --workspace --lib compiled_recovery_drill -- --ignored --nocapture
cargo test --workspace --lib -- revision_swap hundred_independent restart_at_dispatch delayed_native --nocapture
cargo test --workspace -- --include-ignored
(cd prayer-sdk-ts && npm test)
(cd prayer-sdk-py && python -m pytest)
(cd reference-client-ts && npm test)
```

The drill injects loss before and after admission, restores an original job,
changes handlers twice with a transfer in flight and delays the native result
past the socket deadline. It asserts one transport, one mutation and the
original confirmed child. It also checks typed receipt defaults and
conflicts, then measures polling on two one-tick children of the same
running plugin. The rollback is selected while the first child is active.
The independent lane benchmark reports local
latencies and bytes for 100 sessions. These measurements depend on the
filesystem and build profile.


The 100-account reconnect test uses an injected transport and short batch
intervals. It starts two callers for every account, closes every connection,
and delivers retired frames after recovery. It checks one login per account
per connection generation and unchanged location, cargo and wallet.

Sample local debug run with synthetic data

| Scenario | Observation |
| --- | --- |
| 64 keyed callers and two handler changes | 1 admission, 0 HTTP interruptions, 76 ms |
| Compiled recovery and two further job turns | 65 upstream frames, 1 mutation, 1 socket, 23.49 s |
| Polling before and after rollback | 6 polls at 2,009 ms median, then 21 at 502 ms median |
| 100 accounts reconnecting after maintenance | 200 total login frames including startup, 0 extra sockets, 119 ms |
| 100 independent sessions with 6.25 MiB of cold records | 200 commits, 140,600 bytes of lane heads, 35 ms p95 per pair |
| Four delayed 300 ms syncs on two workers | 40 ms timer fired in 41 ms |

These are single-run observations. The reconnect test uses a 10 ms batch
interval and the job drill injects a 400 ms delayed receipt. Production
recovery depends on the server, configured pacing and available evidence.
