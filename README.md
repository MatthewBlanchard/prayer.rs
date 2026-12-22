# Prayer

**[Download the alpha](https://github.com/MatthewBlanchard/prayer.rs/releases/tag/v0.1.0-alpha.0)** · [HTTP API](prayer-api/README.md) · [Setpoint](setpoint/README.md) · [Build from source](#build-from-source)

## Why Prayer?

Prayer is a runtime and SDK for operating [SpaceMolt](https://spacemolt.com/) fleets. It manages your accounts, connections, action queues, navigation, and state synchronization, with interfaces for Rust, TypeScript, Python, and HTTP.

It also maintains a shared, persistent world model. Discoveries made by one pilot become available to the rest of your fleet, giving your automation an increasingly complete picture of the galaxy.

## Why Setpoint?

[Setpoint](https://github.com/cahaseler/setpoint) lets you describe what you want a pilot to accomplish and handles the individual steps. It provides reusable goals and loops for common activities like mining, trading, and hauling.

## Why use them together?

Our [Setpoint port](setpoint/README.md) runs directly on Prayer's runtime and shared world model. You can use existing goals and loops, build custom automation with the SDK, and coordinate multiple ships through fleet assignments and reservations, all using the same accounts and state.

### Compare deliveries without moving a ship

This TypeScript helper takes a connected Prayer client, a bot ID, and pickup and delivery pairs. It skips unknown routes and sorts the rest by total jumps. The minimum fuel reserve is your decision.

```ts
import type { Prayer } from "@prayer/sdk";

export async function shortlist(
  prayer: Prayer,
  botId: string,
  jobs: { from: string; to: string }[],
  reserve: number,
) {
  const quotes = await prayer.quoteFuelRoutes(botId, jobs);
  return jobs.flatMap((job, i) => {
    const quote = quotes[i];
    if (!quote || quote.loaded.arrivalFuel < reserve) return [];
    return [{
      ...job,
      jumps: quote.approach.jumps + quote.loaded.jumps,
      fuelLeft: quote.loaded.arrivalFuel,
    }];
  }).sort((a, b) => a.jumps - b.jumps);
}
```

A missing quote can also mean Prayer hasn’t learned enough about the ship or map yet. Quotes are estimates. This helper never queues an action.

This is an alpha for local operators. APIs and saved state can change between builds. Keep the server and clients on the same release.

## Start a local server

On Linux x86-64 with glibc 2.34 or newer, download the server archive and `SHA256SUMS` from the alpha release. From the download directory, run these commands in Bash.

```bash
grep ' prayer-api-linux-x86_64.tar.gz$' SHA256SUMS | sha256sum -c -
tar -xzf prayer-api-linux-x86_64.tar.gz
./prayer-api
```

On macOS, Windows, or other Linux systems, [build from source](#build-from-source). The server listens on loopback. Leave it running and open a second terminal.

```bash
curl -fsS http://127.0.0.1:7777/ready
curl -fsS http://127.0.0.1:7777/api/v1/bots
```

Look for `"ready":true`. A fresh server without a key returns `[]` and logs a warning about missing Clerk credentials. You can try the clients in this state.

### Connect your characters

Stop the server with Ctrl+C. Use a SpaceMolt Clerk API key for the account that owns your characters. Stop other controllers for those characters first. The server discovers the account's characters at startup. It can connect more than one.

```bash
read -rsp 'SpaceMolt Clerk API key: ' SPACEMOLT_CLERK_API_KEY
echo
export SPACEMOLT_CLERK_API_KEY
./prayer-api
```

Repeat the bots request and look for `"connection":"connected"`. If the roster stays empty, check the server log for account discovery errors and confirm the key belongs to the right account. Readiness alone only tells you the server is up.

Keep the Clerk key on the server. If you set `PRAYER_API_TOKEN`, pass that separate token as a bearer credential to API clients. Keep both services on loopback unless you have secured the connection. See [configuration](.env.example).

## Read your roster and try one action

Install the downloaded SDK archive in a Node.js 22+ project with npm 10 or 11.

```bash
npm install ./prayer-sdk-0.1.0-alpha.0.tgz
```

Save this as `first-run.mjs` and run `node first-run.mjs`. It lists your bots. To try a one-tick wait, replace the empty string with the ID of a connected, idle bot and run it again.

```ts
import { Prayer, wait } from "@prayer/sdk";

const prayer = await Prayer.connect({ baseUrl: "http://127.0.0.1:7777" });
const bots = await prayer.bots();
console.table(bots.map(({ botId, name, connection }) => ({ botId, name, connection })));

const botId = "";
if (botId) {
  const bot = await prayer.bot(botId);
  const run = await bot.startActions(wait(1));
  console.log(run.id, (await run.wait()).status);
}
```

A completed wait prints the run ID and `succeeded`. If a connection drops during an action, check the bot and run status before resubmitting. A lost response can mean the action already happened.

- **[TypeScript](prayer-sdk-ts/README.md)** has typed actions, run handles, and a browser-compatible client.
- **[Python](prayer-sdk-py/README.md)** uses asyncio. Install the downloaded wheel with `python -m pip install ./prayer_sdk-0.1.0a0-py3-none-any.whl` on Python 3.11–3.13.
- **[Rust](prayer-sdk/src/lib.rs)** can embed the runtime directly. Use `PrayerSdk::connect` in place of the standalone server when your process owns the sessions.
- **[OpenAPI](prayer-api/openapi/prayer-v1.json)** describes the HTTP endpoints and wire types.

## Prayer Setpoint

[Prayer Setpoint](setpoint/README.md) is our port of [Craig Haseler's Setpoint](https://github.com/cahaseler/setpoint). Credit goes to Craig for the original declarative control plane. Our version uses Prayer for sessions, state, and action execution. It adds a command line and HTTP service for goals, repeating loops, and reservations across multiple bots.

With Node.js 24 on Linux, run the following from the source checkout or the extracted Setpoint archive. Keep Prayer running.

```bash
node --import ./setpoint/ts-loader.ts setpoint/daemon.ts
```

In another terminal in the same directory, inspect the roster and supported goals.

```bash
node --import ./setpoint/ts-loader.ts setpoint/smctl.ts status
node --import ./setpoint/ts-loader.ts setpoint/smctl.ts schema
```

## Build from source

Install Rust 1.88+ and a native C/C++ build toolchain. Use Xcode Command Line Tools on macOS, MSVC Build Tools on Windows, or a compiler, linker, pkg-config and TLS development packages on Linux.

```bash
git clone https://github.com/MatthewBlanchard/prayer.rs.git
cd prayer.rs
cargo run --locked -p prayer-api
```

For SDK development, also install Node.js 22+, npm 10 or 11, and Python 3.11–3.13. Activate a Python virtual environment in the repository root.

```bash
python -m pip install "./prayer-sdk-py[test]"
cargo xtask bootstrap
cargo xtask check
```

See [xtask](xtask/README.md) for build commands and [SDK compatibility](docs/sdk-compatibility.md) for the release policy.

## Upgrades and recovery

Stop the server before copying the entire `prayerrs` directory under your OS's local data directory (typically `~/.local/share/prayerrs` on Linux). Include custom state paths and any Setpoint loop directory. Protect these backups like credentials. Keep the previous binary and matching backup together. To roll back, stop the new process, restore that backup, and restart the previous version. Check live game state before restarting automation. Restoring files cannot undo in-game actions.

[MIT license](LICENSE) · [Setpoint attribution and license](setpoint/LICENSE.upstream)
