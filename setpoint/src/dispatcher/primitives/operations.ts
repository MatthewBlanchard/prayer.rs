/**
 * Operational primitives: scan, survey, missions, salvage/tow, passengers,
 * shipments, facilities, ship commissioning, crafting, and Prayer-native atomic action batches.
 */

import { prayerActions, type ShipmentAcceptance, type ShipmentDelivery } from "../../prayer/types.js";
import type { GoalOptionsMap } from "../../protocol/goals.js";
import { alreadySatisfied, failed, type GoalResult, succeeded } from "../../protocol/results.js";
import { batchResultMeta, fromBatchFailure, type Goal, type GoalContext } from "../goal-context.js";

export function scan(opts: GoalOptionsMap["scan"] = {}): Goal {
  return {
    name: opts.target ? `scan(${opts.target})` : "scan",
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const res = await ctx.execute(
        [prayerActions.scan({ target: opts.target ?? null })],
        `scan${opts.target ? ` ${opts.target}` : ""}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Scanned${opts.target ? ` ${opts.target}` : " area"}`, 1, batchResultMeta(res));
    },
  };
}

export function survey(): Goal {
  return {
    name: "survey",
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const res = await ctx.execute([prayerActions.survey()], "survey system");
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded("Surveyed system", 1, batchResultMeta(res));
    },
  };
}

export function acceptMission(opts: GoalOptionsMap["accept-mission"]): Goal {
  return {
    name: `accept-mission(${opts.missionId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return Boolean(entry.state.missions?.active?.some((m) => m.mission_id === opts.missionId));
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      if (await this.isSatisfied(ctx)) {
        return alreadySatisfied(`Mission ${opts.missionId} already active`);
      }
      const res = await ctx.execute(
        [prayerActions.acceptMission({ mission_id: opts.missionId })],
        `accept mission ${opts.missionId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Accepted mission ${opts.missionId}`, 1, batchResultMeta(res));
    },
  };
}

export function completeMission(opts: GoalOptionsMap["complete-mission"]): Goal {
  return {
    name: `complete-mission(${opts.missionId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const res = await ctx.execute(
        [prayerActions.completeMission({ mission_id: opts.missionId })],
        `complete mission ${opts.missionId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Completed mission ${opts.missionId}`, 1, batchResultMeta(res));
    },
  };
}

export function abandonMission(opts: GoalOptionsMap["abandon-mission"]): Goal {
  return {
    name: `abandon-mission(${opts.missionId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      if (!entry.state.missions?.active) return false;
      return !entry.state.missions.active.some((m) => m.mission_id === opts.missionId);
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      if (await this.isSatisfied(ctx)) {
        return alreadySatisfied(`Mission ${opts.missionId} is not active`);
      }
      const res = await ctx.execute(
        [prayerActions.abandonMission({ mission_id: opts.missionId })],
        `abandon mission ${opts.missionId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Abandoned mission ${opts.missionId}`, 1, batchResultMeta(res));
    },
  };
}

export function salvageWreck(opts: GoalOptionsMap["salvage-wreck"]): Goal {
  return {
    name: `salvage-wreck(${opts.wreckId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const res = await ctx.execute(
        [prayerActions.salvageWreck({ wreck_id: opts.wreckId })],
        `salvage wreck ${opts.wreckId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Salvaged wreck ${opts.wreckId}`, 1, batchResultMeta(res));
    },
  };
}

export function lootWreck(opts: GoalOptionsMap["loot-wreck"]): Goal {
  return {
    name: `loot-wreck(${opts.wreckId}:${opts.itemId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const res = await ctx.execute(
        [
          prayerActions.transfer({
            from: { kind: "space", id: opts.wreckId },
            to: { kind: "cargo" },
            subject: { kind: "item", id: opts.itemId, quantity: opts.quantity ?? null },
          }),
        ],
        `loot ${opts.quantity !== undefined ? `${opts.quantity}x ` : ""}${opts.itemId} from wreck ${opts.wreckId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Looted ${opts.quantity !== undefined ? `${opts.quantity}x ` : ""}${opts.itemId} from wreck ${opts.wreckId}`,
        1,
        batchResultMeta(res),
      );
    },
  };
}

export function towWreck(opts: GoalOptionsMap["tow-wreck"]): Goal {
  return {
    name: `tow-wreck(${opts.wreckId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return entry.state.player.towing_wreck_id === opts.wreckId;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      if (await this.isSatisfied(ctx)) {
        return alreadySatisfied(`Already towing wreck ${opts.wreckId}`);
      }
      const res = await ctx.execute(
        [prayerActions.towWreck({ wreck_id: opts.wreckId })],
        `tow wreck ${opts.wreckId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Towing wreck ${opts.wreckId}`, 1, batchResultMeta(res));
    },
  };
}

export function disposeTowedWreck(opts: GoalOptionsMap["dispose-towed-wreck"]): Goal {
  return {
    name: `dispose-towed-wreck(${opts.disposition})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return !entry.state.player.towing_wreck_id;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      if (!entry.state.player.towing_wreck_id) {
        return alreadySatisfied("Not towing any wreck");
      }
      const action =
        opts.disposition === "scrap"
          ? prayerActions.scrapWreck()
          : opts.disposition === "sell"
            ? prayerActions.sellWreck()
            : prayerActions.releaseWreck();
      const res = await ctx.execute([action], `${opts.disposition} towed wreck`);
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Disposed towed wreck (${opts.disposition})`, 1, batchResultMeta(res));
    },
  };
}

export function loadPassenger(opts: GoalOptionsMap["load-passenger"]): Goal {
  return {
    name: `load-passenger(${opts.destination})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const res = await ctx.execute(
        [prayerActions.loadPassenger({ destination: opts.destination })],
        `load passenger for ${opts.destination}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Loaded passenger bound for ${opts.destination}`, 1, batchResultMeta(res));
    },
  };
}

export function unloadPassenger(opts: GoalOptionsMap["unload-passenger"]): Goal {
  return {
    name: `unload-passenger(${opts.name})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const res = await ctx.execute(
        [prayerActions.unloadPassenger({ name: opts.name, target: opts.target ?? null })],
        `unload passenger ${opts.name}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Unloaded passenger ${opts.name}`, 1, batchResultMeta(res));
    },
  };
}

export function acceptShipment(opts: GoalOptionsMap["accept-shipment"]): Goal {
  const idLabel = opts.shipmentId ?? opts.contractId ?? "shipment";
  return {
    name: `accept-shipment(${idLabel})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const request: ShipmentAcceptance = {
        ...(opts.contractId !== undefined ? { contract_id: opts.contractId } : {}),
        ...(opts.shipmentId !== undefined ? { shipment_id: opts.shipmentId } : {}),
        ...(opts.packageId !== undefined ? { package_id: opts.packageId } : {}),
        ...(opts.originBaseId !== undefined ? { origin_base_id: opts.originBaseId } : {}),
        ...(opts.destinationBaseId !== undefined ? { destination_base_id: opts.destinationBaseId } : {}),
        ...(opts.baseReward !== undefined ? { base_reward: opts.baseReward } : {}),
        ...(opts.failureDebt !== undefined ? { failure_debt: opts.failureDebt } : {}),
        ...(opts.requiresHazmat !== undefined ? { requires_hazmat: opts.requiresHazmat } : {}),
        ...(opts.shipperId !== undefined ? { shipper_id: opts.shipperId } : {}),
        ...(opts.shipperKind !== undefined ? { shipper_kind: opts.shipperKind } : {}),
        ...(opts.minimumDeadlineTicks !== undefined
          ? { minimum_deadline_ticks: opts.minimumDeadlineTicks }
          : {}),
      };
      const res = await ctx.execute(
        [prayerActions.acceptShipment(request)],
        `accept shipment ${idLabel}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      const meta = batchResultMeta(res);
      const payout = res.response?.progress?.shipmentDetails?.contract?.carrier_payout;
      if (typeof payout === "number" && Number.isFinite(payout)) {
        meta.data = { ...(meta.data ?? {}), carrierPayout: payout };
      }
      return succeeded(`Accepted shipment ${idLabel}`, 1, meta);
    },
  };
}

export function deliverShipment(opts: GoalOptionsMap["deliver-shipment"]): Goal {
  const idLabel = opts.shipmentId ?? opts.contractId ?? opts.packageId ?? "shipment";
  return {
    name: `deliver-shipment(${idLabel})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const request: ShipmentDelivery = {
        ...(opts.contractId !== undefined ? { contract_id: opts.contractId } : {}),
        ...(opts.shipmentId !== undefined ? { shipment_id: opts.shipmentId } : {}),
        ...(opts.packageId !== undefined ? { package_id: opts.packageId } : {}),
        ...(opts.destination !== undefined ? { destination: opts.destination } : {}),
      };
      const res = await ctx.execute(
        [prayerActions.deliverShipment(request)],
        `deliver shipment ${idLabel}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      const meta = batchResultMeta(res);
      const payout = res.response?.progress?.shipmentDetails?.contract?.carrier_payout;
      if (typeof payout === "number" && Number.isFinite(payout)) {
        meta.data = { ...(meta.data ?? {}), carrierPayout: payout };
      }
      return succeeded(`Delivered shipment ${idLabel}`, 1, meta);
    },
  };
}

export function facilityBuild(opts: GoalOptionsMap["facility-build"]): Goal {
  return {
    name: `facility-build(${opts.facilityType})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const action = opts.faction
        ? prayerActions.factionFacilityBuild({ facility_type: opts.facilityType })
        : prayerActions.facilityBuild({ facility_type: opts.facilityType });
      const res = await ctx.execute([action], `build facility ${opts.facilityType}`);
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Built ${opts.faction ? "faction " : ""}facility ${opts.facilityType}`,
        1,
        batchResultMeta(res),
      );
    },
  };
}

export function facilityUpgrade(opts: GoalOptionsMap["facility-upgrade"]): Goal {
  return {
    name: `facility-upgrade(${opts.facilityId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const req = { facility_id: opts.facilityId, facility_type: opts.facilityType };
      const action = opts.faction
        ? prayerActions.factionFacilityUpgrade(req)
        : prayerActions.facilityUpgrade(req);
      const res = await ctx.execute([action], `upgrade facility ${opts.facilityId}`);
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Upgraded ${opts.faction ? "faction " : ""}facility ${opts.facilityId}`,
        1,
        batchResultMeta(res),
      );
    },
  };
}

export function facilityJobAdd(opts: GoalOptionsMap["facility-job-add"]): Goal {
  return {
    name: `facility-job-add(${opts.facilityId}:${opts.recipeId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (entry?.state.location.poi_id) {
        const facSnap = snap.world.facilitiesByPoi[entry.state.location.poi_id]?.current;
        const all = [
          ...(facSnap?.station_facilities ?? []),
          ...(facSnap?.faction_facilities ?? []),
          ...(facSnap?.player_facilities ?? []),
        ];
        const fac = all.find((f) => f.facility_id === opts.facilityId);
        if (fac?.damaged) {
          return failed(
            `Cannot queue facility job ${opts.recipeId}: facility ${opts.facilityId} (${fac.name}) is damaged`,
            0,
          );
        }
      }

      const res = await ctx.execute(
        [
          prayerActions.facilityJobAdd({
            facility_id: opts.facilityId,
            recipe_id: opts.recipeId,
            source: opts.source ?? null,
            deliver_to: opts.deliverTo ?? null,
          }),
        ],
        `queue ${opts.recipeId} on facility ${opts.facilityId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(
        `Queued ${opts.recipeId} on facility ${opts.facilityId}`,
        1,
        batchResultMeta(res),
      );
    },
  };
}

export function commissionShip(opts: GoalOptionsMap["commission-ship"]): Goal {
  return {
    name: `commission-ship(${opts.shipClass})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const res = await ctx.execute(
        [
          prayerActions.commissionShip({
            ship_class: opts.shipClass,
            ...(opts.provideMaterials !== undefined ? { provide_materials: opts.provideMaterials } : {}),
          }),
        ],
        `commission ship ${opts.shipClass}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Commissioned ship ${opts.shipClass}`, 1, batchResultMeta(res));
    },
  };
}

export function craft(opts: GoalOptionsMap["craft"]): Goal {
  return {
    name: `craft(${opts.recipeId}x${opts.quantity})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (opts.facilityId && entry?.state.location.poi_id) {
        const facSnap = snap.world.facilitiesByPoi[entry.state.location.poi_id]?.current;
        const all = [
          ...(facSnap?.station_facilities ?? []),
          ...(facSnap?.faction_facilities ?? []),
          ...(facSnap?.player_facilities ?? []),
        ];
        const fac = all.find((f) => f.facility_id === opts.facilityId);
        if (fac?.damaged) {
          return failed(
            `Cannot craft ${opts.recipeId}: facility ${opts.facilityId} (${fac.name}) is damaged`,
            0,
          );
        }
      }

      const res = await ctx.execute(
        [
          prayerActions.craft({
            recipe_id: opts.recipeId,
            quantity: opts.quantity,
            facility_id: opts.facilityId ?? null,
            source: opts.source ?? null,
            destination: opts.destination ?? null,
            ...(opts.preset !== undefined ? { preset: opts.preset } : {}),
          }),
        ],
        `craft ${opts.quantity}x ${opts.recipeId}`,
      );
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded(`Crafted ${opts.quantity}x ${opts.recipeId}`, 1, batchResultMeta(res));
    },
  };
}

export function executeActions(opts: GoalOptionsMap["execute-actions"]): Goal {
  const desc = opts.description ?? `execute-actions(${opts.actions.length})`;
  return {
    name: desc,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return opts.actions.length === 0;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      if (opts.actions.length === 0) {
        return alreadySatisfied("No actions to execute");
      }
      const res = await ctx.execute(opts.actions, desc);
      if (!res.ok) return fromBatchFailure(res, opts.actions.length);
      return succeeded(
        opts.description
          ? `${opts.description} succeeded (${opts.actions.length} action(s))`
          : `Executed ${opts.actions.length} Prayer action(s)`,
        opts.actions.length,
        batchResultMeta(res),
      );
    },
  };
}
