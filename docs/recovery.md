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

## Durable state and recovery

Back up the session and knowledge files, legacy API index, and all sibling
`.lanes`, `.receipts`, `.admin-receipts` and `.keys` directories together while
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

For retained keyed administrative routes a durable reservation precedes the
handler. A completed record replays the original status, headers and bytes.
A crash with only a reservation returns `unresolved_effect`. Administrative
replay records do not make separate storage systems transactional.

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

The reference runner acquires a Linux abstract socket lease, restores job
and helper claims before serving, and persists each child key, payload and
run ID before advancing. Legacy children with run IDs are read directly.
Open children settle before plugin recovery. Plugins retain intent generation,
authorization, accounting and stop policy. A missing plugin cannot silently
substitute another implementation.

Fleet entries carry a projection revision, tick and section observations with
source, local observation time, dirty time, section revision and last known
tick. Revisions are local to an account cache. Compare ticks within a section.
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
original confirmed child. The independent lane benchmark reports local
latencies and bytes for 100 sessions. These measurements depend on the
filesystem and build profile.


The 100-account reconnect test uses an injected transport and short batch
intervals. It starts two callers for every account, closes every connection,
and delivers retired frames after recovery. It checks one login per account
per connection generation and unchanged location, cargo and wallet.

Sample local debug run with synthetic data

| Scenario | Observation |
| --- | --- |
| 64 keyed callers and two handler changes | 1 admission, 0 HTTP interruptions, 29 ms |
| Compiled job recovery with two lost HTTP attempts | 9 upstream frames, 1 mutation, 1 socket, 716 ms |
| 100 accounts reconnecting after maintenance | 200 total login frames including startup, 0 extra sockets, 118 ms |
| 100 independent sessions with 6.25 MiB of cold records | 200 commits, 140,600 bytes of lane heads, 216 µs p95 per pair |

These are single-run observations. The reconnect test uses a 10 ms batch
interval and the job drill injects a 400 ms delayed receipt. Production
recovery depends on the server, configured pacing and available evidence.
