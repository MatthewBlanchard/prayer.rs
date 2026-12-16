# prayer-runtime

`prayer-runtime` contains Prayer's transport-independent execution core. It
plans SpaceMolt operations directly from typed `prayer_actions::Action` values,
runs tick scheduling, and maintains the world knowledge needed for navigation
and fleet decisions. Live authentication, HTTP, and process lifecycle belong to
higher-level crates such as `prayer-sdk` and `prayer-api`.

## Main concepts

- `engine` executes typed action batches and manages active command continuations.
- `orchestration` turns typed `Action` values into atomic operations such as
  navigation, docking, market, mining, social, transfer, and passthrough calls.
- `scheduler` drives per-bot tick scheduling and lease management.
- `read_context` separates bot-local execution state from shared world state and
  declares the capabilities actions require.
- `knowledge` and `navigation` provide maintained world models and pathfinding.
- `snapshot` defines observations used to merge newly received state.

The crate deliberately has no dependency on the SDK, API, Axum, environment
configuration, or a live SpaceMolt transport. Embedders should normally start
with `prayer-sdk`; this crate is intended for runtime development and lower-level
integration.

## Development

From the repository root:

```console
cargo test -p prayer-runtime
cargo check -p prayer-runtime
```

The tests include architecture checks that enforce the downward-only dependency
direction and keep mixed bot/world state models from being reintroduced.
