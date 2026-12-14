# prayer-api

`prayer-api` exposes the embedded `prayer-sdk` runtime as an Axum HTTP service.
Its versioned API supports bot discovery and registration, state and route
queries, queued typed-action and PrayerLang runs, overrides, cancellation, and
administrative virtual-market, crafting, and inventory-movement resources.

## Run locally

Set a SpaceMolt Clerk key and start the server from the repository root:

```console
export SPACEMOLT_CLERK_API_KEY="..."
cargo run -p prayer-api
```

The default listener is `127.0.0.1:7777`. Verify it with:

```console
curl http://127.0.0.1:7777/health
curl http://127.0.0.1:7777/api/v1/meta
```

Important configuration:

- `PRAYER_RS_BIND` changes the listener address. A non-loopback address requires
  `PRAYER_API_TOKEN`.
- `PRAYER_API_TOKEN` enables `Authorization: Bearer <token>` authentication on
  `/api/v1` routes.
- `PRAYER_SPACEMOLT_BASE_URL` changes the upstream origin.
- `PRAYER_KNOWLEDGE_STATE_PATH`, `PRAYER_SESSION_STATE_PATH`, and
  `PRAYER_V1_IDEMPOTENCY_PATH` override durable state locations.
- `RUST_LOG` controls tracing output.

Mutating administrative routes require an `Idempotency-Key` header. Action and
script run creation also persists idempotency records for safe retries.

## API contract

The service builds an OpenAPI 3.1 document directly from its maintained route
and schema definitions. Regenerate the committed document with:

```console
cargo run -p prayer-api --bin generate-openapi
```

Pass a path as the final argument to write somewhere other than
`prayer-api/openapi/prayer-v1.json`.

## Development

```console
cargo test -p prayer-api
cargo check -p prayer-api
```

Handlers adapt HTTP contracts to `PrayerSdk`/`PrayerAdministration`; they do not
call SpaceMolt session transport directly.

## Look up an action submission

Send `GET /api/v1/bots/{botId}/action-run-receipt` with
`Authorization: Bearer <token>` and a single `Idempotency-Key` header containing
the original action submission key. This route requires a configured
`PRAYER_API_TOKEN` even on loopback. Missing, blank, repeated or non-ASCII
key headers return HTTP 422.

A successful response uses `Cache-Control: no-store` and
contains `botId` and `runId`. A null run ID means no matching action record
is visible to this API process. Submission can precede persistence, so a miss
never authorizes replay. Use the action-run status endpoint to verify the
outcome of a known run.

## Fuel and route planning

`GET /api/v1/fleet/fuel` reads cached fuel percentages and connection status.
`POST /api/v1/routes/fuel` accepts a pilot ID and up to 2,048 lanes.

```json
{"pilot":"sample","lanes":[{"from":"station_a","to":"station_b"}]}
```

Each result has an `approach` leg from the pilot to the pickup and a `loaded`
leg from pickup to destination. Both return `jumps`, proposed refueling
`stops`, and estimated `arrivalFuel`. A missing or infeasible lane returns
`null` at its original index. A quote assumes a full tank after each stop.
It never purchases fuel, reserves stock, or submits actions.

For a fixed itinerary, submit a `direct_go` action with the destination
`poi`, an ordered `systems` array including origin and destination, a fuel
`reserve`, and the `round_trip` and `dock` flags. The planner checks the
remaining route and fuel before every move. The return flag reserves fuel
for the reverse route without starting a return trip. Use `mine_at` or
`transfer_at` to require a specific resource location or dock.

## Refresh an idle bot

Use `GET /api/v1/bots/{botId}/fresh-state` with an exact bot ID to request one
live status read. A successful response contains `botId`, `observedAt` and
`stateVersion`. Compare the version to the bot snapshot before relying on it.
Only player, ship, cargo, location and queue receive a new observation time.
The read never submits an action or waits for a busy lane to drain.

A busy lane or an intervening change returns 409. Read attempts have a
four-second deadline and a ten-second cooldown per session. Overlapping
requests can share a successful result. Respect `Retry-After` on 429.
Unavailable and timed-out reads return 503 and 504 respectively. No error
response supplies cached state as a substitute for a successful read.
