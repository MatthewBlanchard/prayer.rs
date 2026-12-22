import assert from "node:assert/strict";
import type { AddressInfo } from "node:net";
import test from "node:test";
import {
  AccountBusyError,
  type CompoundGoalResult,
  createSetpointHttpServer,
  GoalValidationError,
  SetpointBusyError,
  SetpointClient,
  type SetpointEvent,
  SetpointService,
} from "../src/index.js";
import { runSmctl } from "../smctl.js";
import { FakePrayerClient } from "./fake-prayer.js";

test("sequence goal: executes steps atomically under one lock, propagates reconcileRequired, rejects nesting", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({
    id: "b1",
    username: "PilotOne",
    systemId: "sol",
    poiId: "sol_belt",
    dockedAt: null,
    fuel: 40,
    maxFuel: 100,
    hull: 60,
    maxHull: 100,
  });
  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  // Reject nested sequence
  await assert.rejects(
    () =>
      service.runGoal({
        account: "b1",
        type: "sequence",
        options: {
          steps: [{ type: "sequence" as never, options: { steps: [] } }],
        },
      }),
    GoalValidationError,
  );

  // Execute dock -> refuel -> repair atomically
  const res = (await service.runGoal({
    account: "b1",
    type: "sequence",
    options: {
      name: "service-stop",
      steps: [
        { type: "dock-at", options: { targetBaseId: "earth_base", targetPoiId: "sol_earth" } },
        { type: "ensure-fueled", options: { requireFull: true } },
        { type: "ensure-repaired", options: {} },
      ],
    },
  })) as CompoundGoalResult;

  assert.equal(res.success, true);
  assert.equal(res.steps.length, 3);
  assert.equal(fake.snapshot.fleet.bots["b1"]?.state.location.docked_at, "earth_base");
  assert.equal(fake.snapshot.fleet.bots["b1"]?.state.fuel, 100);
  assert.equal(fake.snapshot.fleet.bots["b1"]?.state.ship.hull, 100);

  // Stop immediately and propagate reconcileRequired on step 1
  const before = fake.dispatched.length;
  fake.enqueueFault("b1", { kind: "reconcile", applyBeforeFail: true });
  const rec = (await service.runGoal({
    account: "b1",
    type: "sequence",
    options: {
      steps: [
        { type: "ensure-undocked", options: {} },
        { type: "go-to-poi", options: { targetPoiId: "sol_belt" } },
      ],
    },
  })) as CompoundGoalResult;
  assert.equal(rec.success, false);
  assert.equal(rec.reconcileRequired, true);
  assert.equal(rec.steps.length, 1);
  assert.equal(fake.dispatched.length, before + 1);

  await service.shutdown();
});

test("leases: allOrNothing acquisition, exclusive sequential multi-step use, renewal, expiry, and force-release", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b1", username: "OfficerOne", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", fuel: 50, maxFuel: 100 });
  fake.addBot({ id: "b2", username: "HaulerOne", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", fuel: 50, maxFuel: 100 });
  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  // Acquire lease on b1 alone
  const { lease: l1 } = await service.acquireLease({
    accounts: ["OfficerOne"],
    owner: "worker-A",
    ttlSec: 60,
  });
  assert.deepEqual(l1.accounts, ["b1"]);

  // Another owner trying allOrNothing lease over [b1, b2] fails without claiming b2
  await assert.rejects(
    () => service.acquireLease({ accounts: ["b1", "b2"], owner: "worker-B", allOrNothing: true }),
    AccountBusyError,
  );
  assert.equal(service.leases.getForBot("b2"), undefined);

  // Unleased caller cannot run goals on b1 (409)
  await assert.rejects(
    () => service.runGoal({ account: "b1", type: "ensure-fueled", options: { requireFull: true } }),
    AccountBusyError,
  );

  // Lease holder CAN run multiple sequential goals across steps without dropping ownership
  const step1 = await service.runGoal({
    account: "b1",
    type: "ensure-fueled",
    options: { requireFull: true },
    leaseId: l1.leaseId,
  });
  assert.equal(step1.success, true);
  const step2 = await service.runGoal({
    account: "b1",
    type: "ensure-undocked",
    options: {},
    leaseId: l1.leaseId,
  });
  assert.equal(step2.success, true);
  assert.equal(service.getLease(l1.leaseId)?.leaseId, l1.leaseId);

  // Renew and release
  const renewed = service.renewLease(l1.leaseId, 180);
  assert.equal(renewed?.ttlSec, 180);

  // Force-release revokes the lease on b1
  const released = await service.forceRelease("b1", "operator override");
  assert.equal(released.releasedLease, true);
  assert.equal(service.getLease(l1.leaseId), undefined);

  // Short-TTL lease expires automatically
  const { lease: shortLease } = await service.acquireLease({
    accounts: ["b2"],
    owner: "ephemeral",
    ttlSec: 0.05,
  });
  assert.equal(service.isAccountBusy("b2"), true);
  await new Promise((r) => setTimeout(r, 80));
  assert.equal(service.getLease(shortLease.leaseId), undefined);
  assert.equal(service.isAccountBusy("b2"), false);

  await service.shutdown();
});

test("fleetPlan, batchGoal(allOrNothing), and fleetHandoff multi-bot workflows", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({
    id: "banker",
    username: "BankerBot",
    systemId: "sol",
    poiId: "sol_earth",
    dockedAt: "earth_base",
    credits: 50_000,
    cargo: { fuel_cell: 10 },
  });
  fake.addBot({
    id: "pilot",
    username: "PilotBot",
    systemId: "alpha",
    poiId: "alpha_hub",
    dockedAt: "alpha_base",
    credits: 100,
    cargo: {},
  });
  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  // Duplicate bot in fleetPlan rejected before touching anything
  await assert.rejects(
    () =>
      service.fleetPlan({
        items: [
          { account: "banker", type: "ensure-undocked", options: {} },
          { account: "BankerBot", type: "ensure-fueled", options: {} },
        ],
      }),
    GoalValidationError,
  );

  // Heterogeneous fleetPlan: banker undocks while pilot refuels
  fake.snapshot.fleet.bots["pilot"]!.state.fuel = 40;
  const planRes = await service.fleetPlan({
    allOrNothing: true,
    items: [
      { account: "banker", type: "ensure-undocked", options: {} },
      { account: "pilot", type: "ensure-fueled", options: { requireFull: true } },
    ],
  });
  assert.equal(planRes.success, true);
  assert.equal(fake.snapshot.fleet.bots["banker"]?.state.location.docked_at, null);
  assert.equal(fake.snapshot.fleet.bots["pilot"]?.state.fuel, 100);

  // Two-bot atomic handoff: banker + pilot rendezvous at earth_base, gift credits + fuel_cell, pilot deposits to faction storage
  const handoff = await service.fleetHandoff({
    donor: "BankerBot",
    recipient: "PilotBot",
    systemId: "sol",
    poiId: "sol_earth",
    baseId: "earth_base",
    credits: 5_000,
    items: [{ itemId: "fuel_cell", quantity: 4 }],
    recipientDepositTo: "faction",
  });
  assert.equal(handoff.success, true);
  assert.equal(handoff.phase, "completed");
  assert.equal(fake.snapshot.fleet.bots["banker"]?.state.player.credits, 45_000);
  assert.equal(fake.snapshot.fleet.bots["pilot"]?.state.player.credits, 5_100);
  assert.equal(fake.snapshot.fleet.bots["banker"]?.state.cargo["fuel_cell"], 6);
  assert.equal(fake.snapshot.fleet.bots["pilot"]?.state.cargo["fuel_cell"], undefined);
  assert.equal(fake.snapshot.world.factionStorageByFactionPoi["fac_1"]?.["earth_base"]?.["fuel_cell"], 4);
  // No leftover internal leases
  assert.equal(service.listLeases().length, 0);

  // allOrNothing batchGoal rejects cleanly without running on idle bots when one is leased
  const { lease } = await service.acquireLease({ accounts: ["pilot"], owner: "other", ttlSec: 60 });
  const beforeDispatches = fake.dispatched.length;
  await assert.rejects(
    () =>
      service.batchGoal({
        accounts: ["banker", "pilot"],
        type: "ensure-undocked",
        options: {},
        allOrNothing: true,
      }),
    AccountBusyError,
  );
  assert.equal(fake.dispatched.length, beforeDispatches);
  service.releaseLease(lease.leaseId);

  await service.shutdown();
});

test("assignFleet: supports richer capability filters (minCredits, minFuelPct, requireDocked, excludeAccounts, maxJumps) and leaseOwner auto-lease", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b_broke", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", credits: 100, fuel: 90, maxFuel: 100 });
  fake.addBot({ id: "b_lowfuel", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", credits: 50_000, fuel: 20, maxFuel: 100 });
  fake.addBot({ id: "b_undocked", systemId: "sol", poiId: "sol_belt", dockedAt: null, credits: 50_000, fuel: 90, maxFuel: 100 });
  fake.addBot({ id: "b_far", systemId: "gamma", poiId: "gamma_outpost", dockedAt: "gamma_base", credits: 50_000, fuel: 90, maxFuel: 100 });
  fake.addBot({ id: "b_good", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", credits: 50_000, fuel: 90, maxFuel: 100 });

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  const assigned = await service.assignFleet({
    dryRun: true,
    leaseOwner: "dispatcher-1",
    leaseTtlSec: 120,
    tasks: [
      {
        taskId: "buy_run",
        targetSystemId: "alpha",
        minCredits: 10_000,
        minFuelPct: 50,
        requireDocked: true,
        maxJumps: 1,
        excludeAccounts: ["b_far"],
      },
    ],
  });

  assert.equal(assigned.assignments.length, 1);
  assert.equal(assigned.assignments[0]?.botId, "b_good");
  assert.ok(assigned.lease);
  assert.deepEqual(assigned.lease.accounts, ["b_good"]);
  assert.equal(assigned.lease.owner, "dispatcher-1");

  // Assigned bot is now protected by the auto-acquired lease
  await assert.rejects(
    () => service.runGoal({ account: "b_good", type: "ensure-undocked", options: {} }),
    AccountBusyError,
  );
  // Caller with returned leaseId can immediately dispatch
  const ok = await service.runGoal({
    account: "b_good",
    type: "ensure-undocked",
    options: {},
    leaseId: assigned.lease.leaseId,
  });
  assert.equal(ok.success, true);

  await service.shutdown();
});

test("HTTP + SSE + job wait + filtered accounts + smctl multi-bot commands", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b1", username: "AlphaOne", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", credits: 10_000 });
  fake.addBot({ id: "b2", username: "BetaTwo", systemId: "alpha", poiId: "alpha_hub", dockedAt: null, credits: 10_000 });

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });
  const server = createSetpointHttpServer(service, { apiToken: "tok" });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const { port } = server.address() as AddressInfo;
  const baseUrl = `http://127.0.0.1:${port}`;

  try {
    const client = new SetpointClient({ baseUrl, token: "tok" });

    // Filtered GET /api/accounts
    const dockedSol = await client.listAccounts({ docked: true, systemId: "sol", idle: true });
    assert.deepEqual(dockedSol.map((a) => a.botId), ["b1"]);

    // Subscribe to SSE stream over HTTP
    const received: SetpointEvent[] = [];
    const unsub = client.subscribeEvents((ev) => received.push(ev));
    await new Promise((r) => setTimeout(r, 40));

    // Acquire lease -> submit delayed job -> waitForJob over HTTP -> release lease
    const { lease } = await client.acquireLease({ accounts: ["b1"], owner: "http-worker", ttlSec: 60 });
    await assert.rejects(
      () => client.runGoal("b1", "ensure-undocked", {}),
      SetpointBusyError,
    );

    fake.enqueueFault("b1", { kind: "delay", ms: 40 });
    const job = await client.submitJob("b1", "ensure-undocked", {}, { leaseId: lease.leaseId });
    const done = await client.waitForJob(job.jobId, { timeoutMs: 5_000 });
    assert.equal(done.status, "completed");
    assert.equal(done.outcome, "succeeded");

    await client.releaseLease(lease.leaseId);
    await new Promise((r) => setTimeout(r, 40));
    unsub();

    const evTypes = received.map((e) => e.type);
    assert.ok(evTypes.includes("lease.acquired"), `expected lease.acquired in ${evTypes.join(",")}`);
    assert.ok(evTypes.includes("job.created"), `expected job.created in ${evTypes.join(",")}`);
    assert.ok(evTypes.includes("job.completed"), `expected job.completed in ${evTypes.join(",")}`);
    assert.ok(evTypes.includes("lease.released"), `expected lease.released in ${evTypes.join(",")}`);

    // Verify new smctl commands against live HTTP server
    const prevUrl = process.env["SETPOINT_URL"];
    const prevTok = process.env["SETPOINT_TOKEN"];
    process.env["SETPOINT_URL"] = baseUrl;
    process.env["SETPOINT_TOKEN"] = "tok";
    try {
      assert.equal(await runSmctl(["leases"]), 0);
      assert.equal(
        await runSmctl([
          "plan",
          JSON.stringify([
            { account: "b1", type: "dock-at", options: { targetBaseId: "earth_base", targetPoiId: "sol_earth" } },
            { account: "b2", type: "dock-at", options: { targetBaseId: "alpha_base", targetPoiId: "alpha_hub" } },
          ]),
          "--all-or-nothing",
        ]),
        0,
      );
      assert.equal(
        await runSmctl([
          "handoff",
          JSON.stringify({
            donor: "AlphaOne",
            recipient: "BetaTwo",
            systemId: "sol",
            poiId: "sol_earth",
            baseId: "earth_base",
            credits: 500,
          }),
        ]),
        0,
      );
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

test("correctness fixes: player.id personal storage lookup, missing storage snapshot handling, and buy-items zero-purchase failure", async () => {
  const fake = new FakePrayerClient();
  const entry = fake.addBot({
    id: "bot_session_1",
    username: "StorageBot",
    systemId: "sol",
    poiId: "sol_earth",
    dockedAt: "earth_base",
    credits: 5,
    cargoCapacity: 50,
  });
  entry.state.player.id = "player_uuid_99";
  // Key personal storage by player.id instead of botId!
  fake.snapshot.world.storageByPlayer["player_uuid_99"] = {
    earth_base: { repair_kit: 3 },
  };

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  // 1. AccountManager resolves personal storage via player.id fallback
  const detail = await service.getAccountDetail("bot_session_1");
  assert.equal(detail.personalStorage["repair_kit"], 3);

  // 2. Missing faction storage snapshot with NO quantity fails loudly (doesn't lie alreadySatisfied)
  const missingNoQty = await service.runGoal({
    account: "bot_session_1",
    type: "withdraw-from-faction-storage",
    options: { itemId: "fuel_cell" },
  });
  assert.equal(missingNoQty.success, false);
  assert.match(missingNoQty.message, /snapshot unavailable/i);

  // 3. Missing faction storage snapshot WITH explicit quantity dispatches transfer instead of returning alreadySatisfied
  const before = fake.dispatched.length;
  const missingWithQty = await service.runGoal({
    account: "bot_session_1",
    type: "withdraw-from-faction-storage",
    options: { itemId: "fuel_cell", quantity: 2 },
  });
  assert.equal(missingWithQty.success, true);
  assert.equal(fake.dispatched.length, before + 1);

  // 4. buy-items with insufficient credits fails loudly instead of claiming alreadySatisfied
  const brokeBuy = await service.runGoal({
    account: "bot_session_1",
    type: "buy-items",
    options: { items: [{ itemId: "fuel_cell", maxPrice: 100, maxQuantity: 5 }] },
  });
  assert.equal(brokeBuy.success, false);
  assert.match(brokeBuy.message, /insufficient credits/i);

  await service.shutdown();
});
