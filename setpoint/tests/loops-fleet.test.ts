import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { SetpointService } from "../src/index.js";
import { FakePrayerClient } from "./fake-prayer.js";

test("loops: mining loop runs bounded iterations, supports live patch, and persists to configDir", async () => {
  const dir = mkdtempSync(join(tmpdir(), "setpoint-loops-"));
  try {
    const fake = new FakePrayerClient();
    fake.addBot({ id: "m1", username: "MinerOne", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", cargoCapacity: 25 });

    const service = new SetpointService({ prayer: fake, configDir: dir, executor: { pollMs: 5 } });
    const status = await service.startLoop({
      account: "m1",
      type: "mining",
      options: {
        miningSystemId: "sol",
        beltPoiId: "sol_belt",
        sellSystemId: "sol",
        sellStationPoiId: "sol_earth",
        sellBaseId: "earth_base",
        resource: "iron_ore",
        maxIterations: 2,
        retryDelayMs: 5,
      },
    });
    assert.equal(status.running, true);

    // Wait for bounded loop to finish naturally.
    for (let i = 0; i < 60; i++) {
      const cur = await service.getLoop("m1");
      if (!cur?.running) break;
      await new Promise((r) => setTimeout(r, 15));
    }

    const done = await service.getLoop("m1");
    assert.equal(done?.running, false);
    assert.equal(done?.result?.success, true);
    assert.equal(done?.result?.iterationCount, 2);

    // Start an unbounded loop, patch it live, then verify restorePersisted on a fresh service instance.
    await service.startLoop({
      account: "m1",
      type: "exploration",
      options: {
        systemId: "sol",
        stationPoiId: "sol_earth",
        baseId: "earth_base",
        targetSystems: ["alpha"],
        retryDelayMs: 50,
      },
    });
    const patched = await service.patchLoop("m1", { targetSystems: ["alpha", "beta"] });
    assert.deepEqual(patched.options?.["targetSystems"], ["alpha", "beta"]);

    // Restore into a second SetpointService before stopping the first (simulating restart with saved loops.json).
    const service2 = new SetpointService({ prayer: fake, configDir: dir, executor: { pollMs: 5 } });
    const restored = await service2.loops.restorePersisted();
    assert.deepEqual(restored, ["m1"]);

    await service.shutdown();
    await service2.shutdown();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("fleet: batchGoal skips busy bots without preemption; assignFleet finds optimal conflict-free matching", async () => {
  const fake = new FakePrayerClient();
  // Topology:
  // botA is in sol (0 jumps to sol, 1 jump to alpha)
  // botB is in alpha (1 jump to sol, 0 jumps to alpha, 1 jump to gamma)
  // botC is in sol (busy! must be skipped without preemption)
  fake.addBot({ id: "botA", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", cargoCapacity: 100 });
  fake.addBot({ id: "botB", systemId: "alpha", poiId: "alpha_hub", dockedAt: "alpha_base", cargoCapacity: 100 });
  fake.addBot({ id: "botC", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", cargoCapacity: 100 });

  // Custom asymmetric costs where greedy assignment would pick suboptimally:
  // Task 1 (alpha): botA=1, botB=10
  // Task 2 (gamma): botA=2, botB=20
  // Wait: simpler clear optimum:
  // botA -> gamma costs 100, botA -> alpha costs 1
  // botB -> gamma costs 1,   botB -> alpha costs 0
  // Greedy on Task(alpha) first would pick botB (cost 0), forcing botA -> gamma (cost 100) = total 100.
  // Global Hungarian optimum picks botA -> alpha (1) + botB -> gamma (1) = total 2!
  fake.routeTable.set("sol->alpha", { from: "sol", to: "alpha", hops: ["sol", "alpha"], cost: 1, totalJumps: 1, safe: true });
  fake.routeTable.set("sol->gamma", { from: "sol", to: "gamma", hops: ["sol", "alpha", "gamma"], cost: 100, totalJumps: 2, safe: true });
  fake.routeTable.set("alpha->gamma", { from: "alpha", to: "gamma", hops: ["alpha", "gamma"], cost: 1, totalJumps: 1, safe: true });

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  // Occupy botC with a delayed job so we verify zero preemption.
  fake.enqueueFault("botC", { kind: "delay", ms: 500 });
  const busyJob = await service.submitJob({ account: "botC", type: "ensure-undocked", options: {} });
  assert.equal(busyJob.status, "running");

  // batchGoal across all 3 bots skips botC cleanly and succeeds on botA + botB.
  const batch = await service.batchGoal({
    accounts: ["botA", "botB", "botC"],
    type: "ensure-undocked",
    options: {},
  });
  assert.equal(batch.summary.succeeded, 2);
  assert.equal(batch.summary.failed, 1);
  assert.match(batch.accounts["botC"]?.message ?? "", /busy/i);
  assert.equal(fake.halts.length, 0);

  // assignFleet dryRun must choose global min-cost (total cost 2) and exclude busy botC.
  const assigned = await service.assignFleet({
    dryRun: true,
    tasks: [
      { taskId: "task_alpha", targetSystemId: "alpha" },
      { taskId: "task_gamma", targetSystemId: "gamma" },
    ],
  });
  assert.equal(assigned.unassignedTasks.length, 0);
  const byTask = Object.fromEntries(assigned.assignments.map((a) => [a.taskId, a.botId]));
  assert.equal(byTask["task_alpha"], "botA");
  assert.equal(byTask["task_gamma"], "botB");
  const totalCost = assigned.assignments.reduce((s, a) => s + a.cost, 0);
  assert.equal(totalCost, 2);

  await service.forceRelease("botC");
  await service.shutdown();
});
