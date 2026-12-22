import assert from "node:assert/strict";
import type { AddressInfo } from "node:net";
import test from "node:test";
import {
  createSetpointHttpServer,
  SetpointBusyError,
  SetpointClient,
  SetpointNotFoundError,
  SetpointService,
  SetpointValidationError,
} from "../src/index.js";
import { runSmctl } from "../smctl.js";
import { FakePrayerClient } from "./fake-prayer.js";

test("server + HTTP client + smctl CLI: full REST contract, 409 busy, force-release, and auth", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b1", username: "AlphaBot", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", fuel: 40, maxFuel: 100 });
  fake.addBot({ id: "b2", username: "BetaBot", systemId: "alpha", poiId: "alpha_hub", dockedAt: "alpha_base" });

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });
  const server = createSetpointHttpServer(service, { apiToken: "secret-token" });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const { port } = server.address() as AddressInfo;
  const baseUrl = `http://127.0.0.1:${port}`;

  try {
    // Unauthorized request rejected with 401
    const unauth = await fetch(`${baseUrl}/health`);
    assert.equal(unauth.status, 401);

    const client = new SetpointClient({ baseUrl, token: "secret-token" });

    // Discovery & status endpoints
    const health = await client.health();
    assert.equal(health.ok, true);
    const schema = await client.schema();
    assert.ok(schema.goalTypes.includes("ensure-cargo"));
    assert.ok(schema.loopTypes.includes("mining"));

    const accounts = await client.listAccounts();
    assert.equal(accounts.length, 2);

    // Sync goal over HTTP
    const goalRes = await client.account("AlphaBot").goal("ensure-fueled", { requireFull: true });
    assert.equal(goalRes.success, true);
    assert.equal((await client.getAccount("b1")).fuel, 100);

    // Validation error -> 400 SetpointValidationError
    await assert.rejects(
      () => client.runGoal("b1", "navigate-to-system", {} as never),
      SetpointValidationError,
    );

    // Unknown account -> 404 SetpointNotFoundError
    await assert.rejects(
      () => client.getAccount("does-not-exist"),
      SetpointNotFoundError,
    );

    // Single-writer busy guard -> 409 SetpointBusyError, then explicit force-release
    fake.enqueueFault("b1", { kind: "delay", ms: 2_000 });
    const job = await client.submitJob("b1", "ensure-undocked", {});
    assert.equal(job.status, "running");

    await assert.rejects(
      () => client.runGoal("b1", "ensure-fueled", {}),
      SetpointBusyError,
    );

    const released = await client.forceRelease("b1", "test release");
    assert.equal(released.cancelledJob, true);
    assert.equal(released.haltedPrayer, true);
    assert.equal(fake.halts.length, 1);

    // Verify smctl CLI works cleanly against the live HTTP server
    const prevUrl = process.env["SETPOINT_URL"];
    const prevTok = process.env["SETPOINT_TOKEN"];
    process.env["SETPOINT_URL"] = baseUrl;
    process.env["SETPOINT_TOKEN"] = "secret-token";
    try {
      const code1 = await runSmctl(["health"]);
      assert.equal(code1, 0);
      const code2 = await runSmctl(["goal", "BetaBot", "ensure-undocked", "{}"]);
      assert.equal(code2, 0);
      const code3 = await runSmctl([
        "assign",
        JSON.stringify([{ taskId: "t1", targetSystemId: "alpha" }]),
        "--dry-run",
      ]);
      assert.equal(code3, 0);
    } finally {
      if (prevUrl === undefined) delete process.env["SETPOINT_URL"];
      else process.env["SETPOINT_URL"] = prevUrl;
      if (prevTok === undefined) delete process.env["SETPOINT_TOKEN"];
      else process.env["SETPOINT_TOKEN"] = prevTok;
    }
  } finally {
    await service.shutdown();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});
