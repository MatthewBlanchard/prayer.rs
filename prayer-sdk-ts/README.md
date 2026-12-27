# `@prayer/sdk`

The high-level TypeScript SDK for Prayer. This package is currently an alpha,
source/tarball distribution; it is not yet published to a public npm registry.

## Install

Build and pack the repository checkout, then install the resulting artifact:

```sh
cd prayer-sdk-ts
npm ci
npm run build
npm pack
npm install /path/to/prayer-sdk-0.1.0-alpha.0.tgz
```

Node.js 22 or newer and npm 10 or 11 are supported. The package is ESM and
uses the standard Fetch, AbortSignal, and Web Crypto APIs available in modern
browsers.

## Quick start

```ts
import { Prayer, wait } from "@prayer/sdk";

const prayer = await Prayer.connect({
  baseUrl: "http://127.0.0.1:7777",
  token: "your-bearer-token",
});
const [summary] = await prayer.bots();
if (!summary) throw new Error("No bots are connected");

const bot = await prayer.bot(summary.botId);
const state = await bot.state(); // immutable, cache-aware aggregate state
console.log(state.id);

const run = await bot.startActions(wait(1));
console.log(run.id);
const terminal = await run.wait({
  onStatus: (snapshot) => console.log(snapshot.status),
});

switch (terminal.status) {
  case "succeeded": console.log("done"); break;
  case "failed": console.error(terminal.outcome.message); break;
  case "cancelled": console.log(terminal.outcome.reason); break;
  case "halted": console.log(terminal.outcome.reason); break;
}

await bot.halt("application shutdown");
```

`Prayer.state()` conditionally refreshes changed domains and returns a deeply
frozen snapshot. Select bots by stable bot id whenever it is available.

## Runs, cancellation, and recovery

Use `startActions(action)` or `startActions([action, ...])` for typed actions.
Handles expose `id`, the current `snapshot`, `status()`, `wait()`, `cancel()`,
and an `errorMessage` convenience over structured terminal outcomes.

Recover after restart with `bot.actionRun(runId)`.
`wait()` returns every terminal status rather than throwing for a run-level
failure. Network and HTTP failures still throw structured SDK errors.

```ts
const run = await bot.startActions(wait(1));
await run.cancel("operator request");
```

## Connection and errors

`Prayer.connect` accepts `baseUrl`, bearer `token`, caller `headers`, a custom
`fetch`, and a default `timeoutMs`. Every request/wait accepts a caller abort
`signal` and timeout override.

```ts
import {
  PrayerAbortError,
  PrayerApiError,
  PrayerCompatibilityError,
  PrayerNotFoundError,
  PrayerTimeoutError,
  isRetryableError,
} from "@prayer/sdk";

async function inspectQueue(): Promise<void> {
  try {
    await bot.queue();
  } catch (error) {
    if (error instanceof PrayerAbortError) return;
    if (error instanceof PrayerTimeoutError || isRetryableError(error)) {
      // Retry according to error.retryAfterMs when supplied.
    } else if (error instanceof PrayerNotFoundError) {
      // Refresh bot selection.
    } else if (error instanceof PrayerCompatibilityError) {
      // Upgrade the SDK or use a compatible Prayer API major version.
    } else if (error instanceof PrayerApiError) {
      console.error(error.code, error.requestId, error.details);
    } else throw error;
  }
}
```

Common troubleshooting: `PrayerConnectionError` means the API is unreachable;
`PrayerCompatibilityError` means its major version is unsupported;
`PrayerNotFoundError` means the selector/run no longer exists;
`LaneBusyError` means another run owns the bot lane; and
`PrayerAuthenticationError` means the bearer token is absent or unauthorized.

## Advanced API

Ordinary workflows should use the root facade. The complete generated HTTP
client and wire contracts remain explicit escape hatches:

```ts
import { PrayerApi } from "@prayer/sdk/api";
import type { StateResponse } from "@prayer/sdk/types";
```

Connected facades expose the configured generated client as
`prayer.advanced.api`; the subpath export is available for custom transports.

The alpha package may make breaking convenience/API changes between releases.
The generated HTTP contracts target Prayer API major version 1. Root exports,
the `/api` and `/types` subpaths, serialized actions, and run contracts become
semver-governed when the package leaves alpha.

### Job helpers

Use `queueFacts(await bot.queue())` to distinguish an explicitly idle scheduler
from incomplete telemetry. A snapshot does not reserve a bot.

`readHistory` takes a one-based page reader and a completion predicate.
`historyBetween` uses inclusive Unix millisecond bounds on newest-first ISO
timestamps. Incomplete evidence returns undefined.

### Directed wormhole routes

Clients that support wormhole travel can pass `{ wormholes: true }` to
`route`, `routes`, and `quoteFuelRoutes`. The default uses regular jumps only.
For each zero-based hop index `i`, check `route.entrances?.[i]`. When present,
travel to that entrance in the departure system, recheck the current chart,
then use `jumpWormhole(entranceId)` and verify arrival at `route.hops[i]`.
Replan if the entrance or destination changes. Other hops use normal jumps.

A crossing counts as one jump. Fuel quotes also budget one local move when
approaching the entrance, unless already there. Use `safe: false` to select
a route by movement cost without the additional stronghold penalty.

### Pathfinder navigation

Use `actions.pathfinder(degrees)` with an integer from 0 through 359.
This sends a jump with an explicit `bearing:<degrees>` target. Launch
requires an installed drive and fuel for two maneuvers at five times
the estimated lane burn each. The action finishes on acknowledgement.
Monitor the bot location's `transit_type`, `transit_bearing`, `transit_x`
and `transit_y`. There is no arrival deadline. Issue another bearing
during drift to redirect. A reversal adds 180 degrees modulo 360.
Confirm the live heading before retrying a timed-out request.

### Run a docked observer

Use one connected, docked bot, its stable player ID, and station **base IDs** from
the map. These readers share the bot's existing game connection. No second login
or action job is needed.

```ts
const signal = new AbortController().signal; // retain the controller to stop
const books = new Map();
let epoch = "";
async function markets() {
  for await (const change of prayer.watchMarkets(botId, baseIds, { signal, followRecovery: true })) {
    if (epoch !== change.epoch) { books.clear(); epoch = change.epoch; }
    for (const book of change.books) books.set(book.baseId, book);
    console.log(books.size, change.pending, change.failed);
  }
}
async function freight() {
  for await (const page of prayer.watchFreight(botId, { signal })) {
    console.log(page.added.map(row => row.contract.id));
  }
}
const passengers = await prayer.passengerBoard(botId, baseIds[0], { signal });
await Promise.all([markets(), freight()]);
```

The first reader gradually subscribes to charted public books. Each returned
book replaces that station in full, including when it empties. Tick zero
denotes a baseline without a server tick. Quiet responses are heartbeats.
Fuel, private orders and restricted items may be absent. The host shares
subscriptions for the lifetime of the docked session. Stopping a reader
stops its HTTP requests. Undocking or disconnecting invalidates the books.
On the same host, docked station watchers reuse seeded books automatically.
`sharedBases` lists the requested bases currently serving those watchers.
A lost observer invalidates its books immediately. The station watcher
resubscribes locally on its next refresh if coverage is still missing.
Fresh depth checks still run as the eligible pilot docked at the station.
Keep reading after a reconnect to seed again. HTTP clients use
`POST /api/v1/markets/feed` with `botId`, `baseIds`, `epoch`, `cursor` and
`waitMs` (up to 15000). Start with an empty epoch and cursor zero. Reset
both when changing the list.

Freight and passenger boards are queries. Freight reads the oldest-first
board in full initially and every 90 seconds, checking the newest page
roughly every ten seconds in between. The first batch counts as added.
Page movements can hide short-lived listings and older listings may have
closed. Recheck availability and personal eligibility before accepting.
Passenger reads return one charted station per call.
