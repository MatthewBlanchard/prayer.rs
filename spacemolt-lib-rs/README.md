# spacemolt-lib-rs

`spacemolt-lib-rs` is Prayer's low-level Rust client foundation for SpaceMolt.
It provides the v2 WebSocket transport and protocol envelopes, authentication,
account handling, generated command and schema types, notifications, and local
state caches used by Prayer's higher-level runtime.

The crate is a port in progress of `@spacemolt/lib`; consumers should expect its
API to evolve with Prayer and the SpaceMolt protocol.

## Generated protocol types

The build script reads the repository's checked-in
`../spacemolt-openapi.json` and generates Rust actions, commands, types, and
notifications in Cargo's build output. Refresh that specification through the
workspace task runner, then rebuild the crate:

```console
cargo xtask refresh-spacemolt --openapi-only
cargo check -p spacemolt-lib-rs
```

Use `--base-url <URL>` with `refresh-spacemolt` to fetch from a SpaceMolt server
other than `https://game.spacemolt.com`. Refreshing requires network access;
ordinary builds use the checked-in specification.

The generated `view_market` command keeps both `MarketListingItem` sides as
`Vec<OrderLevel>`. For reads that need to distinguish omitted depth from an
empty side, `view_market_depth` uses the same request and returns a
`MarketDepthResponse`. Its `MarketDepthItem` sides are `None` when omitted
and `Some(vec![])` when explicitly empty.

## Migrating to SpaceMolt v0.783.1

Treaty writes now return queued mutation results. Use the generated
`treaty_amend` method for amendments and `deploy_claim_beacon` for claim
beacons. Supply treaty clauses as arrays of JSON objects and notification
types as arrays of strings. Older generated clients incorrectly serialized
these fields as strings.

Bulk map systems now require `police_level` and can include faction claims.
Refresh cached bulk maps from earlier servers if they lack police levels.
Passenger listings can flag a denied destination with
`destination_access_denied`. An omitted flag does not guarantee docking.

## Migrating to SpaceMolt v0.775.0

Use the generated `spacemolt_faction().treaty_*` methods for treaties.
The protocol's `Query` classification means a synchronous response. Some
synchronous operations change state, so check the command's documentation
before calling it. Prayer no longer offers the old alliance, war, peace,
enemy or module repair helpers. Existing queued actions remain decodable.
They do not translate into treaty commitments.

The catalog cache returns `CatalogShip` and `CatalogRecipe`. Ship build
materials are indexed by item ID. The bulk map uses `MapDataSystem.id`.
Observation watches now track nearby identities and aggregate ship counts
by POI. A missing count update preserves the previous counts, while an
explicit empty map clears them.

After an exchange fill, `Account::reconcile_wallet` coalesces pending
balance reads. Prayer invokes it during state refresh. If a reconnect missed
a notification, pass the newest personal fill event ID to
`Account::observe_exchange_fill` before reconciling. A facility enqueue
with an ambiguous receipt needs a queue check before any resubmission.

## Development

From the repository root:

```console
cargo check -p spacemolt-lib-rs
cargo test -p spacemolt-lib-rs
cargo clippy -p spacemolt-lib-rs --all-targets
```

The test suite uses local mock HTTP and WebSocket servers and does not require a
live SpaceMolt account.
