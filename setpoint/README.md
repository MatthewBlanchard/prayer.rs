# Prayer Setpoint

This port of [Craig Haseler's Setpoint](https://github.com/cahaseler/setpoint) uses Prayer's HTTP API for bot sessions, state and actions. The original project is distributed under the [MIT license](LICENSE.upstream). This port has its own endpoints and configuration.

## Try it locally

Start [Prayer](../README.md) first. With Node.js 24 on Linux, run these commands from the directory containing the `setpoint` folder. No npm install is required.

```bash
node --import ./setpoint/ts-loader.ts setpoint/daemon.ts
```

In a second Bash terminal, define a shortcut and inspect the available commands.

```bash
smctl() { node --import ./setpoint/ts-loader.ts setpoint/smctl.ts "$@"; }
smctl status
smctl schema
smctl accounts
```

Choose an idle bot at a station and replace `BOT_ID` with its actual ID. This goal may dock the ship.

```bash
smctl goal BOT_ID ensure-docked '{}'
```

A goal checks state and takes steps toward a result. A sequence runs goals in order. A loop repeats work until stopped or limited. A lease reserves one or more bots for a consumer within Setpoint. Other clients talking directly to Prayer can still issue commands. If an outcome is uncertain, inspect the account before retrying a purchase or transfer.

## Configuration

| Variable | Purpose |
| --- | --- |
| `PRAYER_URL` | Prayer server, default `http://127.0.0.1:7777` |
| `PRAYER_TOKEN` | Matches the server's optional `PRAYER_API_TOKEN` |
| `SETPOINT_HOST`, `SETPOINT_PORT` | Bind address and port, default `127.0.0.1` and `3100` |
| `SETPOINT_URL` | CLI destination, default `http://127.0.0.1:3100` |
| `SETPOINT_TOKEN` | Separate bearer token shared by daemon and CLI, required beyond loopback |
| `SETPOINT_CONFIG_DIR` | Optional loop storage. Saved loops can resume at startup. |

Keep the service local. A client with access can direct your bots. Use a trusted encrypted connection for remote access.

## HTTP clients

Read `GET /api/schema` for supported goals and loop types. Use `GET /api/status` for accounts, loops, jobs and leases. Follow lifecycle events with `GET /api/events`. Submit a goal to `POST /api/goals` for a synchronous result, or `POST /api/jobs` and poll `GET /api/jobs/:id`. See the [goal options](src/protocol/goals.ts), [loop options](src/protocol/loops.ts), and [HTTP handlers](src/server/http.ts).

Run the offline tests with `node --import ./setpoint/ts-loader.ts --test setpoint/tests/*.test.ts`.
