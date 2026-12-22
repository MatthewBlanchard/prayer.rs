/**
 * Ship service & fitting primitives backed by stateless Prayer actions.
 */

import { prayerActions, type StateSnapshot } from "../../prayer/types.js";
import type { GoalOptionsMap } from "../../protocol/goals.js";
import { alreadySatisfied, failed, type GoalResult, succeeded } from "../../protocol/results.js";
import {
  batchResultMeta,
  cargoQty,
  currentLocationKey,
  fromBatchFailure,
  type Goal,
  type GoalContext,
  isDocked,
  shipFuel,
  shipHull,
} from "../goal-context.js";

function findDamagedFacilityService(
  snap: StateSnapshot,
  poiId: string | null | undefined,
  serviceName: string,
): string | null {
  if (!poiId) return null;
  const facSnap = snap.world.facilitiesByPoi[poiId]?.current;
  if (!facSnap) return null;
  const all = [
    ...(facSnap.station_facilities ?? []),
    ...(facSnap.faction_facilities ?? []),
    ...(facSnap.player_facilities ?? []),
  ];
  const matching = all.filter(
    (f) => f.service === serviceName || f.faction_service === serviceName || f.type === serviceName,
  );
  if (matching.length === 0) return null;
  const healthy = matching.find((f) => !f.damaged && !f.under_construction && !f.dismantling);
  if (healthy) return null;
  const damaged = matching.find((f) => f.damaged);
  return damaged ? `${damaged.name || damaged.type} (${damaged.facility_id}) is damaged` : null;
}

export function ensureFueled(opts: GoalOptionsMap["ensure-fueled"] = {}): Goal {
  return {
    name: opts.deltaFuel !== undefined ? `ensure-fueled(+${opts.deltaFuel})` : "ensure-fueled",
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      const { fuel, maxFuel } = shipFuel(entry);
      if (opts.deltaFuel !== undefined) {
        return maxFuel > 0 && fuel >= maxFuel;
      }
      const target = opts.requireFull ? maxFuel : (opts.targetFuel ?? maxFuel);
      return fuel >= target;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      const { fuel, maxFuel } = shipFuel(entry);

      if (opts.deltaFuel !== undefined) {
        if (maxFuel > 0 && fuel >= maxFuel) {
          return alreadySatisfied(`Fuel already full (${fuel}/${maxFuel})`);
        }
        const damagedMsg = findDamagedFacilityService(snap, entry.state.location.poi_id, "refuel");
        if (damagedMsg) {
          return failed(`Cannot refuel at ${currentLocationKey(entry)}: ${damagedMsg}`, 0);
        }
        const requestQty =
          maxFuel > 0 ? Math.min(opts.deltaFuel, Math.max(1, Math.ceil(maxFuel - fuel))) : opts.deltaFuel;
        const res = await ctx.execute([prayerActions.refuel({ quantity: requestQty })], `refuel +${requestQty}`);
        if (!res.ok) return fromBatchFailure(res, 1);

        const after = res.snapshot.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
        const afterFuel = shipFuel(after);
        return succeeded(
          `Refueled to ${afterFuel.fuel}/${afterFuel.maxFuel}`,
          1,
          batchResultMeta(res),
        );
      }

      const target = opts.requireFull ? maxFuel : (opts.targetFuel ?? maxFuel);
      if (fuel >= target) {
        return alreadySatisfied(`Fuel already sufficient (${fuel}/${maxFuel})`);
      }

      const damagedMsg = findDamagedFacilityService(snap, entry.state.location.poi_id, "refuel");
      if (damagedMsg) {
        return failed(`Cannot refuel at ${currentLocationKey(entry)}: ${damagedMsg}`, 0);
      }

      const needed = Math.max(1, Math.ceil(target - fuel));
      const req = opts.requireFull || opts.targetFuel === undefined ? {} : { quantity: needed };
      const res = await ctx.execute([prayerActions.refuel(req)], "refuel ship");
      if (!res.ok) return fromBatchFailure(res, 1);

      const after = await ctx.botEntry();
      const afterFuel = shipFuel(after);
      if (afterFuel.fuel < target) {
        return failed(
          `Refuel completed at ${afterFuel.fuel}/${afterFuel.maxFuel}, below target ${target}`,
          1,
          batchResultMeta(res),
        );
      }
      return succeeded(`Refueled to ${afterFuel.fuel}/${afterFuel.maxFuel}`, 1, batchResultMeta(res));
    },
  };
}

export function pumpFuelToShip(opts: GoalOptionsMap["pump-fuel-to-ship"]): Goal {
  return {
    name: `pump-fuel-to-ship(${opts.target})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const res = await ctx.execute(
        [
          prayerActions.refuel({
            target: opts.target,
            quantity: opts.quantity ?? null,
            item: opts.item ?? null,
          }),
        ],
        `pump fuel to ${opts.target}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Pumped ${opts.quantity !== undefined ? `${opts.quantity} ` : ""}fuel to ${opts.target}`,
        1,
        batchResultMeta(res),
      );
    },
  };
}

export function ensureRepaired(): Goal {
  return {
    name: "ensure-repaired",
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      const { hull, maxHull } = shipHull(entry);
      return maxHull <= 0 || hull >= maxHull;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      const { hull, maxHull } = shipHull(entry);
      if (maxHull <= 0 || hull >= maxHull) {
        return alreadySatisfied(`Hull already intact (${hull}/${maxHull})`);
      }

      const damagedMsg = findDamagedFacilityService(snap, entry.state.location.poi_id, "repair");
      if (damagedMsg) {
        return failed(`Cannot repair at ${currentLocationKey(entry)}: ${damagedMsg}`, 0);
      }

      const res = await ctx.execute([prayerActions.repair()], "repair ship");
      if (!res.ok) return fromBatchFailure(res, 1);

      const after = await ctx.botEntry();
      const afterHull = shipHull(after);
      return succeeded(`Repaired hull to ${afterHull.hull}/${afterHull.maxHull}`, 1, batchResultMeta(res));
    },
  };
}

export function setHome(): Goal {
  return {
    name: "set-home",
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      const docked = entry.state.location.docked_at;
      return Boolean(docked && entry.state.player.home_base === docked);
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      if (!isDocked(entry)) {
        return failed("Must be docked at a station to set home base", 0);
      }
      if (entry.state.player.home_base === entry.state.location.docked_at) {
        return alreadySatisfied(`Home base already set to ${entry.state.player.home_base}`);
      }
      const res = await ctx.execute([prayerActions.setHome()], "set home base");
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Home base set to ${entry.state.location.docked_at}`, 1, batchResultMeta(res));
    },
  };
}

export function installMod(opts: GoalOptionsMap["install-mod"]): Goal {
  return {
    name: `install-mod(${opts.moduleId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      if (opts.allowDuplicate) return false;
      const entry = await ctx.botEntry();
      return (
        entry.state.installed_modules.includes(opts.moduleId) ||
        Boolean(entry.state.modules?.some((m) => m.module_id === opts.moduleId || m.type_id === opts.moduleId))
      );
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      if (
        !opts.allowDuplicate &&
        (entry.state.installed_modules.includes(opts.moduleId) ||
          Boolean(entry.state.modules?.some((m) => m.module_id === opts.moduleId || m.type_id === opts.moduleId)))
      ) {
        return alreadySatisfied(`Module ${opts.moduleId} already installed`);
      }
      const res = await ctx.execute(
        [prayerActions.installMod({ module: opts.moduleId })],
        `install module ${opts.moduleId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Installed module ${opts.moduleId}`, 1, batchResultMeta(res));
    },
  };
}

export function uninstallMod(opts: GoalOptionsMap["uninstall-mod"]): Goal {
  return {
    name: `uninstall-mod(${opts.moduleId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return (
        !entry.state.installed_modules.includes(opts.moduleId) &&
        !entry.state.modules?.some((m) => m.module_id === opts.moduleId || m.type_id === opts.moduleId)
      );
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      const present =
        entry.state.installed_modules.includes(opts.moduleId) ||
        Boolean(entry.state.modules?.some((m) => m.module_id === opts.moduleId || m.type_id === opts.moduleId));
      if (!present) {
        return alreadySatisfied(`Module ${opts.moduleId} is not installed`);
      }
      const res = await ctx.execute(
        [prayerActions.uninstallMod({ module: opts.moduleId })],
        `uninstall module ${opts.moduleId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Uninstalled module ${opts.moduleId}`, 1, batchResultMeta(res));
    },
  };
}

export function useItem(opts: GoalOptionsMap["use-item"]): Goal {
  const qty = opts.quantity ?? 1;
  return {
    name: `use-item(${opts.itemId}x${qty})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      const have = cargoQty(entry, opts.itemId);
      if (have < qty) {
        return failed(`Cannot use ${qty}x ${opts.itemId}: only ${have} in cargo`, 0);
      }
      const res = await ctx.execute(
        [prayerActions.useItem({ item: opts.itemId, quantity: qty })],
        `use ${qty}x ${opts.itemId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Used ${qty}x ${opts.itemId}`, 1, batchResultMeta(res));
    },
  };
}
