# Workspace tasks

The `xtask` crate is Prayer's cross-platform workspace task runner. Invoke it
from the repository root as `cargo xtask <command>`; it changes to the workspace
root before doing any work.

Put Rust 1.88 or newer, Node.js (`^22.13.0 || >=23.4.0`) with built-in SQLite, npm 10 or 11, and Python 3.11–3.13
on `PATH`. The task runner uses `python` on Windows and `python3` elsewhere.

## Commands

| Command | Purpose |
| --- | --- |
| `cargo xtask bootstrap` | Install locked dependencies for the TypeScript SDK and reference client, then build the SDK. |
| `cargo xtask generate` | Regenerate Prayer's OpenAPI document and the TypeScript and Python SDK files. |
| `cargo xtask check` | Verify generated files are current, then run the Rust, TypeScript, and Python checks. |
| `cargo xtask build` | Refresh the SpaceMolt OpenAPI specification, regenerate contracts, and run the complete checks. |
| `cargo xtask build --offline` | Run the complete build with the checked-in SpaceMolt specification. |
| `cargo xtask run` | Build and run the Prayer API on `127.0.0.1:7777`. |
| `cargo xtask run --client web` | Run the API plus the reference client's development servers. |
| `cargo xtask audit-public-api` | Report public Rust APIs that expose `serde_json::Value`. |
| `cargo xtask show-logs [LINES]` | Show recent API/client logs and the largest archived run logs; defaults to 80 lines. |
| `cargo xtask prune-logs` | Remove old run logs and enforce the configured total-size limit. |
| `cargo xtask refresh-spacemolt` | Refresh the checked-in v2 guides and OpenAPI specification. |

Use `cargo xtask <command> --help` for command-specific options. Notable refresh
options are `--guides-only`, `--openapi-only`, `--base-url <URL>`, and
`--delay <SECONDS>`.

## Configuration

- `SPACEMOLT_CLERK_API_KEY` is needed to connect live services, but not to
  bootstrap, compile, or test.
- `PRAYER_LOG_DIR` changes the log root from the repository's `logs/` directory.
- `PRAYER_LOG_RETENTION_DAYS` controls age-based pruning (default: `14`).
- `PRAYER_LOG_TOTAL_MB` caps retained run logs (default: `500`).

Activate a Python virtual environment and run these commands from the repository root.

```console
python -m pip install "./prayer-sdk-py[test]"
cargo xtask bootstrap
cargo xtask check
```
