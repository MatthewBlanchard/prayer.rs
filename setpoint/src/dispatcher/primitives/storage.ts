/**
 * Cargo, personal storage, faction storage, treasury, ship transfer, and gifting primitives
 * backed by stateless Prayer `transfer` and `sell` actions.
 */

import { prayerActions, type TransferEndpoint } from "../../prayer/types.js";
import type { GoalOptionsMap } from "../../protocol/goals.js";
import { alreadySatisfied, failed, type GoalResult, succeeded } from "../../protocol/results.js";
import {
  batchResultMeta,
  cargoMap,
  cargoQty,
  currentLocationKey,
  fromBatchFailure,
  type Goal,
  type GoalContext,
  maxUnitsForFreeCargo,
  playerCredits,
} from "../goal-context.js";

function storageEndpoint(target: "personal" | "faction" | "self"): TransferEndpoint {
  return target === "faction" ? { kind: "faction" } : { kind: "storage" };
}

export function ensureEmptyCargo(opts: GoalOptionsMap["ensure-empty-cargo"] = {}): Goal {
  const target = opts.depositTarget ?? "personal";
  return {
    name: `ensure-empty-cargo(${target})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return Object.keys(cargoMap(entry)).length === 0;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      if (Object.keys(cargoMap(entry)).length === 0) {
        return alreadySatisfied("Cargo is already empty");
      }
      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: { kind: "cargo" },
            to: storageEndpoint(target),
            subject: { kind: "all_cargo" },
          }),
        ],
        `deposit all cargo to ${target} storage`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Deposited cargo to ${target} storage`, 1, batchResultMeta(res));
    },
  };
}

export function sellOrDepositCargo(opts: GoalOptionsMap["sell-or-deposit-cargo"] = {}): Goal {
  const target = opts.depositTarget ?? "personal";
  const skipMarket = opts.skipMarket ?? false;

  return {
    name: `sell-or-deposit-cargo(${target})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return Object.keys(cargoMap(entry)).length === 0;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      let entry = await ctx.botEntry();
      const initial = cargoMap(entry);
      if (Object.keys(initial).length === 0) {
        return alreadySatisfied("Cargo is already empty");
      }

      let ticks = 0;
      let lastMeta: { prayerRunId?: string; data?: Record<string, unknown> } = {};
      if (!skipMarket) {
        for (const [itemId, qty] of Object.entries(initial)) {
          if (ctx.isAborted()) return failed("Aborted while selling cargo", ticks);
          const sellRes = await ctx.execute(
            [
              prayerActions.sell({
                item: itemId,
                quantity: qty,
                min_price: null,
                place_order: false,
              }),
            ],
            `sell ${qty}x ${itemId}`,
          );
          ticks += 1;
          if (!sellRes.ok) {
            if (sellRes.uncertain || sellRes.disposition === "reconcile") {
              return fromBatchFailure(sellRes, ticks);
            }
            // Non-uncertain market rejection (e.g., no buy orders): fall through to deposit.
          } else {
            lastMeta = batchResultMeta(sellRes);
          }
        }
        entry = await ctx.botEntry();
      }

      const remaining = cargoMap(entry);
      if (Object.keys(remaining).length > 0) {
        const depRes = await ctx.execute(
          [
            prayerActions.transfer({
              from: { kind: "cargo" },
              to: storageEndpoint(target),
              subject: { kind: "all_cargo" },
            }),
          ],
          `deposit remaining cargo to ${target} storage`,
        );
        ticks += 1;
        if (!depRes.ok) return fromBatchFailure(depRes, ticks);
        lastMeta = batchResultMeta(depRes);
      }

      return succeeded(
        skipMarket ? `Deposited cargo to ${target} storage` : `Sold/deposited cargo (${target})`,
        ticks,
        lastMeta,
      );
    },
  };
}

export function jettisonCargo(opts: GoalOptionsMap["jettison-cargo"]): Goal {
  return {
    name: `jettison-cargo(${opts.itemId}x${opts.quantity})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return cargoQty(entry, opts.itemId) === 0;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      const have = cargoQty(entry, opts.itemId);
      if (have === 0) {
        return alreadySatisfied(`No ${opts.itemId} in cargo to jettison`);
      }
      const qty = Math.min(have, opts.quantity);
      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: { kind: "cargo" },
            to: { kind: "space", id: null },
            subject: { kind: "item", id: opts.itemId, quantity: qty },
          }),
        ],
        `jettison ${qty}x ${opts.itemId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Jettisoned ${qty}x ${opts.itemId}`, 1, batchResultMeta(res));
    },
  };
}

export function loadFromStorage(opts: GoalOptionsMap["load-from-storage"]): Goal {
  return withdrawal("personal", opts.itemId, opts.maxQuantity);
}

export function withdrawFromFactionStorage(opts: GoalOptionsMap["withdraw-from-faction-storage"]): Goal {
  return withdrawal("faction", opts.itemId, opts.quantity);
}

function withdrawal(source: "personal" | "faction", itemId: string, limit?: number): Goal {
  const faction = source === "faction";
  const snapshot = faction ? "getFactionStorageSnapshot" : "getPersonalStorageSnapshot";
  const verb = faction ? "withdraw" : "load";
  return {
    name: `${faction ? "withdraw-from-faction-storage" : "load-from-storage"}(${itemId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return false;
      const storage = ctx.accounts[snapshot](
        snap,
        ctx.botId,
        currentLocationKey(entry),
      );
      if (!storage) return false;
      const available = storage[itemId] ?? 0;
      return available === 0 || maxUnitsForFreeCargo(snap, entry, itemId) === 0;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      const loc = currentLocationKey(entry);
      const storage = ctx.accounts[snapshot](snap, ctx.botId, loc);
      const maxFit = maxUnitsForFreeCargo(snap, entry, itemId);
      if (maxFit <= 0) {
        return failed(`No free cargo space to ${verb} ${itemId}`, 0);
      }

      let qty: number;
      if (storage !== null) {
        const available = storage[itemId] ?? 0;
        qty = Math.min(available, maxFit, limit ?? available);
        if (qty <= 0) {
          return alreadySatisfied(`No ${itemId} in ${source} storage at ${loc}`);
        }
      } else {
        if (limit === undefined) {
          return failed(
            `${faction ? "Faction" : "Personal"} storage snapshot unavailable at ${loc}; specify ${faction ? "quantity to attempt withdrawal" : "maxQuantity to attempt load"}`,
            0,
          );
        }
        qty = Math.min(limit, maxFit);
      }

      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: storageEndpoint(source),
            to: { kind: "cargo" },
            subject: { kind: "item", id: itemId, quantity: qty },
          }),
        ],
        `${verb} ${qty}x ${itemId} from ${source} storage`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`${faction ? "Withdrew" : "Loaded"} ${qty}x ${itemId} from ${source} storage`, 1, batchResultMeta(res));
    },
  };
}

export function depositToStorage(opts: GoalOptionsMap["deposit-to-storage"]): Goal {
  return deposit("personal", opts);
}

export function depositToFactionStorage(opts: GoalOptionsMap["deposit-to-faction-storage"]): Goal {
  return deposit("faction", opts);
}

function deposit(target: "personal" | "faction", opts: GoalOptionsMap["deposit-to-storage"]): Goal {
  return {
    name: `${target === "personal" ? "deposit-to-storage" : "deposit-to-faction-storage"}(${opts.itemId}x${opts.quantity})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return cargoQty(entry, opts.itemId) === 0;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      const have = cargoQty(entry, opts.itemId);
      if (have === 0) {
        return alreadySatisfied(`No ${opts.itemId} in cargo to deposit`);
      }
      const qty = Math.min(have, opts.quantity);
      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: { kind: "cargo" },
            to: storageEndpoint(target),
            subject: { kind: "item", id: opts.itemId, quantity: qty },
          }),
        ],
        `deposit ${qty}x ${opts.itemId} to ${target} storage`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Deposited ${qty}x ${opts.itemId} to ${target} storage`, 1, batchResultMeta(res));
    },
  };
}

export function loadFromFactionStorage(opts: GoalOptionsMap["load-from-faction-storage"]): Goal {
  return withdrawFromFactionStorage({
    itemId: opts.itemId,
    ...(opts.maxQuantity !== undefined ? { quantity: opts.maxQuantity } : {}),
  });
}

export function transferStorage(opts: GoalOptionsMap["transfer-storage"]): Goal {
  return {
    name: `transfer-storage(${opts.source}->${opts.target}:${opts.itemId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      if (opts.source === opts.target) return true;
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return false;
      const loc = currentLocationKey(entry);
      const src =
        opts.source === "faction"
          ? ctx.accounts.getFactionStorageSnapshot(snap, ctx.botId, loc)
          : ctx.accounts.getPersonalStorageSnapshot(snap, ctx.botId, loc);
      if (!src) return false;
      return (src[opts.itemId] ?? 0) === 0;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      if (opts.source === opts.target) {
        return alreadySatisfied("Source and target storage are identical");
      }
      let snap = await ctx.snapshot(true);
      let entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      const loc = currentLocationKey(entry);
      const src =
        opts.source === "faction"
          ? ctx.accounts.getFactionStorageSnapshot(snap, ctx.botId, loc)
          : ctx.accounts.getPersonalStorageSnapshot(snap, ctx.botId, loc);

      let totalQty: number;
      if (src !== null) {
        const available = src[opts.itemId] ?? 0;
        totalQty = Math.min(available, opts.quantity ?? available);
        if (totalQty <= 0) {
          return alreadySatisfied(`No ${opts.itemId} in ${opts.source} storage at ${loc}`);
        }
      } else {
        if (opts.quantity === undefined) {
          return failed(
            `Source ${opts.source} storage snapshot unavailable at ${loc}; specify quantity to attempt transfer`,
            0,
          );
        }
        totalQty = opts.quantity;
      }

      let remaining = totalQty;
      let transferred = 0;
      let ticks = 0;
      let lastMeta: { prayerRunId?: string; data?: Record<string, unknown> } = {};

      while (remaining > 0) {
        if (ctx.isAborted()) {
          return failed(
            `Aborted transfer of ${opts.itemId} after ${transferred}/${totalQty} unit(s)`,
            ticks,
            lastMeta,
          );
        }
        const maxChunk = maxUnitsForFreeCargo(snap, entry, opts.itemId);
        if (maxChunk <= 0) {
          return failed(
            `No free cargo space to transfer ${opts.itemId} (${transferred}/${totalQty} completed)`,
            ticks,
            lastMeta,
          );
        }
        const chunk = Math.min(remaining, maxChunk);
        const subject = { kind: "item" as const, id: opts.itemId, quantity: chunk };
        const res = await ctx.execute(
          [
            prayerActions.transfer({
              from: storageEndpoint(opts.source),
              to: { kind: "cargo" },
              subject,
            }),
            prayerActions.transfer({
              from: { kind: "cargo" },
              to: storageEndpoint(opts.target),
              subject,
            }),
          ],
          `transfer ${chunk}x ${opts.itemId} ${opts.source}->${opts.target}`,
        );
        ticks += 1;
        if (!res.ok) return fromBatchFailure(res, ticks);
        lastMeta = batchResultMeta(res);
        transferred += chunk;
        remaining -= chunk;
        if (remaining > 0) {
          snap = res.snapshot;
          entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
        }
      }

      return succeeded(
        `Transferred ${transferred}x ${opts.itemId} from ${opts.source} to ${opts.target}`,
        ticks,
        lastMeta,
      );
    },
  };
}

export function transferShip(opts: GoalOptionsMap["transfer-ship"]): Goal {
  return {
    name: `transfer-ship(${opts.source}->${opts.target}:${opts.shipId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return opts.source === opts.target;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      if (opts.source === opts.target) {
        return alreadySatisfied("Source and target ship storage are identical");
      }
      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: storageEndpoint(opts.source),
            to: storageEndpoint(opts.target),
            subject: { kind: "ship", id: opts.shipId },
          }),
        ],
        `transfer ship ${opts.shipId} ${opts.source}->${opts.target}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Transferred ship ${opts.shipId} from ${opts.source} to ${opts.target}`,
        1,
        batchResultMeta(res),
      );
    },
  };
}

export function ensureCreditsFromFaction(
  opts: GoalOptionsMap["ensure-credits-from-faction"] = {},
): Goal {
  const minCredits = opts.minCredits ?? 500;
  return {
    name: `ensure-credits-from-faction(${minCredits})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return playerCredits(entry) >= minCredits;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      const current = playerCredits(entry);
      if (current >= minCredits) {
        return alreadySatisfied(`Credits (${current}) already >= ${minCredits}`);
      }

      const needed = Math.ceil(minCredits - current);
      const treasury = ctx.accounts.getFactionTreasury(snap, ctx.botId);
      if (treasury !== null && treasury < needed) {
        return failed(
          `Faction treasury (${treasury}) insufficient to withdraw ${needed} credits`,
          0,
        );
      }

      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: { kind: "faction" },
            to: { kind: "cargo" },
            subject: { kind: "credits", quantity: needed },
          }),
        ],
        `withdraw ${needed} credits from faction treasury`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Withdrew ${needed} credits from faction treasury`, 1, batchResultMeta(res));
    },
  };
}

export function withdrawCreditsFromFaction(
  opts: GoalOptionsMap["withdraw-credits-from-faction"],
): Goal {
  return {
    name: `withdraw-credits-from-faction(${opts.quantity})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      const treasury = ctx.accounts.getFactionTreasury(snap, ctx.botId);
      if (treasury !== null && treasury < opts.quantity) {
        return failed(
          `Faction treasury (${treasury}) insufficient to withdraw ${opts.quantity} credits`,
          0,
        );
      }

      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: { kind: "faction" },
            to: { kind: "cargo" },
            subject: { kind: "credits", quantity: opts.quantity },
          }),
        ],
        `withdraw ${opts.quantity} credits from faction treasury`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Withdrew ${opts.quantity} credits from faction treasury`,
        1,
        batchResultMeta(res),
      );
    },
  };
}

export function depositCreditsToFaction(opts: GoalOptionsMap["deposit-credits-to-faction"]): Goal {
  return {
    name: `deposit-credits-to-faction(${opts.quantity})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return playerCredits(entry) === 0;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      const have = playerCredits(entry);
      if (have <= 0) {
        return alreadySatisfied("No credits available to deposit");
      }
      const qty = Math.min(have, opts.quantity);
      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: { kind: "cargo" },
            to: { kind: "faction" },
            subject: { kind: "credits", quantity: qty },
          }),
        ],
        `deposit ${qty} credits to faction treasury`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Deposited ${qty} credits to faction treasury`, 1, batchResultMeta(res));
    },
  };
}

export function giftToPlayer(opts: GoalOptionsMap["gift-to-player"]): Goal {
  return {
    name: `gift-to-player(${opts.targetName})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      if (opts.credits) {
        const have = playerCredits(entry);
        if (have < opts.quantity) {
          return failed(`Cannot gift ${opts.quantity} credits: only ${have} available`, 0);
        }
        const res = await ctx.execute(
          [
            prayerActions.transfer({
              from: { kind: "cargo" },
              to: { kind: "player", id: opts.targetName },
              subject: { kind: "credits", quantity: opts.quantity },
            }),
          ],
          `gift ${opts.quantity} credits to ${opts.targetName}`,
        );
        if (!res.ok) return fromBatchFailure(res, 1);
        return succeeded(`Gifted ${opts.quantity} credits to ${opts.targetName}`, 1, batchResultMeta(res));
      }

      if (!opts.itemId) {
        return failed("gift-to-player requires 'itemId' unless 'credits: true'", 0);
      }
      const fromKind = opts.from ?? "cargo";
      if (fromKind === "cargo") {
        const have = cargoQty(entry, opts.itemId);
        if (have < opts.quantity) {
          return failed(`Cannot gift ${opts.quantity}x ${opts.itemId}: only ${have} in cargo`, 0);
        }
      }
      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: { kind: fromKind },
            to: { kind: "player", id: opts.targetName },
            subject: { kind: "item", id: opts.itemId, quantity: opts.quantity },
          }),
        ],
        `gift ${opts.quantity}x ${opts.itemId} to ${opts.targetName}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Gifted ${opts.quantity}x ${opts.itemId} to ${opts.targetName}`,
        1,
        batchResultMeta(res),
      );
    },
  };
}
