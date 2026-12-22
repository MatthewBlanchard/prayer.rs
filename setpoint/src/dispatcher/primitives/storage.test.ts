import test from "node:test";
import assert from "node:assert/strict";
import type { GoalContext } from "../goal-context.js";
import { loadFromStorage, withdrawFromFactionStorage, depositToStorage, depositToFactionStorage } from "./storage.js";

test("storage goals use the right inventory, direction, available stock and cargo limits", async () => {
  const bot = { state: { location: { docked_at: "base" }, cargo: { ore: 2 }, cargo_capacity: 7, cargo_used: 2 } };
  const requests: unknown[] = [];
  const ctx = {
    botId: "pilot",
    botEntry: async () => bot,
    snapshot: async () => ({ fleet: { bots: { pilot: bot } } }),
    accounts: {
      getPersonalStorageSnapshot: () => ({ ore: 3 }),
      getFactionStorageSnapshot: () => ({ ore: 8 }),
    },
    execute: async ([action]: { request: unknown }[]) => {
      requests.push(action!.request);
      return { ok: true };
    },
  } as unknown as GoalContext;
  const opts = { itemId: "ore", quantity: 6 };
  for (const [goal, from, to, quantity] of [
    [loadFromStorage({ itemId: "ore", maxQuantity: 4 }), "storage", "cargo", 3],
    [withdrawFromFactionStorage(opts), "faction", "cargo", 5],
    [depositToStorage(opts), "cargo", "storage", 2],
    [depositToFactionStorage(opts), "cargo", "faction", 2],
  ] as const) {
    assert.equal(await goal.isSatisfied(ctx), false);
    assert.equal((await goal.execute(ctx)).success, true);
    assert.deepEqual(requests.shift(), { from: { kind: from }, to: { kind: to }, subject: { kind: "item", id: "ore", quantity } });
  }
});
