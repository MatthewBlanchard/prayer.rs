/**
 * Compound station, hauling, storage transfer, fuel rescue, and wreck-processing goals.
 */

import { prayerActions } from "../../prayer/types.js";
import type { GoalOptionsMap } from "../../protocol/goals.js";
import { alreadySatisfied, failed, type GoalResult, succeeded } from "../../protocol/results.js";
import {
  cargoMap,
  currentLocationKey,
  fromBatchFailure,
  type Goal,
  type GoalContext,
  playerCredits,
} from "../goal-context.js";
import {
  buyItems,
  depositToFactionStorage,
  disposeTowedWreck,
  dockAt,
  ensureCreditsFromFaction,
  ensureEmptyCargo,
  ensureFueled,
  ensureRepaired,
  giftToPlayer,
  goToPoi,
  listCargoForSale,
  loadFromFactionStorage,
  loadFromStorage,
  navigateToSystem,
  navigateViaRoute,
  sellOrDepositCargo,
} from "../primitives/index.js";
import { runSequence } from "../sequence.js";

function navToStationSteps(
  systemId: string,
  poiId: string,
  baseId: string,
  extra?: { route?: GoalOptionsMap["prepare-at-station"]["route"]; fuelReserve?: number },
): Goal[] {
  const nav =
    extra?.route && extra.route.length > 0
      ? navigateViaRoute({
          route: extra.route,
          ...(extra.fuelReserve !== undefined ? { fuelReserve: extra.fuelReserve } : {}),
        })
      : navigateToSystem({
          targetSystemId: systemId,
          ...(extra?.fuelReserve !== undefined ? { fuelReserve: extra.fuelReserve } : {}),
        });
  return [nav, dockAt({ targetBaseId: baseId, targetPoiId: poiId })];
}

export function prepareAtStation(opts: GoalOptionsMap["prepare-at-station"]): Goal {
  return {
    name: `prepare-at-station(${opts.baseId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const steps: Goal[] = [
        ...navToStationSteps(opts.systemId, opts.poiId, opts.baseId, {
          ...(opts.route ? { route: opts.route } : {}),
          ...(opts.fuelReserve !== undefined ? { fuelReserve: opts.fuelReserve } : {}),
        }),
      ];
      if (opts.cashSource === "faction") {
        steps.push(ensureCreditsFromFaction({ minCredits: opts.minCredits ?? 500 }));
      }
      if (opts.repair) {
        steps.push(ensureRepaired());
      }
      if (opts.refuel ?? true) {
        steps.push(
          ensureFueled({
            ...(opts.requireFullFuel ? { requireFull: true } : {}),
          }),
        );
      }
      return runSequence(this.name, steps, ctx);
    },
  };
}

export function sellAtStation(opts: GoalOptionsMap["sell-at-station"]): Goal {
  return {
    name: `sell-at-station(${opts.baseId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const steps: Goal[] = [...navToStationSteps(opts.systemId, opts.stationPoiId, opts.baseId)];
      if (opts.cashSource === "faction") {
        steps.push(ensureCreditsFromFaction({ minCredits: opts.minCredits ?? 500 }));
      }
      steps.push(
        sellOrDepositCargo({
          ...(opts.depositTarget ? { depositTarget: opts.depositTarget } : {}),
          ...(opts.skipMarket !== undefined ? { skipMarket: opts.skipMarket } : {}),
        }),
      );
      if (opts.repair) {
        steps.push(ensureRepaired());
      }
      if (opts.refuel ?? true) {
        steps.push(ensureFueled());
      }
      return runSequence(this.name, steps, ctx);
    },
  };
}

export function buyAtStation(opts: GoalOptionsMap["buy-at-station"]): Goal {
  return {
    name: `buy-at-station(${opts.baseId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const steps: Goal[] = [
        ...navToStationSteps(opts.systemId, opts.poiId, opts.baseId),
        buyItems({ items: opts.items }),
      ];
      if (opts.refuel ?? true) {
        steps.push(ensureFueled());
      }
      return runSequence(this.name, steps, ctx);
    },
  };
}

export function sellAtStationPriced(opts: GoalOptionsMap["sell-at-station-priced"]): Goal {
  return {
    name: `sell-at-station-priced(${opts.baseId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const steps: Goal[] = [
        ...navToStationSteps(opts.systemId, opts.stationPoiId, opts.baseId),
        listCargoForSale({ items: opts.items }),
      ];
      if (opts.refuel ?? true) {
        steps.push(ensureFueled());
      }
      return runSequence(this.name, steps, ctx);
    },
  };
}

export function loadAtStation(opts: GoalOptionsMap["load-at-station"]): Goal {
  return {
    name: `load-at-station(${opts.baseId}:${opts.sourceType})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const steps: Goal[] = [...navToStationSteps(opts.systemId, opts.poiId, opts.baseId)];
      if (opts.sourceType === "market") {
        steps.push(
          buyItems({
            items: opts.items.map((item) => ({
              itemId: item.itemId,
              maxPrice: item.maxPrice ?? Number.MAX_SAFE_INTEGER,
              ...(item.quantity !== undefined ? { maxQuantity: item.quantity } : {}),
            })),
          }),
        );
      } else if (opts.sourceType === "faction-storage") {
        for (const item of opts.items) {
          steps.push(
            loadFromFactionStorage({
              itemId: item.itemId,
              ...(item.quantity !== undefined ? { maxQuantity: item.quantity } : {}),
            }),
          );
        }
      } else {
        for (const item of opts.items) {
          steps.push(
            loadFromStorage({
              itemId: item.itemId,
              ...(item.quantity !== undefined ? { maxQuantity: item.quantity } : {}),
            }),
          );
        }
      }
      if (opts.refuel ?? true) {
        steps.push(ensureFueled());
      }
      return runSequence(this.name, steps, ctx);
    },
  };
}

export function unloadAtStation(opts: GoalOptionsMap["unload-at-station"]): Goal {
  return {
    name: `unload-at-station(${opts.baseId}:${opts.destType})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const steps: Goal[] = [...navToStationSteps(opts.systemId, opts.poiId, opts.baseId)];
      if (opts.destType === "personal-storage") {
        steps.push(ensureEmptyCargo({ depositTarget: "personal" }));
      } else if (opts.destType === "faction-storage") {
        steps.push(ensureEmptyCargo({ depositTarget: "faction" }));
      } else if (opts.destType === "market") {
        if (opts.items && opts.items.length > 0) {
          steps.push(
            listCargoForSale({
              items: opts.items.map((i) => ({
                itemId: i.itemId,
                minPrice: i.minPrice ?? 1,
              })),
            }),
          );
        } else {
          steps.push(sellOrDepositCargo({ depositTarget: "personal", skipMarket: false }));
        }
      } else if (opts.destType === "gift") {
        if (!opts.targetPlayer) {
          return failed("unload-at-station with destType 'gift' requires targetPlayer", 0);
        }
        const targetPlayer = opts.targetPlayer;
        steps.push({
          name: `gift-all-cargo(${targetPlayer})`,
          async isSatisfied(gctx: GoalContext): Promise<boolean> {
            return Object.keys(cargoMap(await gctx.botEntry())).length === 0;
          },
          async execute(gctx: GoalContext): Promise<GoalResult> {
            const cargo = cargoMap(await gctx.botEntry());
            const entries = Object.entries(cargo);
            if (entries.length === 0) return alreadySatisfied("No cargo to gift");
            const giftSteps = entries.map(([itemId, quantity]) =>
              giftToPlayer({ targetName: targetPlayer, itemId, quantity }),
            );
            return runSequence(`gift-all-cargo(${targetPlayer})`, giftSteps, gctx);
          },
        });
      }
      if (opts.refuel ?? true) {
        steps.push(ensureFueled());
      }
      return runSequence(this.name, steps, ctx);
    },
  };
}

export function transferStorageToFaction(
  opts: GoalOptionsMap["transfer-storage-to-faction"] = {},
): Goal {
  return {
    name: "transfer-storage-to-faction",
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return false;
      const personal = ctx.accounts.getPersonalStorage(snap, ctx.botId, currentLocationKey(entry));
      const hasItems = Object.values(personal).some((qty) => qty > 0);
      const hasCredits = !opts.excludeCredits && playerCredits(entry) > 0;
      return !hasItems && !hasCredits;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      const loc = currentLocationKey(entry);
      const personal = ctx.accounts.getPersonalStorage(snap, ctx.botId, loc);
      const items = Object.entries(personal).filter(([, qty]) => qty > 0);
      const credits = opts.excludeCredits ? 0 : playerCredits(entry);

      if (items.length === 0 && credits <= 0) {
        return alreadySatisfied(`Personal storage at ${loc} already empty`);
      }

      let ticks = 0;
      for (const [itemId, qty] of items) {
        if (ctx.isAborted()) return failed("Aborted during transfer-storage-to-faction", ticks);
        const res = await ctx.execute(
          [
            prayerActions.transfer({
              from: { kind: "storage" },
              to: { kind: "faction" },
              subject: { kind: "item", id: itemId, quantity: qty },
            }),
          ],
          `transfer ${qty}x ${itemId} storage->faction`,
        );
        ticks += 1;
        if (!res.ok) return fromBatchFailure(res, ticks);
      }

      if (credits > 0) {
        const res = await ctx.execute(
          [
            prayerActions.transfer({
              from: { kind: "cargo" },
              to: { kind: "faction" },
              subject: { kind: "credits", quantity: credits },
            }),
          ],
          `deposit ${credits} credits to faction`,
        );
        ticks += 1;
        if (!res.ok) return fromBatchFailure(res, ticks);
      }

      return succeeded(
        `Transferred ${items.length} item stack(s)${credits > 0 ? ` and ${credits} credits` : ""} to faction`,
        ticks,
      );
    },
  };
}

export function fuelRescue(opts: GoalOptionsMap["fuel-rescue"]): Goal {
  const itemId = opts.itemId ?? "fuel_cell";
  const quantity = opts.quantity ?? 10;
  return {
    name: `fuel-rescue(${opts.targetUsername})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      return runSequence(
        this.name,
        [
          navigateToSystem({ targetSystemId: opts.systemId }),
          goToPoi({ targetPoiId: opts.poiId }),
          giftToPlayer({ targetName: opts.targetUsername, itemId, quantity }),
        ],
        ctx,
      );
    },
  };
}

export function processTowedWreck(opts: GoalOptionsMap["process-towed-wreck"]): Goal {
  const disposition = opts.disposition ?? "scrap";
  const storageTarget = opts.storageTarget ?? "personal";
  return {
    name: `process-towed-wreck(${opts.yardBaseId}:${disposition})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return !entry.state.player.towing_wreck_id;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      if (!entry.state.player.towing_wreck_id) {
        return alreadySatisfied("Not towing any wreck");
      }
      const steps: Goal[] = [
        ...navToStationSteps(opts.yardSystemId, opts.yardPoiId, opts.yardBaseId),
        disposeTowedWreck({ disposition }),
      ];
      if (disposition === "scrap") {
        steps.push(ensureEmptyCargo({ depositTarget: storageTarget }));
      }
      return runSequence(this.name, steps, ctx);
    },
  };
}

// Re-export helper used by tests/consumers if needed.
export { depositToFactionStorage };
