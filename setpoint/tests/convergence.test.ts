import assert from "node:assert/strict";
import http from "node:http";
import test from "node:test";
import {
  createSetpointHttpServer,
  SetpointService,
} from "../src/index.js";
import { FakePrayerClient } from "./fake-prayer.js";

test("volume math: buy-items, load-from-storage, withdraw-from-faction-storage, transfer-storage chunking, and ensure-cargo respect catalog item sizes", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({
    id: "b1",
    username: "AlphaOne",
    systemId: "sol",
    poiId: "sol_earth",
    dockedAt: "earth_base",
    cargoCapacity: 25,
    credits: 10_000,
    factionId: "fac_1",
  });
  fake.snapshot.catalog = {
    itemsById: {
      heavy_core: { size: 10 },
      ore_chunk: { size: 4 },
    },
  };
  const b1 = fake.snapshot.fleet.bots["b1"]!;
  fake.snapshot.world.storageByPlayer["b1"] = { earth_base: { heavy_core: 5 } };
  fake.snapshot.world.factionStorageByFactionPoi["fac_1"] = {
    earth_base: { heavy_core: 5, ore_chunk: 10 },
  };
  fake.snapshot.world.stationMarkets["earth_base"] = {
    buy_orders: {},
    sell_orders: {
      heavy_core: [{ price_each: 50, quantity: 10 }],
    },
  };

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  // 1. buy-items: free cargo is 25, size is 10 -> max 2 units fit (not 5!)
  const buyRes = await service.runGoal({
    account: "b1",
    type: "buy-items",
    options: { items: [{ itemId: "heavy_core", maxPrice: 100, maxQuantity: 5 }] },
  });
  assert.equal(buyRes.success, true);
  assert.equal(b1.state.cargo["heavy_core"], 2);
  assert.equal(b1.state.cargo_used, 20);
  assert.ok(buyRes.prayerRunId);

  // Clear cargo
  b1.state.cargo = {};
  b1.state.cargo_used = 0;

  // 2. load-from-storage: free cargo 25, size 10 -> loads 2 units
  const loadRes = await service.runGoal({
    account: "b1",
    type: "load-from-storage",
    options: { itemId: "heavy_core", maxQuantity: 5 },
  });
  assert.equal(loadRes.success, true);
  assert.equal(b1.state.cargo["heavy_core"], 2);
  assert.equal(b1.state.cargo_used, 20);

  // Clear cargo
  b1.state.cargo = {};
  b1.state.cargo_used = 0;

  // 3. withdraw-from-faction-storage: free cargo 25, size 10 -> withdraws 2 units
  const withdrawRes = await service.runGoal({
    account: "b1",
    type: "withdraw-from-faction-storage",
    options: { itemId: "heavy_core", quantity: 5 },
  });
  assert.equal(withdrawRes.success, true);
  assert.equal(b1.state.cargo["heavy_core"], 2);

  // Clear cargo
  b1.state.cargo = {};
  b1.state.cargo_used = 0;

  // 4. transfer-storage chunking: move 10 ore_chunk (size 4 = 40 vol) with 25 vol cargo -> chunks 6 + 4 across 2 batches!
  const beforeDispatches = fake.dispatched.length;
  const xferRes = await service.runGoal({
    account: "b1",
    type: "transfer-storage",
    options: { source: "faction", target: "self", itemId: "ore_chunk", quantity: 10 },
  });
  assert.equal(xferRes.success, true);
  assert.equal(fake.snapshot.world.storageByPlayer["b1"]!["earth_base"]!["ore_chunk"], 10);
  assert.equal(fake.snapshot.world.factionStorageByFactionPoi["fac_1"]!["earth_base"]!["ore_chunk"], undefined);
  assert.equal(
    fake.dispatched.length - beforeDispatches,
    2,
    "Should chunk 40 vol into two 25-vol-bounded transfers",
  );

  // 5. ensure-cargo rejects targets exceeding total cargo volume cleanly
  const overRes = await service.runGoal({
    account: "b1",
    type: "ensure-cargo",
    options: { systemId: "sol", poiId: "sol_earth", baseId: "earth_base", items: [{ itemId: "heavy_core", quantity: 3 }] },
  });
  assert.equal(overRes.success, false);
  const overSubj = (overRes as { subjects?: Array<{ message?: string; error?: string }> }).subjects ?? [];
  assert.match(overSubj[0]?.error ?? overSubj[0]?.message ?? overRes.message, /cargo|capacity|space/i);
});

test("reconcile: unobserved storage snapshot fails explicitly, garage hull switches cleanly, and ensure-marketbook supports ratio/absolute tolerances + deliverTo", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({
    id: "b1",
    username: "AlphaOne",
    systemId: "sol",
    poiId: "sol_earth",
    dockedAt: "earth_base",
    factionId: "fac_1",
  });
  const b1 = fake.snapshot.fleet.bots["b1"]!;
  delete fake.snapshot.world.storageByPlayer["b1"];
  delete fake.snapshot.world.factionStorageByFactionPoi["fac_1"];

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  const cargoRes = await service.runGoal({
    account: "b1",
    type: "ensure-cargo",
    options: { systemId: "sol", poiId: "sol_earth", baseId: "earth_base", items: [{ itemId: "iron_ore", quantity: 5 }], source: "personal" },
  });
  assert.equal(cargoRes.success, false);
  const cargoSubj = (cargoRes as { subjects?: Array<{ message?: string; error?: string }> }).subjects ?? [];
  assert.match(cargoSubj[0]?.error ?? cargoSubj[0]?.message ?? cargoRes.message, /snapshot unavailable/i);

  // Garage hull switching via world.factionGarageByFaction
  fake.snapshot.world.factionGarageByFaction = {
    fac_1: {
      ships: [{ base_id: "earth_base", ship: { ship_id: "ship_garage_9", class_id: "corvette" } }],
    },
  };
  const hullRes = await service.runGoal({
    account: "b1",
    type: "ensure-hull",
    options: { systemId: "sol", poiId: "sol_earth", baseId: "earth_base", shipClass: "corvette", source: "garage" },
  });
  assert.equal(hullRes.success, true);
  assert.equal(b1.state.ship.id, "ship_garage_9");

  // ensure-marketbook with ratio tolerance (existing order at 104 vs target 100 -> 4% <= 5% ratio tolerance -> kept!)
  b1.state.own_buy_orders = [
    { order_id: "ord_ratio", item_id: "iron_ore", side: "buy", price_each: 104, quantity: 10, remaining: 10 },
  ];
  const ratioRes = await service.runGoal({
    account: "b1",
    type: "ensure-marketbook",
    options: {
      systemId: "sol",
      poiId: "sol_earth",
      baseId: "earth_base",
      targetOrders: [{ itemId: "iron_ore", side: "buy", price: 100, quantity: 10, deliverTo: "storage" }],
      priceTolerance: 0.05,
      toleranceMode: "ratio",
    },
  });
  assert.equal(ratioRes.success, true);
  assert.equal(ratioRes.alreadySatisfied, true);

  // ensure-marketbook with absolute tolerance > 1 (priceTolerance: 5 -> keeps 104 vs 100!)
  const absRes = await service.runGoal({
    account: "b1",
    type: "ensure-marketbook",
    options: {
      systemId: "sol",
      poiId: "sol_earth",
      baseId: "earth_base",
      targetOrders: [{ itemId: "iron_ore", side: "buy", price: 100, quantity: 10, deliverTo: "faction" }],
      priceTolerance: 5,
      toleranceMode: "absolute",
    },
  });
  assert.equal(absRes.success, true);
  assert.equal(absRes.alreadySatisfied, true);

  // ensure-marketbook places new buy order with deliverTo: "faction"
  b1.state.own_buy_orders = [];
  const placeRes = await service.runGoal({
    account: "b1",
    type: "ensure-marketbook",
    options: {
      systemId: "sol",
      poiId: "sol_earth",
      baseId: "earth_base",
      targetOrders: [{ itemId: "iron_ore", side: "buy", price: 100, quantity: 10, deliverTo: "faction" }],
    },
  });
  assert.equal(placeRes.success, true);
  const lastBuy = fake.dispatched[fake.dispatched.length - 1]!.actions[0] as {
    type: string;
    request: { deliver_to?: string };
  };
  assert.equal(lastBuy.type, "buy");
  assert.equal(lastBuy.request.deliver_to, "faction");
});

test("new primitives: ensure-docked, navigate-via-route(direct), pump-fuel-to-ship, withdraw-credits-from-faction, sell-items, loot-wreck, facility-job-add, commission-ship, transfer-ship, deliver-shipment payout", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({
    id: "b1",
    username: "AlphaOne",
    systemId: "sol",
    poiId: "sol_earth",
    dockedAt: null,
    fuel: 80,
    maxFuel: 100,
    credits: 500,
    factionId: "fac_1",
    cargo: { salvage_scrap: 5 },
  });
  fake.addBot({
    id: "b2",
    username: "BetaTwo",
    systemId: "sol",
    poiId: "sol_earth",
    dockedAt: null,
    fuel: 20,
    maxFuel: 100,
    factionId: "fac_1",
  });
  const b1 = fake.snapshot.fleet.bots["b1"]!;
  const b2 = fake.snapshot.fleet.bots["b2"]!;
  fake.snapshot.world.factionBySession["b1"] = { faction_id: "fac_1", treasury: 10_000 };
  b1.state.owned_ship_details = [
    { ship_id: "ship_1", class_id: "hauler", location_base_id: "earth_base", is_active: true },
    { ship_id: "ship_spare", class_id: "shuttle", location_base_id: "earth_base", is_active: false },
  ];

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  // 1. ensure-docked
  const dockRes = await service.runGoal({ account: "b1", type: "ensure-docked", options: {} });
  assert.equal(dockRes.success, true);
  assert.equal(b1.state.location.docked_at, "earth_base");

  // 2. withdraw-credits-from-faction
  const credRes = await service.runGoal({
    account: "b1",
    type: "withdraw-credits-from-faction",
    options: { quantity: 2500 },
  });
  assert.equal(credRes.success, true);
  assert.equal(b1.state.player.credits, 3000);
  assert.equal(fake.snapshot.world.factionBySession["b1"]!.treasury, 7500);

  // 3. sell-items (instant)
  const sellRes = await service.runGoal({
    account: "b1",
    type: "sell-items",
    options: { items: [{ itemId: "salvage_scrap", quantity: 5, minPrice: 20 }] },
  });
  assert.equal(sellRes.success, true);
  assert.equal(b1.state.cargo["salvage_scrap"], undefined);
  assert.equal(b1.state.player.credits, 3100);

  // 4. facility-job-add
  const facRes = await service.runGoal({
    account: "b1",
    type: "facility-job-add",
    options: {
      facilityId: "fac_refinery",
      recipeId: "refine_fuel",
      source: "faction",
      deliverTo: "faction",
    },
  });
  assert.equal(facRes.success, true);
  assert.ok(facRes.prayerRunId);
  assert.ok(facRes.data?.["response"]);

  // 5. commission-ship
  const commRes = await service.runGoal({
    account: "b1",
    type: "commission-ship",
    options: { shipClass: "corvette", provideMaterials: true },
  });
  assert.equal(commRes.success, true);

  // 6. transfer-ship (self -> faction)
  const xferShipRes = await service.runGoal({
    account: "b1",
    type: "transfer-ship",
    options: { shipId: "ship_spare", source: "self", target: "faction" },
  });
  assert.equal(xferShipRes.success, true);
  assert.equal(
    fake.snapshot.world.factionGarageByFaction?.["fac_1"]?.ships?.some((s) => s.ship.ship_id === "ship_spare"),
    true,
  );

  // 7. deliver-shipment extracts carrierPayout + prayerRunId
  const delRes = await service.runGoal({
    account: "b1",
    type: "deliver-shipment",
    options: { shipmentId: "ship_c1", packageId: "pkg_c1" },
  });
  assert.equal(delRes.success, true);
  assert.equal(delRes.data?.["carrierPayout"], 750);
  assert.ok(delRes.prayerRunId);

  // 8. pump-fuel-to-ship (requires undocked)
  await service.runGoal({ account: "b1", type: "ensure-undocked", options: {} });
  const pumpRes = await service.runGoal({
    account: "b1",
    type: "pump-fuel-to-ship",
    options: { target: "BetaTwo", quantity: 30 },
  });
  assert.equal(pumpRes.success, true);
  assert.equal(b1.state.fuel, 50);
  assert.equal(b2.state.fuel, 50);

  // 9. loot-wreck (undocked)
  const lootRes = await service.runGoal({
    account: "b1",
    type: "loot-wreck",
    options: { wreckId: "wreck_42", itemId: "raw_xeno_meat", quantity: 4 },
  });
  assert.equal(lootRes.success, true);
  assert.equal(b1.state.cargo["raw_xeno_meat"], 4);

  // 10. navigate-via-route with direct: true
  const navRes = await service.runGoal({
    account: "b1",
    type: "navigate-via-route",
    options: {
      route: ["sol", "alpha"],
      targetPoiId: "alpha_base",
      dock: true,
      fuelReserve: 10,
      direct: true,
    },
  });
  assert.equal(navRes.success, true);
  assert.equal(b1.state.location.system_id, "alpha");
  assert.equal(b1.state.location.docked_at, "alpha_base");
});

test("HTTP server: aborting POST /api/goals on client disconnect cancels in-flight Prayer run", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({
    id: "b1",
    username: "AlphaOne",
    systemId: "sol",
    poiId: "sol_earth",
    dockedAt: "earth_base",
  });
  fake.enqueueFault("b1", { kind: "delay", ms: 2000 });

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });
  const server = createSetpointHttpServer(service, { apiToken: "tok" });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const addr = server.address();
  assert.ok(addr && typeof addr === "object");
  const info = addr;

  try {
    const req = http.request({
      hostname: "127.0.0.1",
      port: info.port,
      path: "/api/goals",
      method: "POST",
      headers: {
        Authorization: "Bearer tok",
        "Content-Type": "application/json",
      },
    });
    req.on("error", () => {
      // Expected on destroy()
    });
    req.write(JSON.stringify({ account: "b1", type: "ensure-undocked", options: {} }));
    req.end();

    // Wait briefly so the server starts executing the delayed undock, then abort the socket
    await new Promise((r) => setTimeout(r, 60));
    req.destroy();

    // Wait briefly for cancel propagation
    await new Promise((r) => setTimeout(r, 120));
    assert.ok(fake.cancels.length >= 1, "Expected Prayer action run to be cancelled on HTTP disconnect");
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});
