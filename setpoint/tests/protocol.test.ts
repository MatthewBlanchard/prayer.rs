import assert from "node:assert/strict";
import test from "node:test";
import {
  alreadySatisfied,
  deprecatedGoalMessage,
  fleetOperation,
  GOAL_TYPES,
  GoalValidationError,
  LOOP_TYPES,
  reconciled,
  succeeded,
  validateGoalOptions,
  validateLoopOptions,
  validateLoopPatch,
  validateRoute,
} from "../src/protocol/index.js";

test("protocol: exports full goal and loop catalogs", () => {
  assert.ok(GOAL_TYPES.length >= 55);
  assert.deepEqual([...LOOP_TYPES], [
    "mining",
    "enhanced-mining",
    "salvage",
    "tow-salvage",
    "trading",
    "hauling",
    "storage-transfer",
    "exploration",
    "guard",
  ]);
  assert.match(deprecatedGoalMessage("craft-batch") ?? "", /DEPRECATED/);
  assert.equal(deprecatedGoalMessage("prepare-at-station"), undefined);
});

test("protocol: validates routes, goals, and loop patches", () => {
  const route = validateRoute(["sol", { systemId: "alpha", refuel: true }, "gamma"]);
  assert.equal(route.length, 3);
  assert.throws(() => validateRoute([]), /non-empty/);

  const nav = validateGoalOptions("navigate-to-system", { targetSystemId: "alpha", fuelReserve: 10 });
  assert.equal(nav.targetSystemId, "alpha");
  assert.equal(nav.fuelReserve, 10);

  assert.throws(
    () => validateGoalOptions("ensure-hull", { systemId: "sol", poiId: "sol_earth", baseId: "earth_base" }),
    GoalValidationError,
  );

  const loop = validateLoopOptions("mining", {
    miningSystemId: "sol",
    beltPoiId: "sol_belt",
    sellSystemId: "sol",
    sellStationPoiId: "sol_earth",
    sellBaseId: "earth_base",
    maxIterations: 2,
  });
  const patched = validateLoopPatch("mining", loop, { maxIterations: 5, repair: true });
  assert.equal(patched.maxIterations, 5);
  assert.equal(patched.repair, true);
  assert.equal(patched.beltPoiId, "sol_belt");
});

test("protocol: result helpers derive summary and alreadySatisfied", () => {
  const r1 = reconciled(
    [
      { id: "a", kind: "cargo", action: "none", ok: true },
      { id: "b", kind: "cargo", action: "none", ok: true },
    ],
    0,
  );
  assert.equal(r1.success, true);
  assert.equal(r1.alreadySatisfied, true);
  assert.deepEqual(r1.summary, { total: 2, changed: 0, unchanged: 2, failed: 0 });

  const r2 = reconciled(
    [
      { id: "a", kind: "cargo", action: "updated", ok: true },
      { id: "b", kind: "cargo", action: "none", ok: false, before: {}, message: "missing" },
    ],
    1,
  );
  assert.equal(r2.success, false);
  assert.equal(r2.alreadySatisfied, false);
  assert.deepEqual(r2.summary, { total: 2, changed: 1, unchanged: 0, failed: 1 });

  const fleet = fleetOperation({
    bot1: alreadySatisfied("ok"),
    bot2: succeeded("done", 2),
  });
  assert.equal(fleet.success, true);
  assert.equal(fleet.ticksUsed, 2);
  assert.deepEqual(fleet.summary, { total: 2, succeeded: 2, failed: 0 });
});
