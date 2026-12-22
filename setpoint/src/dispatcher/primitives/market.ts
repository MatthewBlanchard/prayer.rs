/**
 * Generic market order & instant trade primitives backed by stateless Prayer.
 * All pricing/budget constraints are strictly caller-supplied.
 */

import { prayerActions } from "../../prayer/types.js";
import type { GoalOptionsMap } from "../../protocol/goals.js";
import { alreadySatisfied, failed, type GoalResult, succeeded } from "../../protocol/results.js";
import {
  batchResultMeta,
  cargoQty,
  currentLocationKey,
  fromBatchFailure,
  type Goal,
  type GoalContext,
  maxUnitsForFreeCargo,
  playerCredits,
} from "../goal-context.js";

export function buyItems(opts: GoalOptionsMap["buy-items"]): Goal {
  return {
    name: `buy-items(${opts.items.map((i) => i.itemId).join(",")})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return opts.items.length === 0;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      if (opts.items.length === 0) {
        return alreadySatisfied("No items requested to buy");
      }

      let snap = await ctx.snapshot(true);
      let entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      let ticks = 0;
      let boughtTotal = 0;
      const loc = currentLocationKey(entry);
      const skipReasons: string[] = [];
      let lastMeta: { prayerRunId?: string; data?: Record<string, unknown> } = {};

      for (const spec of opts.items) {
        if (ctx.isAborted()) return failed("Aborted while buying items", ticks);

        const credits = playerCredits(entry);
        const maxAffordable = spec.maxPrice > 0 ? Math.floor(credits / spec.maxPrice) : 0;
        const capByCargo =
          spec.deliverTo && spec.deliverTo !== "cargo"
            ? Number.MAX_SAFE_INTEGER
            : maxUnitsForFreeCargo(snap, entry, spec.itemId);

        // If Prayer has a populated station market book, bound quantity by available listings <= maxPrice.
        // If no book (or an unpopulated empty book) is cached, allow an explicit maxQuantity to attempt live execution.
        const market = ctx.accounts.getStationMarket(snap, loc);
        let availableAtCap: number | undefined;
        if (market && Object.keys(market.sell_orders).length > 0) {
          const levels = market.sell_orders[spec.itemId] ?? [];
          availableAtCap = levels
            .filter((lvl) => lvl.price_each <= spec.maxPrice)
            .reduce((sum, lvl) => sum + lvl.quantity, 0);
        }

        const desired = spec.maxQuantity ?? availableAtCap ?? capByCargo;
        const qty = Math.min(
          desired,
          maxAffordable,
          capByCargo,
          availableAtCap ?? Number.MAX_SAFE_INTEGER,
        );

        if (qty <= 0) {
          if (maxAffordable <= 0) {
            skipReasons.push(`${spec.itemId}: insufficient credits (${credits} < ${spec.maxPrice})`);
          } else if (capByCargo <= 0) {
            skipReasons.push(`${spec.itemId}: no free cargo space`);
          } else {
            skipReasons.push(`${spec.itemId}: no sell listings <= ${spec.maxPrice}`);
          }
          continue;
        }

        const res = await ctx.execute(
          [
            prayerActions.buy({
              item: spec.itemId,
              quantity: qty,
              max_price: spec.maxPrice,
              place_order: false,
              deliver_to: spec.deliverTo ?? null,
            }),
          ],
          `buy ${qty}x ${spec.itemId} <= ${spec.maxPrice}`,
        );
        ticks += 1;
        if (!res.ok) return fromBatchFailure(res, ticks);
        lastMeta = batchResultMeta(res);

        boughtTotal += qty;
        snap = res.snapshot;
        entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      }

      if (boughtTotal === 0) {
        return failed(
          skipReasons.length > 0
            ? `No items purchased (${skipReasons.join("; ")})`
            : "No affordable/available listings matched buy-items caps",
          ticks,
        );
      }
      return succeeded(`Purchased ${boughtTotal} item unit(s)`, ticks, lastMeta);
    },
  };
}

export function sellItems(opts: GoalOptionsMap["sell-items"]): Goal {
  return {
    name: `sell-items(${opts.items.map((i) => i.itemId).join(",")})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return opts.items.every((spec) => cargoQty(entry, spec.itemId) === 0);
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      let entry = await ctx.botEntry();
      let ticks = 0;
      let soldTotal = 0;
      let lastMeta: { prayerRunId?: string; data?: Record<string, unknown> } = {};

      for (const spec of opts.items) {
        if (ctx.isAborted()) return failed("Aborted while selling items", ticks, lastMeta);
        const have = cargoQty(entry, spec.itemId);
        if (have <= 0) continue;
        const qty = spec.quantity !== undefined ? Math.min(have, spec.quantity) : have;
        if (qty <= 0) continue;

        const res = await ctx.execute(
          [
            prayerActions.sell({
              item: spec.itemId,
              quantity: qty,
              min_price: spec.minPrice ?? null,
              place_order: false,
            }),
          ],
          `sell ${qty}x ${spec.itemId}${spec.minPrice !== undefined ? ` >= ${spec.minPrice}` : ""}`,
        );
        ticks += 1;
        if (!res.ok) return fromBatchFailure(res, ticks);
        lastMeta = batchResultMeta(res);

        soldTotal += qty;
        entry = res.snapshot.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      }

      if (soldTotal === 0) {
        return alreadySatisfied("No matching cargo items to sell");
      }
      return succeeded(`Sold ${soldTotal} item unit(s)`, ticks, lastMeta);
    },
  };
}

export function listCargoForSale(opts: GoalOptionsMap["list-cargo-for-sale"]): Goal {
  return {
    name: `list-cargo-for-sale(${opts.items.map((i) => i.itemId).join(",")})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return opts.items.every((spec) => cargoQty(entry, spec.itemId) === 0);
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      let entry = await ctx.botEntry();
      let ticks = 0;
      let listedTotal = 0;
      let lastMeta: { prayerRunId?: string; data?: Record<string, unknown> } = {};

      for (const spec of opts.items) {
        if (ctx.isAborted()) return failed("Aborted while listing cargo", ticks);
        const qty = cargoQty(entry, spec.itemId);
        if (qty <= 0) continue;

        const res = await ctx.execute(
          [
            prayerActions.sell({
              item: spec.itemId,
              quantity: qty,
              min_price: spec.minPrice,
              place_order: true,
            }),
          ],
          `list ${qty}x ${spec.itemId} >= ${spec.minPrice}`,
        );
        ticks += 1;
        if (!res.ok) return fromBatchFailure(res, ticks);
        lastMeta = batchResultMeta(res);

        listedTotal += qty;
        entry = res.snapshot.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      }

      if (listedTotal === 0) {
        return alreadySatisfied("No matching cargo items to list for sale");
      }
      return succeeded(`Listed ${listedTotal} cargo unit(s) for sale`, ticks, lastMeta);
    },
  };
}

export function createBuyOrder(opts: GoalOptionsMap["create-buy-order"]): Goal {
  return {
    name: `create-buy-order(${opts.itemId}x${opts.quantity}@${opts.price})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      const totalCost = opts.quantity * opts.price;
      const credits = playerCredits(entry);
      if (credits < totalCost) {
        return failed(
          `Insufficient credits (${credits}) for buy order ${opts.quantity}x ${opts.itemId} @ ${opts.price} (need ${totalCost})`,
          0,
        );
      }

      const res = await ctx.execute(
        [
          prayerActions.buy({
            item: opts.itemId,
            quantity: opts.quantity,
            max_price: opts.price,
            place_order: true,
            deliver_to: opts.deliverTo ?? null,
          }),
        ],
        `create buy order ${opts.quantity}x ${opts.itemId} @ ${opts.price}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Created buy order for ${opts.quantity}x ${opts.itemId} @ ${opts.price}`,
        1,
        batchResultMeta(res),
      );
    },
  };
}

export function createSellOrder(opts: GoalOptionsMap["create-sell-order"]): Goal {
  return {
    name: `create-sell-order(${opts.itemId}x${opts.quantity}@${opts.price})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      const have = cargoQty(entry, opts.itemId);
      if (have < opts.quantity) {
        return failed(
          `Insufficient cargo (${have}) for sell order ${opts.quantity}x ${opts.itemId}`,
          0,
        );
      }

      const res = await ctx.execute(
        [
          prayerActions.sell({
            item: opts.itemId,
            quantity: opts.quantity,
            min_price: opts.price,
            place_order: true,
          }),
        ],
        `create sell order ${opts.quantity}x ${opts.itemId} @ ${opts.price}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Created sell order for ${opts.quantity}x ${opts.itemId} @ ${opts.price}`,
        1,
        batchResultMeta(res),
      );
    },
  };
}

export function cancelOrders(opts: GoalOptionsMap["cancel-orders"]): Goal {
  return {
    name: `cancel-orders(${opts.orderIds.length})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      if (opts.orderIds.length === 0) return true;
      const entry = await ctx.botEntry();
      const openIds = new Set<string>([
        ...(entry.state.own_buy_orders ?? []).map((o) => o.order_id),
        ...(entry.state.own_sell_orders ?? []).map((o) => o.order_id),
      ]);
      // Only consider satisfied if we actually know open orders and none of the requested IDs remain.
      if (entry.state.own_buy_orders === undefined && entry.state.own_sell_orders === undefined) {
        return false;
      }
      return opts.orderIds.every((id) => !openIds.has(id));
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      if (opts.orderIds.length === 0) {
        return alreadySatisfied("No order IDs specified to cancel");
      }

      let ticks = 0;
      let lastMeta: { prayerRunId?: string; data?: Record<string, unknown> } = {};
      for (const orderId of opts.orderIds) {
        if (ctx.isAborted()) return failed("Aborted while cancelling orders", ticks);
        const res = await ctx.execute(
          [prayerActions.cancelOrder({ order_id: orderId })],
          `cancel order ${orderId}`,
        );
        ticks += 1;
        if (!res.ok) return fromBatchFailure(res, ticks);
        lastMeta = batchResultMeta(res);
      }
      return succeeded(`Cancelled ${opts.orderIds.length} order(s)`, ticks, lastMeta);
    },
  };
}
