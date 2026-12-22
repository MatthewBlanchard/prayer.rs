/**
 * Mining compound goals backed by stateless Prayer actions.
 */

import { prayerActions } from "../../prayer/types.js";
import type { GoalOptionsMap } from "../../protocol/goals.js";
import { alreadySatisfied, failed, type GoalResult, succeeded } from "../../protocol/results.js";
import {
  cargoQty,
  freeCargoCapacity,
  fromBatchFailure,
  type Goal,
  type GoalContext,
} from "../goal-context.js";
import { goToPoi, jettisonCargo, navigateToSystem } from "../primitives/index.js";
import { runSequence } from "../sequence.js";

function cargoFillRatio(cargoUsed: number, cargoCapacity: number): number {
  if (cargoCapacity <= 0) return 1;
  return cargoUsed / cargoCapacity;
}

export function mineUntilFull(opts: GoalOptionsMap["mine-until-full"] = {}): Goal {
  const threshold = opts.fullThreshold ?? 0.95;
  const maxAttempts = opts.maxAttempts ?? 100;

  return {
    name: opts.resource ? `mine-until-full(${opts.resource})` : "mine-until-full",
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return (
        freeCargoCapacity(entry) <= 0 ||
        cargoFillRatio(entry.state.cargo_used, entry.state.cargo_capacity) >= threshold
      );
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      let entry = await ctx.botEntry();
      if (
        freeCargoCapacity(entry) <= 0 ||
        cargoFillRatio(entry.state.cargo_used, entry.state.cargo_capacity) >= threshold
      ) {
        return alreadySatisfied(
          `Cargo already at ${entry.state.cargo_used}/${entry.state.cargo_capacity}`,
        );
      }

      let ticks = 0;
      for (let attempt = 1; attempt <= maxAttempts; attempt++) {
        if (ctx.isAborted()) {
          return failed(`Mining aborted after ${ticks} attempt(s)`, ticks);
        }

        const res = await ctx.execute([prayerActions.mine(opts.resource)], `mine attempt #${attempt}`);
        ticks += 1;
        if (!res.ok) {
          return fromBatchFailure(res, ticks);
        }

        entry = res.snapshot.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
        if (
          freeCargoCapacity(entry) <= 0 ||
          cargoFillRatio(entry.state.cargo_used, entry.state.cargo_capacity) >= threshold
        ) {
          return succeeded(
            `Mined until cargo reached ${entry.state.cargo_used}/${entry.state.cargo_capacity}`,
            ticks,
          );
        }
      }

      return succeeded(
        `Completed ${maxAttempts} mining attempts (cargo ${entry.state.cargo_used}/${entry.state.cargo_capacity})`,
        ticks,
      );
    },
  };
}

export function mineWithJettison(opts: GoalOptionsMap["mine-with-jettison"]): Goal {
  const maxRounds = opts.maxJettisonRounds ?? 5;
  const threshold = opts.fullThreshold ?? 0.95;

  return {
    name: `mine-with-jettison(${opts.junkItemIds.join(",")})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      const hasJunk = opts.junkItemIds.some((id) => cargoQty(entry, id) > 0);
      return (
        !hasJunk &&
        (freeCargoCapacity(entry) <= 0 ||
          cargoFillRatio(entry.state.cargo_used, entry.state.cargo_capacity) >= threshold)
      );
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      let ticks = 0;

      for (let round = 0; round <= maxRounds; round++) {
        const mineRes = await mineUntilFull({
          ...(opts.resource ? { resource: opts.resource } : {}),
          ...(opts.fullThreshold !== undefined ? { fullThreshold: opts.fullThreshold } : {}),
          ...(opts.maxAttempts !== undefined ? { maxAttempts: opts.maxAttempts } : {}),
        }).execute(ctx);
        ticks += mineRes.ticksUsed;
        if (!mineRes.success) {
          return failed(mineRes.message, ticks, { reconcileRequired: mineRes.reconcileRequired });
        }

        const entry = await ctx.botEntry();
        const junkPresent = opts.junkItemIds
          .map((itemId) => ({ itemId, qty: cargoQty(entry, itemId) }))
          .filter((j) => j.qty > 0);

        if (junkPresent.length === 0 || round === maxRounds) {
          return succeeded(
            `Mining with jettison complete after ${round + 1} round(s) (cargo ${entry.state.cargo_used}/${entry.state.cargo_capacity})`,
            ticks,
          );
        }

        for (const junk of junkPresent) {
          if (ctx.isAborted()) return failed("Aborted while jettisoning junk ore", ticks);
          const jetRes = await jettisonCargo({
            itemId: junk.itemId,
            quantity: junk.qty,
          }).execute(ctx);
          ticks += jetRes.ticksUsed;
          if (!jetRes.success) {
            return failed(jetRes.message, ticks, { reconcileRequired: jetRes.reconcileRequired });
          }
        }
      }

      return succeeded("Mining with jettison complete", ticks);
    },
  };
}

export function miningRun(opts: GoalOptionsMap["mining-run"]): Goal {
  return {
    name: `mining-run(${opts.beltPoiId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      return runSequence(
        this.name,
        [
          navigateToSystem({ targetSystemId: opts.systemId }),
          goToPoi({ targetPoiId: opts.beltPoiId }),
          mineUntilFull({
            ...(opts.resource ? { resource: opts.resource } : {}),
            ...(opts.fullThreshold !== undefined ? { fullThreshold: opts.fullThreshold } : {}),
            ...(opts.maxAttempts !== undefined ? { maxAttempts: opts.maxAttempts } : {}),
          }),
        ],
        ctx,
      );
    },
  };
}

export function enhancedMiningRun(opts: GoalOptionsMap["enhanced-mining-run"]): Goal {
  return {
    name: `enhanced-mining-run(${opts.beltPoiId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      return runSequence(
        this.name,
        [
          navigateToSystem({ targetSystemId: opts.systemId }),
          goToPoi({ targetPoiId: opts.beltPoiId }),
          mineWithJettison({
            junkItemIds: opts.junkItemIds,
            ...(opts.resource ? { resource: opts.resource } : {}),
            ...(opts.fullThreshold !== undefined ? { fullThreshold: opts.fullThreshold } : {}),
            ...(opts.maxAttempts !== undefined ? { maxAttempts: opts.maxAttempts } : {}),
            ...(opts.maxJettisonRounds !== undefined
              ? { maxJettisonRounds: opts.maxJettisonRounds }
              : {}),
          }),
        ],
        ctx,
      );
    },
  };
}
