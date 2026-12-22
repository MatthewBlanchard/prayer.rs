/**
 * Standalone Linux daemon for Prayer Setpoint.
 *
 * Connects to a running stateless Prayer daemon (`PRAYER_URL`) and exposes the
 * language-agnostic Setpoint HTTP/JSON API on `SETPOINT_HOST:SETPOINT_PORT`.
 * Custom faction plugins in TypeScript, Python, Rust, Go, etc. consume this API.
 *
 * Run directly on Linux with Node 24 (zero build step):
 *   PRAYER_URL=http://127.0.0.1:7777 \
 *   SETPOINT_PORT=3100 \
 *   SETPOINT_CONFIG_DIR=./.setpoint-state \
 *   node --import ./setpoint/ts-loader.ts setpoint/daemon.ts
 */

import {
  createSetpointHttpServer,
  HttpPrayerClient,
  SetpointService,
} from "./src/index.js";

const prayerUrl = process.env["PRAYER_URL"] ?? "http://127.0.0.1:7777";
const prayerToken = process.env["PRAYER_TOKEN"] || undefined;
const host = process.env["SETPOINT_HOST"] ?? "127.0.0.1";
const port = Number.parseInt(process.env["SETPOINT_PORT"] ?? "3100", 10);
const apiToken = process.env["SETPOINT_TOKEN"] || undefined;
const configDir = process.env["SETPOINT_CONFIG_DIR"] || undefined;
if (!["127.0.0.1", "::1"].includes(host) && !apiToken?.trim()) throw new Error("Set SETPOINT_TOKEN before listening beyond loopback");

const prayer = new HttpPrayerClient({
  baseUrl: prayerUrl,
  ...(prayerToken ? { token: prayerToken } : {}),
});

const service = new SetpointService({
  prayer,
  ...(configDir ? { configDir } : {}),
});

const server = createSetpointHttpServer(service, {
  ...(apiToken ? { apiToken } : {}),
});

async function main(): Promise<void> {
  if (configDir) {
    const restored = await service.loops.restorePersisted();
    if (restored.length > 0) {
      console.log(`[setpoint] restored ${restored.length} persisted loop(s): ${restored.join(", ")}`);
    }
  }

  server.listen(port, host, () => {
    console.log(`[setpoint] listening on http://${host}:${port} (Prayer: ${prayerUrl})`);
  });

  const shutdown = async (signal: string) => {
    console.log(`[setpoint] received ${signal}, shutting down...`);
    await service.shutdown();
    server.close(() => {
      process.exit(0);
    });
  };

  process.on("SIGINT", () => void shutdown("SIGINT"));
  process.on("SIGTERM", () => void shutdown("SIGTERM"));
}

main().catch((err) => {
  console.error("[setpoint] fatal startup error:", err);
  process.exit(1);
});
