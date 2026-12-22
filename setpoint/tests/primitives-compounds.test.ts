import assert from "node:assert/strict";
import test from "node:test";
import {
  type ReconcileResult,
  SetpointService,
} from "../src/index.js";
import { FakePrayerClient } from "./fake-prayer.js";

test("primitives: navigation, refuel hop, damaged facility rejection, and idempotency", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b1", username: "ScoutOne", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", fuel: 60, maxFuel: 100, hull: 75, maxHull: 100 });
  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  // Already in sol -> 0 ticks
  const noop = await service.runGoal({ account: "ScoutOne", type: "navigate-to-system", options: { targetSystemId: "sol" } });
  assert.equal(noop.success, true);
  assert.equal(noop.alreadySatisfied, true);
  assert.equal(noop.ticksUsed, 0);

  // Navigate via route with refuel hop in alpha -> ends in gamma with high fuel
  const routeRes = await service.runGoal({
    account: "b1",
    type: "navigate-via-route",
    options: { route: ["sol", { systemId: "alpha", refuel: true }, "gamma"] },
  });
  assert.equal(routeRes.success, true);
  assert.equal(fake.snapshot.fleet.bots["b1"]?.state.location.system_id, "gamma");
  assert.equal(fake.snapshot.fleet.bots["b1"]?.state.fuel, 95); // 100 at alpha minus 5 to gamma

  // Damaged repair facility prevents repair cleanly without dispatching action
  fake.snapshot.world.facilitiesByPoi["gamma_outpost"] = {
    current: {
      station_facilities: [
        { facility_id: "fac_rep", type: "repair", name: "Drydock", service: "repair", damaged: true },
      ],
    },
  };
  await service.runGoal({ account: "b1", type: "dock-at", options: { targetBaseId: "gamma_base", targetPoiId: "gamma_outpost" } });
  const beforeCalls = fake.dispatched.length;
  const repFail = await service.runGoal({ account: "b1", type: "ensure-repaired", options: {} });
  assert.equal(repFail.success, false);
  assert.match(repFail.message, /damaged/i);
  assert.equal(fake.dispatched.length, beforeCalls);
});

test("primitives: dock-at and go-to-poi execute quoteFuelRoutes stops and refuse unfeasible routes", async () => {
  const fake = new FakePrayerClient();
  // Case 1: Undocked at a station POI with 0 fuel (Tova Skyrail case) -> docks, refuels, then flies to target.
  fake.addBot({ id: "tova", systemId: "sol", poiId: "sol_earth", dockedAt: null, fuel: 0, maxFuel: 120 });
  // Case 2: Docked with 0 fuel and intermediate stop -> refuels at current station BEFORE undocking, then visits midway stop.
  fake.addBot({ id: "ossa", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", fuel: 0, maxFuel: 160 });
  // Case 3: Docked with 0 fuel and NO feasible route -> fails without undocking.
  fake.addBot({ id: "dry", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", fuel: 0, maxFuel: 160 });

  (fake.advanced.api as Record<string, unknown>).quoteFuelRoutes = async ({
    pilot,
    lanes,
  }: {
    pilot: string;
    lanes: readonly { from: string; to: string }[];
  }) =>
    lanes.map(() => {
      if (pilot === "dry") return null;
      if (pilot === "tova") {
        return {
          approach: { jumps: 2, stops: ["sol_earth"], arrivalFuel: 100 },
          loaded: { jumps: 0, stops: [], arrivalFuel: 100 },
        };
      }
      return {
        approach: { jumps: 2, stops: ["sol_earth", "alpha_hub"], arrivalFuel: 140 },
        loaded: { jumps: 0, stops: [], arrivalFuel: 140 },
      };
    });

  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  const tovaRes = await service.runGoal({
    account: "tova",
    type: "dock-at",
    options: { targetBaseId: "gamma_base", targetPoiId: "gamma_outpost" },
  });
  assert.equal(tovaRes.success, true);
  assert.equal(fake.snapshot.fleet.bots["tova"]?.state.fuel, 110);
  assert.equal(fake.snapshot.fleet.bots["tova"]?.state.location.docked_at, "gamma_base");
  const tovaActions = fake.dispatched.filter((d) => d.botId === "tova").flatMap((d) => d.actions.map((a) => a.type));
  assert.deepEqual(tovaActions, ["dock", "refuel", "undock", "jump", "jump", "dock"]);

  const ossaRes = await service.runGoal({
    account: "ossa",
    type: "go-to-poi",
    options: { targetPoiId: "gamma_outpost" },
  });
  assert.equal(ossaRes.success, true);
  assert.equal(fake.snapshot.fleet.bots["ossa"]?.state.location.poi_id, "gamma_outpost");
  assert.equal(fake.snapshot.fleet.bots["ossa"]?.state.location.docked_at, null);
  const ossaActions = fake.dispatched.filter((d) => d.botId === "ossa").flatMap((d) => d.actions.map((a) => a.type));
  // Refuels while still docked at sol_earth (no premature undock), travels to alpha_hub, docks, undocks, then goes to gamma_outpost.
  assert.deepEqual(ossaActions, ["refuel", "undock", "jump", "dock", "refuel", "undock", "jump"]);

  const beforeDry = fake.dispatched.length;
  const dryRes = await service.runGoal({
    account: "dry",
    type: "dock-at",
    options: { targetBaseId: "gamma_base", targetPoiId: "gamma_outpost" },
  });
  assert.equal(dryRes.success, false);
  assert.match(dryRes.message, /No fuel-feasible route to gamma_outpost with 0 fuel/i);
  assert.equal(fake.dispatched.length, beforeDry);
  assert.equal(fake.snapshot.fleet.bots["dry"]?.state.location.docked_at, "earth_base");
});

test("primitives: buy-items respects price cap, station book, and budget", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b1", credits: 250, cargoCapacity: 100 });
  fake.snapshot.world.stationMarkets["earth_base"] = {
    buy_orders: {},
    sell_orders: {
      fuel_cell: [
        { price_each: 20, quantity: 5 },
        { price_each: 50, quantity: 10 }, // above cap 25
      ],
    },
  };
  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  const res = await service.runGoal({
    account: "b1",
    type: "buy-items",
    options: { items: [{ itemId: "fuel_cell", maxPrice: 25, maxQuantity: 20 }] },
  });
  assert.equal(res.success, true);
  // Only 5 available <= 25
  assert.equal(fake.snapshot.fleet.bots["b1"]?.state.cargo["fuel_cell"], 5);
});

test("compounds: mining-run, mine-with-jettison, and sell-at-station", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "m1", systemId: "sol", poiId: "sol_earth", dockedAt: "earth_base", cargoCapacity: 50, fuel: 80, maxFuel: 100 });
  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  const mineRes = await service.runGoal({
    account: "m1",
    type: "mining-run",
    options: { systemId: "sol", beltPoiId: "sol_belt", resource: "iron_ore", fullThreshold: 0.9 },
  });
  assert.equal(mineRes.success, true);
  assert.equal(fake.snapshot.fleet.bots["m1"]?.state.cargo["iron_ore"], 50);

  const sellRes = await service.runGoal({
    account: "m1",
    type: "sell-at-station",
    options: { systemId: "sol", stationPoiId: "sol_earth", baseId: "earth_base", depositTarget: "faction", refuel: true },
  });
  assert.equal(sellRes.success, true);
  assert.equal(fake.snapshot.fleet.bots["m1"]?.state.cargo_used, 0);
  assert.equal(fake.snapshot.fleet.bots["m1"]?.state.fuel, 100);
});

test("reconcile: ensure-cargo handles partial storage, surplus, unlisted, and NEVER retries after reconcile", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({
    id: "h1",
    systemId: "sol",
    poiId: "sol_earth",
    dockedAt: "earth_base",
    cargo: { iron_ore: 30, scrap: 5 },
    cargoCapacity: 100,
  });
  fake.snapshot.world.factionStorageByFactionPoi["fac_1"] = {
    earth_base: { fuel_cell: 8, copper_ore: 50 },
  };
  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  const res = (await service.runGoal({
    account: "h1",
    type: "ensure-cargo",
    options: {
      systemId: "sol",
      poiId: "sol_earth",
      baseId: "earth_base",
      source: "faction",
      surplusTo: "faction",
      unlisted: "deposit",
      items: [
        { itemId: "iron_ore", quantity: 10 }, // surplus 20 -> deposit
        { itemId: "fuel_cell", quantity: 12 }, // only 8 in faction storage -> partial fail
        { itemId: "copper_ore", quantity: 15 }, // full fill
      ],
    },
  })) as ReconcileResult;

  assert.equal(res.success, false);
  assert.equal(res.summary.failed, 1);
  assert.equal(fake.snapshot.fleet.bots["h1"]?.state.cargo["scrap"], undefined);
  assert.equal(fake.snapshot.fleet.bots["h1"]?.state.cargo["iron_ore"], 10);
  assert.equal(fake.snapshot.fleet.bots["h1"]?.state.cargo["fuel_cell"], 8);
  assert.equal(fake.snapshot.fleet.bots["h1"]?.state.cargo["copper_ore"], 15);
  assert.equal(fake.snapshot.world.factionStorageByFactionPoi["fac_1"]?.["earth_base"]?.["iron_ore"], 20);

  // Now inject `disposition: "reconcile"` on a withdrawal and ensure ZERO blind retry!
  const beforeDispatch = fake.dispatched.length;
  fake.enqueueFault("h1", { kind: "reconcile", applyBeforeFail: true });
  const rec = (await service.runGoal({
    account: "h1",
    type: "ensure-cargo",
    options: {
      systemId: "sol",
      poiId: "sol_earth",
      baseId: "earth_base",
      source: "faction",
      items: [{ itemId: "copper_ore", quantity: 25 }],
    },
  })) as ReconcileResult;

  assert.equal(rec.success, false);
  assert.equal(rec.reconcileRequired, true);
  assert.equal(fake.dispatched.length, beforeDispatch + 1);
});

test("reconcile: ensure-hull, ensure-loadout, and ensure-marketbook", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({
    id: "m1",
    systemId: "sol",
    poiId: "sol_earth",
    dockedAt: "earth_base",
    credits: 50_000,
    cargo: { iron_ore: 40 },
    shipId: "ship_old",
    shipClass: "scout_mk1",
    installedModules: ["old_laser", "cargo_rack"],
    ownedShipDetails: [
      { ship_id: "ship_old", class_id: "scout_mk1", is_active: true, location_base_id: "earth_base" },
      { ship_id: "ship_hauler", class_id: "hauler_mk2", is_active: false, location_base_id: "earth_base" },
    ],
    ownBuyOrders: [
      { order_id: "ord_ok", item_id: "fuel_cell", side: "buy", price_each: 20, quantity: 10, remaining: 10 },
      { order_id: "ord_drift", item_id: "copper_ore", side: "buy", price_each: 10, quantity: 5, remaining: 5 },
      { order_id: "ord_extra", item_id: "junk_item", side: "buy", price_each: 5, quantity: 2, remaining: 2 },
    ],
  });
  fake.snapshot.world.factionStorageByFactionPoi["fac_1"] = {
    earth_base: { mining_laser_mk2: 2 },
  };
  const service = new SetpointService({ prayer: fake, executor: { pollMs: 5 } });

  // ensure-hull
  const hullRes = (await service.runGoal({
    account: "m1",
    type: "ensure-hull",
    options: { systemId: "sol", poiId: "sol_earth", baseId: "earth_base", shipClass: "hauler_mk2" },
  })) as ReconcileResult;
  assert.equal(hullRes.success, true);
  assert.equal(hullRes.summary.changed, 1);
  assert.equal(fake.snapshot.fleet.bots["m1"]?.state.ship.id, "ship_hauler");

  // ensure-loadout: strip old_laser to personal, keep cargo_rack, fit 2x mining_laser_mk2 from faction
  const loadRes = (await service.runGoal({
    account: "m1",
    type: "ensure-loadout",
    options: {
      systemId: "sol",
      poiId: "sol_earth",
      baseId: "earth_base",
      modules: ["cargo_rack", "mining_laser_mk2", "mining_laser_mk2"],
      uninstalledStorage: "personal",
    },
  })) as ReconcileResult;
  assert.equal(loadRes.success, true);
  assert.deepEqual(
    [...(fake.snapshot.fleet.bots["m1"]?.state.installed_modules ?? [])].sort(),
    ["cargo_rack", "mining_laser_mk2", "mining_laser_mk2"],
  );
  assert.equal(fake.snapshot.world.storageByPlayer["m1"]?.["earth_base"]?.["old_laser"], 1);

  // ensure-marketbook: keep ord_ok within tolerance, modify ord_drift, create sell order, cancel ord_extra
  const mbRes = (await service.runGoal({
    account: "m1",
    type: "ensure-marketbook",
    options: {
      priceTolerance: 1,
      cancelUnmatched: true,
      targetOrders: [
        { itemId: "fuel_cell", side: "buy", quantity: 10, price: 21 }, // within tolerance 1 -> none
        { itemId: "copper_ore", side: "buy", quantity: 5, price: 15 }, // modify -> updated
        { itemId: "iron_ore", side: "sell", quantity: 20, price: 30 }, // new sell -> created
      ],
    },
  })) as ReconcileResult;
  assert.equal(mbRes.success, true);
  assert.equal(mbRes.summary.unchanged, 1);
  assert.equal(mbRes.summary.changed, 3); // 1 updated + 1 created + 1 removed
  const buyIds = (fake.snapshot.fleet.bots["m1"]?.state.own_buy_orders ?? []).map((o) => o.order_id);
  assert.ok(buyIds.includes("ord_ok"));
  assert.ok(buyIds.includes("ord_drift"));
  assert.ok(!buyIds.includes("ord_extra"));
  assert.equal(fake.snapshot.fleet.bots["m1"]?.state.own_sell_orders?.length, 1);
});
