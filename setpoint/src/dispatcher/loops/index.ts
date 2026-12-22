/**
 * Declarative loop builders for all 9 Setpoint loop types on stateless Prayer.
 * Each builder returns a `makeGoals(iteration, currentOptions)` function so
 * live `PATCH /api/loops/:account` updates apply on the next iteration.
 */

import type { LoopOptionsMap, LoopType } from "../../protocol/loops.js";
import { alreadySatisfied, failed, type GoalResult, succeeded } from "../../protocol/results.js";
import {
  buyAtStation,
  enhancedMiningRun,
  loadAtStation,
  miningRun,
  prepareAtStation,
  processTowedWreck,
  sellAtStation,
  sellAtStationPriced,
  transferStorageToFaction,
  unloadAtStation,
} from "../compounds/index.js";
import type { Goal, GoalContext } from "../goal-context.js";
import { shipFuel, shipHull } from "../goal-context.js";
import {
  dockAt,
  goToPoi,
  navigateToSystem,
  salvageWreck,
  scan,
  survey,
  towWreck,
} from "../primitives/index.js";

export type LoopGoalFactory<T extends LoopType> = (
  iteration: number,
  options: LoopOptionsMap[T],
  ctx: GoalContext,
) => Goal[] | Promise<Goal[]>;

function salvageAllWrecksAtCurrentPoi(): Goal {
  return {
    name: "salvage-wrecks-at-poi",
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      const poiId = entry.state.location.poi_id ?? "";
      const wrecks = (snap.world.salvageByPoi?.[poiId]?.wrecks ?? []).filter(
        (w) => !w.towed_by_player_id,
      );
      if (wrecks.length === 0) {
        return alreadySatisfied(`No untowed wrecks observed at ${poiId}`);
      }

      let ticks = 0;
      let salvaged = 0;
      for (const w of wrecks) {
        if (ctx.isAborted()) return failed("Aborted during salvage loop", ticks);
        const res = await salvageWreck({ wreckId: w.id }).execute(ctx);
        ticks += res.ticksUsed;
        if (!res.success) {
          return failed(res.message, ticks, { reconcileRequired: res.reconcileRequired });
        }
        salvaged += 1;
      }
      return succeeded(`Salvaged ${salvaged} wreck(s) at ${poiId}`, ticks);
    },
  };
}

function towFirstWreckAtPoi(): Goal {
  return {
    name: "tow-first-wreck",
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return Boolean(entry.state.player.towing_wreck_id);
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);
      if (entry.state.player.towing_wreck_id) {
        return alreadySatisfied(`Already towing wreck ${entry.state.player.towing_wreck_id}`);
      }

      const poiId = entry.state.location.poi_id ?? "";
      const wrecks = (snap.world.salvageByPoi?.[poiId]?.wrecks ?? []).filter(
        (w) => !w.towed_by_player_id,
      );
      if (wrecks.length === 0) {
        return alreadySatisfied(`No untowed wrecks at ${poiId}`);
      }
      return towWreck({ wreckId: wrecks[0]!.id }).execute(ctx);
    },
  };
}

export function buildLoopGoals<T extends LoopType>(
  type: T,
  iteration: number,
  options: LoopOptionsMap[T],
  ctx: GoalContext,
): Goal[] | Promise<Goal[]> {
  switch (type) {
    case "mining": {
      const o = options as LoopOptionsMap["mining"];
      return [
        miningRun({
          systemId: o.miningSystemId,
          beltPoiId: o.beltPoiId,
          ...(o.resource ? { resource: o.resource } : {}),
          ...(o.fullThreshold !== undefined ? { fullThreshold: o.fullThreshold } : {}),
          ...(o.maxAttempts !== undefined ? { maxAttempts: o.maxAttempts } : {}),
        }),
        sellAtStation({
          systemId: o.sellSystemId,
          stationPoiId: o.sellStationPoiId,
          baseId: o.sellBaseId,
          refuel: true,
          ...(o.repair !== undefined ? { repair: o.repair } : {}),
          ...(o.depositTarget ? { depositTarget: o.depositTarget } : {}),
          ...(o.skipMarket !== undefined ? { skipMarket: o.skipMarket } : {}),
          ...(o.cashSource ? { cashSource: o.cashSource } : {}),
          ...(o.minCredits !== undefined ? { minCredits: o.minCredits } : {}),
        }),
      ];
    }

    case "enhanced-mining": {
      const o = options as LoopOptionsMap["enhanced-mining"];
      return [
        enhancedMiningRun({
          systemId: o.miningSystemId,
          beltPoiId: o.beltPoiId,
          junkItemIds: o.junkItemIds,
          ...(o.resource ? { resource: o.resource } : {}),
          ...(o.fullThreshold !== undefined ? { fullThreshold: o.fullThreshold } : {}),
          ...(o.maxAttempts !== undefined ? { maxAttempts: o.maxAttempts } : {}),
          ...(o.maxJettisonRounds !== undefined ? { maxJettisonRounds: o.maxJettisonRounds } : {}),
        }),
        sellAtStation({
          systemId: o.sellSystemId,
          stationPoiId: o.sellStationPoiId,
          baseId: o.sellBaseId,
          refuel: true,
          ...(o.repair !== undefined ? { repair: o.repair } : {}),
          ...(o.depositTarget ? { depositTarget: o.depositTarget } : {}),
          ...(o.skipMarket !== undefined ? { skipMarket: o.skipMarket } : {}),
          ...(o.cashSource ? { cashSource: o.cashSource } : {}),
          ...(o.minCredits !== undefined ? { minCredits: o.minCredits } : {}),
        }),
      ];
    }

    case "salvage": {
      const o = options as LoopOptionsMap["salvage"];
      return [
        navigateToSystem({ targetSystemId: o.salvageSystemId }),
        goToPoi({ targetPoiId: o.salvagePoiId }),
        scan(),
        salvageAllWrecksAtCurrentPoi(),
        sellAtStation({
          systemId: o.sellSystemId,
          stationPoiId: o.sellStationPoiId,
          baseId: o.sellBaseId,
          refuel: true,
          ...(o.repair !== undefined ? { repair: o.repair } : {}),
          ...(o.depositTarget ? { depositTarget: o.depositTarget } : {}),
          ...(o.skipMarket !== undefined ? { skipMarket: o.skipMarket } : {}),
          ...(o.cashSource ? { cashSource: o.cashSource } : {}),
          ...(o.minCredits !== undefined ? { minCredits: o.minCredits } : {}),
        }),
      ];
    }

    case "tow-salvage": {
      const o = options as LoopOptionsMap["tow-salvage"];
      return [
        prepareAtStation({
          systemId: o.yardSystemId,
          poiId: o.yardPoiId,
          baseId: o.yardBaseId,
          refuel: true,
          repair: true,
        }),
        navigateToSystem({ targetSystemId: o.wreckSystemId }),
        goToPoi({ targetPoiId: o.wreckPoiId }),
        scan(),
        towFirstWreckAtPoi(),
        processTowedWreck({
          yardSystemId: o.yardSystemId,
          yardPoiId: o.yardPoiId,
          yardBaseId: o.yardBaseId,
          ...(o.disposition ? { disposition: o.disposition } : {}),
          ...(o.storageTarget ? { storageTarget: o.storageTarget } : {}),
        }),
      ];
    }

    case "trading": {
      const o = options as LoopOptionsMap["trading"];
      return [
        buyAtStation({
          systemId: o.buyStation.systemId,
          poiId: o.buyStation.poiId,
          baseId: o.buyStation.baseId,
          items: o.items.map((i) => ({
            itemId: i.itemId,
            maxPrice: i.maxBuyPrice,
            ...(i.maxQuantity !== undefined ? { maxQuantity: i.maxQuantity } : {}),
          })),
          ...(o.refuel !== undefined ? { refuel: o.refuel } : {}),
        }),
        sellAtStationPriced({
          systemId: o.sellStation.systemId,
          stationPoiId: o.sellStation.stationPoiId,
          baseId: o.sellStation.baseId,
          items: o.items.map((i) => ({
            itemId: i.itemId,
            minPrice: i.minSellPrice,
          })),
          ...(o.refuel !== undefined ? { refuel: o.refuel } : {}),
        }),
      ];
    }

    case "hauling": {
      const o = options as LoopOptionsMap["hauling"];
      return [
        loadAtStation({
          systemId: o.source.systemId,
          poiId: o.source.poiId,
          baseId: o.source.baseId,
          sourceType: o.source.type,
          items: o.source.items,
          ...(o.refuel !== undefined ? { refuel: o.refuel } : {}),
        }),
        unloadAtStation({
          systemId: o.destination.systemId,
          poiId: o.destination.poiId,
          baseId: o.destination.baseId,
          destType: o.destination.type,
          ...(o.destination.targetPlayer ? { targetPlayer: o.destination.targetPlayer } : {}),
          ...(o.destination.items ? { items: o.destination.items } : {}),
          ...(o.refuel !== undefined ? { refuel: o.refuel } : {}),
        }),
      ];
    }

    case "storage-transfer": {
      const o = options as LoopOptionsMap["storage-transfer"];
      const steps: Goal[] = [
        navigateToSystem({ targetSystemId: o.systemId }),
        dockAt({ targetBaseId: o.baseId, targetPoiId: o.stationPoiId }),
        transferStorageToFaction({
          ...(o.excludeCredits !== undefined ? { excludeCredits: o.excludeCredits } : {}),
        }),
      ];
      if (o.refuel) {
        steps.push(
          prepareAtStation({
            systemId: o.systemId,
            poiId: o.stationPoiId,
            baseId: o.baseId,
            refuel: true,
          }),
        );
      }
      return steps;
    }

    case "exploration": {
      const o = options as LoopOptionsMap["exploration"];
      return buildExplorationIteration(iteration, o, ctx);
    }

    case "guard": {
      const o = options as LoopOptionsMap["guard"];
      return buildGuardIteration(o, ctx);
    }
  }
}

async function buildExplorationIteration(
  iteration: number,
  o: LoopOptionsMap["exploration"],
  ctx: GoalContext,
): Promise<Goal[]> {
  const entry = await ctx.botEntry();
  const { fuel, maxFuel } = shipFuel(entry);
  const { hull, maxHull } = shipHull(entry);
  const minFuel = o.minFuelReserve ?? Math.ceil(maxFuel * 0.25);
  const repairThresh = o.repairThreshold ?? 0.7;
  const needsService = fuel <= minFuel || (maxHull > 0 && hull / maxHull < repairThresh);

  const steps: Goal[] = [];
  if (needsService) {
    steps.push(
      prepareAtStation({
        systemId: o.systemId,
        poiId: o.stationPoiId,
        baseId: o.baseId,
        refuel: true,
        repair: true,
      }),
    );
  }

  const targets = o.targetSystems && o.targetSystems.length > 0 ? o.targetSystems : [o.systemId];
  const targetSys = targets[(iteration - 1) % targets.length]!;
  steps.push(navigateToSystem({ targetSystemId: targetSys, safe: true }));
  steps.push(o.survey ? survey() : scan());
  return steps;
}

async function buildGuardIteration(
  o: LoopOptionsMap["guard"],
  ctx: GoalContext,
): Promise<Goal[]> {
  const entry = await ctx.botEntry();
  const { fuel, maxFuel } = shipFuel(entry);
  const { hull, maxHull } = shipHull(entry);
  const repairThresh = o.repairThreshold ?? 0.75;
  const needsService =
    fuel <= Math.max(1, Math.floor(maxFuel * 0.2)) || (maxHull > 0 && hull / maxHull < repairThresh);

  const steps: Goal[] = [];
  if (needsService) {
    steps.push(
      prepareAtStation({
        systemId: o.homeSystemId,
        poiId: o.homeStationPoiId,
        baseId: o.homeBaseId,
        refuel: true,
        repair: true,
        ...(o.cashSource ? { cashSource: o.cashSource } : {}),
        ...(o.minCredits !== undefined ? { minCredits: o.minCredits } : {}),
      }),
    );
  }
  steps.push(navigateToSystem({ targetSystemId: o.guardSystemId }));
  steps.push(goToPoi({ targetPoiId: o.guardPoiId }));
  steps.push(scan());
  return steps;
}
