/**
 * Reconciling `ensure-*` compound goals returning per-subject `ReconcileResult`:
 * - `ensure-cargo`
 * - `ensure-hull`
 * - `ensure-loadout`
 * - `ensure-marketbook`
 *
 * Stateless Prayer safety invariant:
 * On ANY uncertain outcome (`reconcileRequired`), these goals refresh live state
 * and report the subject as failed rather than blindly re-issuing a write.
 */

import { type ExchangeOrder, prayerActions, type TransferEndpoint } from "../../prayer/types.js";
import type { GoalOptionsMap } from "../../protocol/goals.js";
import {
  reconciled,
  type ReconcileResult,
  type ReconcileSubject,
} from "../../protocol/results.js";
import {
  cargoMap,
  cargoQty,
  currentLocationKey,
  freeCargoCapacity,
  type Goal,
  type GoalContext,
  maxUnitsForFreeCargo,
  playerCredits,
} from "../goal-context.js";
import { dockAt, navigateToSystem } from "../primitives/index.js";
import { runSequence } from "../sequence.js";

function toEndpoint(storage: "faction" | "personal"): TransferEndpoint {
  return storage === "faction" ? { kind: "faction" } : { kind: "storage" };
}

async function ensureDockedAt(
  ctx: GoalContext,
  systemId: string,
  poiId: string,
  baseId: string,
): Promise<{ ok: true; ticks: number } | { ok: false; ticks: number; message: string; reconcileRequired?: boolean }> {
  const nav = await runSequence(
    `dock-for-reconcile(${baseId})`,
    [navigateToSystem({ targetSystemId: systemId }), dockAt({ targetBaseId: baseId, targetPoiId: poiId })],
    ctx,
  );
  if (!nav.success) {
    return {
      ok: false,
      ticks: nav.ticksUsed,
      message: nav.message,
      ...(nav.reconcileRequired ? { reconcileRequired: true } : {}),
    };
  }
  return { ok: true, ticks: nav.ticksUsed };
}

export function ensureCargo(opts: GoalOptionsMap["ensure-cargo"]): Goal {
  const source = opts.source ?? "faction";
  const surplusTo = opts.surplusTo ?? source;
  const unlisted = opts.unlisted ?? "keep";

  return {
    name: `ensure-cargo(${opts.baseId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<ReconcileResult> {
      const dock = await ensureDockedAt(ctx, opts.systemId, opts.poiId, opts.baseId);
      let ticks = dock.ticks;
      if (!dock.ok) {
        const res = reconciled(
          [
            {
              id: opts.baseId,
              kind: "station",
              action: "none",
              ok: false,
              before: {},
              message: dock.message,
            },
          ],
          ticks,
          { message: dock.message, context: { baseId: opts.baseId } },
        );
        return dock.reconcileRequired ? { ...res, reconcileRequired: true } : res;
      }

      const subjects: ReconcileSubject[] = [];
      let snap = await ctx.snapshot(true);
      let entry = snap.fleet.bots[ctx.botId];
      if (!entry) {
        return reconciled(
          [{ id: ctx.botId, kind: "account", action: "none", ok: false, before: {}, message: "Bot missing" }],
          ticks,
        );
      }

      const desiredMap = new Map<string, number>();
      for (const item of opts.items) {
        desiredMap.set(item.itemId, (desiredMap.get(item.itemId) ?? 0) + item.quantity);
      }

      let reconcileHit = false;

      // 1. Handle unlisted cargo first so free space is reclaimed before withdrawals.
      if (unlisted === "deposit") {
        const curCargo = cargoMap(entry);
        for (const [itemId, qty] of Object.entries(curCargo)) {
          if (desiredMap.has(itemId)) continue;
          const dest = surplusTo === "keep" ? source : surplusTo;
          const res = await ctx.execute(
            [
              prayerActions.transfer({
                from: { kind: "cargo" },
                to: toEndpoint(dest),
                subject: { kind: "item", id: itemId, quantity: qty },
              }),
            ],
            `deposit unlisted ${qty}x ${itemId} to ${dest}`,
          );
          ticks += 1;
          if (!res.ok) {
            if (res.uncertain || res.disposition === "reconcile") reconcileHit = true;
            subjects.push({
              id: itemId,
              kind: "cargo",
              action: "none",
              ok: false,
              before: { quantity: qty },
              desired: { quantity: 0 },
              message: res.message,
            });
            if (reconcileHit) break;
          } else {
            snap = res.snapshot;
            entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
            subjects.push({
              id: itemId,
              kind: "cargo",
              action: "removed",
              ok: true,
              before: { quantity: qty },
              desired: { quantity: 0 },
              after: { quantity: cargoQty(entry, itemId) },
            });
          }
        }
      }

      // 2. Deposit surpluses before withdrawing deficits to maximize cargo headroom.
      for (const [itemId, desiredQty] of desiredMap.entries()) {
        if (reconcileHit) break;
        const have = cargoQty(entry, itemId);
        if (have > desiredQty && surplusTo !== "keep") {
          const excess = have - desiredQty;
          const res = await ctx.execute(
            [
              prayerActions.transfer({
                from: { kind: "cargo" },
                to: toEndpoint(surplusTo),
                subject: { kind: "item", id: itemId, quantity: excess },
              }),
            ],
            `deposit surplus ${excess}x ${itemId} to ${surplusTo}`,
          );
          ticks += 1;
          if (!res.ok) {
            if (res.uncertain || res.disposition === "reconcile") reconcileHit = true;
            subjects.push({
              id: itemId,
              kind: "cargo",
              action: "none",
              ok: false,
              before: { quantity: have },
              desired: { quantity: desiredQty },
              message: res.message,
            });
          } else {
            snap = res.snapshot;
            entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
            subjects.push({
              id: itemId,
              kind: "cargo",
              action: desiredQty === 0 ? "removed" : "updated",
              ok: true,
              before: { quantity: have },
              desired: { quantity: desiredQty },
              after: { quantity: cargoQty(entry, itemId) },
            });
          }
        }
      }

      // 3. Reconcile matches & deficits.
      const processed = new Set(subjects.map((s) => s.id));
      for (const [itemId, desiredQty] of desiredMap.entries()) {
        if (processed.has(itemId)) continue;
        const have = cargoQty(entry, itemId);

        if (reconcileHit) {
          subjects.push({
            id: itemId,
            kind: "cargo",
            action: "none",
            ok: false,
            before: { quantity: have },
            desired: { quantity: desiredQty },
            message: "Skipped after uncertain write requiring reconcile",
          });
          continue;
        }

        if (have === desiredQty || (have > desiredQty && surplusTo === "keep")) {
          subjects.push({
            id: itemId,
            kind: "cargo",
            action: "none",
            ok: true,
            before: { quantity: have },
            desired: { quantity: desiredQty },
            after: { quantity: have },
            message: have === desiredQty ? "Already at target quantity" : "Surplus kept by policy",
          });
          continue;
        }

        const deficit = desiredQty - have;
        const loc = currentLocationKey(entry);
        const storage =
          source === "faction"
            ? ctx.accounts.getFactionStorageSnapshot(snap, ctx.botId, loc)
            : ctx.accounts.getPersonalStorageSnapshot(snap, ctx.botId, loc);
        if (storage === null) {
          subjects.push({
            id: itemId,
            kind: "cargo",
            action: "none",
            ok: false,
            before: { quantity: have },
            desired: { quantity: desiredQty },
            message: `${source} storage snapshot unavailable at ${loc}`,
          });
          continue;
        }

        const available = storage[itemId] ?? 0;
        const free = freeCargoCapacity(entry);
        const maxFit = maxUnitsForFreeCargo(snap, entry, itemId);
        const take = Math.min(deficit, available, maxFit);

        if (take <= 0) {
          subjects.push({
            id: itemId,
            kind: "cargo",
            action: "none",
            ok: false,
            before: { quantity: have },
            desired: { quantity: desiredQty },
            message:
              available <= 0
                ? `Missing ${deficit}x ${itemId}: 0 available in ${source} storage at ${loc}`
                : `Missing ${deficit}x ${itemId}: insufficient cargo capacity (${free} free)`,
          });
          continue;
        }

        const res = await ctx.execute(
          [
            prayerActions.transfer({
              from: toEndpoint(source),
              to: { kind: "cargo" },
              subject: { kind: "item", id: itemId, quantity: take },
            }),
          ],
          `withdraw ${take}x ${itemId} from ${source}`,
        );
        ticks += 1;
        if (!res.ok) {
          if (res.uncertain || res.disposition === "reconcile") reconcileHit = true;
          subjects.push({
            id: itemId,
            kind: "cargo",
            action: "none",
            ok: false,
            before: { quantity: have },
            desired: { quantity: desiredQty },
            message: res.message,
          });
          continue;
        }

        snap = res.snapshot;
        entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
        const afterQty = cargoQty(entry, itemId);
        if (afterQty < desiredQty) {
          subjects.push({
            id: itemId,
            kind: "cargo",
            action: have === 0 ? "created" : "updated",
            ok: false,
            before: { quantity: have },
            desired: { quantity: desiredQty },
            after: { quantity: afterQty },
            message: `Partial fill: cargo has ${afterQty}/${desiredQty} (${source} storage had ${available})`,
          });
        } else {
          subjects.push({
            id: itemId,
            kind: "cargo",
            action: have === 0 ? "created" : "updated",
            ok: true,
            before: { quantity: have },
            desired: { quantity: desiredQty },
            after: { quantity: afterQty },
          });
        }
      }

      const result = reconciled(subjects, ticks, {
        context: { baseId: opts.baseId, source, surplusTo, unlisted },
      });
      return reconcileHit ? { ...result, reconcileRequired: true } : result;
    },
  };
}

export function ensureHull(opts: GoalOptionsMap["ensure-hull"]): Goal {
  const source = opts.source ?? "personal";
  return {
    name: `ensure-hull(${opts.shipId ?? opts.shipClass ?? "unknown"})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<ReconcileResult> {
      const dock = await ensureDockedAt(ctx, opts.systemId, opts.poiId, opts.baseId);
      let ticks = dock.ticks;
      if (!dock.ok) {
        const res = reconciled(
          [{ id: opts.shipId ?? opts.shipClass ?? "hull", kind: "hull", action: "none", ok: false, before: {}, message: dock.message }],
          ticks,
          { message: dock.message },
        );
        return dock.reconcileRequired ? { ...res, reconcileRequired: true } : res;
      }

      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) {
        return reconciled(
          [{ id: ctx.botId, kind: "account", action: "none", ok: false, before: {}, message: "Bot missing" }],
          ticks,
        );
      }
      const curId = entry.state.ship.id ?? "";
      const curClass = entry.state.ship.class_id ?? "";

      const alreadyMatches =
        (opts.shipId !== undefined && curId === opts.shipId) ||
        (opts.shipId === undefined && opts.shipClass !== undefined && curClass === opts.shipClass);

      if (alreadyMatches) {
        return reconciled(
          [
            {
              id: curId || curClass,
              kind: "hull",
              action: "none",
              ok: true,
              before: { shipId: curId, shipClass: curClass },
              desired: { shipId: opts.shipId, shipClass: opts.shipClass },
              after: { shipId: curId, shipClass: curClass },
              message: "Active ship already matches desired hull",
            },
          ],
          ticks,
          { context: { baseId: opts.baseId, source } },
        );
      }

      // Resolve target ship_id from either faction garage or personal owned_ship_details.
      let targetShipId = opts.shipId;
      if (source === "garage") {
        const factionId = entry.state.player.faction_id;
        const garages = snap.world.factionGarageByFaction ?? {};
        const garageShips =
          factionId && garages[factionId]?.ships
            ? garages[factionId]!.ships!
            : Object.values(garages).flatMap((g) => g.ships ?? []);
        if (targetShipId) {
          if (garageShips.length > 0) {
            const match = garageShips.find(
              (g) => g.ship.ship_id === targetShipId && (!g.base_id || g.base_id === opts.baseId),
            );
            if (!match && !garageShips.some((g) => g.ship.ship_id === targetShipId)) {
              return reconciled(
                [
                  {
                    id: targetShipId,
                    kind: "hull",
                    action: "none",
                    ok: false,
                    before: { shipId: curId, shipClass: curClass },
                    desired: { shipId: opts.shipId, shipClass: opts.shipClass },
                    message: `Faction garage ship '${targetShipId}' not found at ${opts.baseId}`,
                  },
                ],
                ticks,
                { context: { baseId: opts.baseId, source } },
              );
            }
          }
        } else if (opts.shipClass) {
          const match =
            garageShips.find((g) => g.ship.class_id === opts.shipClass && g.base_id === opts.baseId) ??
            garageShips.find((g) => g.ship.class_id === opts.shipClass);
          targetShipId = match?.ship.ship_id;
        }
      } else if (!targetShipId && opts.shipClass) {
        const owned = entry.state.owned_ship_details ?? [];
        const match =
          owned.find((s) => s.class_id === opts.shipClass && s.location_base_id === opts.baseId) ??
          owned.find((s) => s.class_id === opts.shipClass);
        targetShipId = match?.ship_id;
      }

      if (!targetShipId) {
        return reconciled(
          [
            {
              id: opts.shipClass ?? "hull",
              kind: "hull",
              action: "none",
              ok: false,
              before: { shipId: curId, shipClass: curClass },
              desired: { shipId: opts.shipId, shipClass: opts.shipClass },
              message:
                source === "garage"
                  ? `No faction garage ship matching class '${opts.shipClass}' found at ${opts.baseId}`
                  : `No owned ship matching class '${opts.shipClass}' found at ${opts.baseId}`,
            },
          ],
          ticks,
          { context: { baseId: opts.baseId, source } },
        );
      }

      const res = await ctx.execute(
        [prayerActions.switchShip({ ship: targetShipId })],
        `switch ship to ${targetShipId}`,
      );
      ticks += 1;
      if (!res.ok) {
        const failedRes = reconciled(
          [
            {
              id: targetShipId,
              kind: "hull",
              action: "none",
              ok: false,
              before: { shipId: curId, shipClass: curClass },
              desired: { shipId: targetShipId, shipClass: opts.shipClass },
              message: res.message,
            },
          ],
          ticks,
          { context: { baseId: opts.baseId, source } },
        );
        return res.uncertain || res.disposition === "reconcile"
          ? { ...failedRes, reconcileRequired: true }
          : failedRes;
      }

      const after = res.snapshot.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      return reconciled(
        [
          {
            id: targetShipId,
            kind: "hull",
            action: "updated",
            ok: true,
            before: { shipId: curId, shipClass: curClass },
            desired: { shipId: targetShipId, shipClass: opts.shipClass },
            after: { shipId: after.state.ship.id, shipClass: after.state.ship.class_id },
          },
        ],
        ticks,
        { context: { baseId: opts.baseId, source } },
      );
    },
  };
}

function countMultiset(list: readonly string[]): Map<string, number> {
  const m = new Map<string, number>();
  for (const item of list) {
    m.set(item, (m.get(item) ?? 0) + 1);
  }
  return m;
}

export function ensureLoadout(opts: GoalOptionsMap["ensure-loadout"]): Goal {
  const phase = opts.phase ?? "both";
  const uninstalledStorage = opts.uninstalledStorage ?? "personal";

  return {
    name: `ensure-loadout(${opts.baseId})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<ReconcileResult> {
      const dock = await ensureDockedAt(ctx, opts.systemId, opts.poiId, opts.baseId);
      let ticks = dock.ticks;
      if (!dock.ok) {
        const res = reconciled(
          [{ id: opts.baseId, kind: "loadout", action: "none", ok: false, before: {}, message: dock.message }],
          ticks,
          { message: dock.message },
        );
        return dock.reconcileRequired ? { ...res, reconcileRequired: true } : res;
      }

      let snap = await ctx.snapshot(true);
      let entry = snap.fleet.bots[ctx.botId];
      if (!entry) {
        return reconciled(
          [{ id: ctx.botId, kind: "account", action: "none", ok: false, before: {}, message: "Bot missing" }],
          ticks,
        );
      }

      const installedList = entry.state.installed_modules;
      const installedCounts = countMultiset(installedList);
      const desiredCounts = countMultiset(opts.modules);
      const allModuleIds = new Set<string>([...installedCounts.keys(), ...desiredCounts.keys()]);

      const subjects: ReconcileSubject[] = [];
      let reconcileHit = false;

      // Phase 1: strip excess / unwanted modules.
      if (phase === "strip" || phase === "both") {
        for (const modId of allModuleIds) {
          const have = installedCounts.get(modId) ?? 0;
          const want = desiredCounts.get(modId) ?? 0;
          if (have <= want) continue;

          const toRemove = have - want;
          let removed = 0;
          let errMsg: string | undefined;

          for (let i = 0; i < toRemove; i++) {
            if (reconcileHit) break;
            const res = await ctx.execute(
              [prayerActions.uninstallMod({ module: modId })],
              `uninstall module ${modId}`,
            );
            ticks += 1;
            if (!res.ok) {
              if (res.uncertain || res.disposition === "reconcile") reconcileHit = true;
              errMsg = res.message;
              break;
            }
            removed += 1;
            snap = res.snapshot;
            entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());

            if (uninstalledStorage !== "cargo" && cargoQty(entry, modId) > 0) {
              const storeRes = await ctx.execute(
                [
                  prayerActions.transfer({
                    from: { kind: "cargo" },
                    to: toEndpoint(uninstalledStorage),
                    subject: { kind: "item", id: modId, quantity: 1 },
                  }),
                ],
                `store uninstalled module ${modId} to ${uninstalledStorage}`,
              );
              ticks += 1;
              if (!storeRes.ok) {
                if (storeRes.uncertain || storeRes.disposition === "reconcile") reconcileHit = true;
                errMsg = storeRes.message;
                break;
              }
              snap = storeRes.snapshot;
              entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
            }
          }

          if (errMsg) {
            subjects.push({
              id: modId,
              kind: "module",
              action: removed > 0 ? "updated" : "none",
              ok: false,
              before: { installed: have },
              desired: { installed: want },
              after: { installed: have - removed },
              message: errMsg,
            });
          } else {
            subjects.push({
              id: modId,
              kind: "module",
              action: want === 0 ? "removed" : "updated",
              ok: true,
              before: { installed: have },
              desired: { installed: want },
              after: { installed: have - removed },
            });
          }
        }
      }

      // Phase 2: fit missing modules.
      if (phase === "fit" || phase === "both") {
        for (const [modId, want] of desiredCounts.entries()) {
          const have = countMultiset(entry.state.installed_modules).get(modId) ?? 0;
          if (have === want) {
            if (!subjects.some((s) => s.id === modId)) {
              subjects.push({
                id: modId,
                kind: "module",
                action: "none",
                ok: true,
                before: { installed: have },
                desired: { installed: want },
                after: { installed: have },
                message: "Already installed",
              });
            }
            continue;
          }
          if (have > want) continue;

          if (reconcileHit) {
            subjects.push({
              id: modId,
              kind: "module",
              action: "none",
              ok: false,
              before: { installed: have },
              desired: { installed: want },
              message: "Skipped after uncertain write requiring reconcile",
            });
            continue;
          }

          const needed = want - have;
          let added = 0;
          let errMsg: string | undefined;

          for (let i = 0; i < needed; i++) {
            // Pull module into cargo from personal or faction storage if not already in cargo.
            if (cargoQty(entry, modId) <= 0) {
              const loc = currentLocationKey(entry);
              const personalSnap = ctx.accounts.getPersonalStorageSnapshot(snap, ctx.botId, loc);
              const factionSnap = ctx.accounts.getFactionStorageSnapshot(snap, ctx.botId, loc);
              const inPersonal = personalSnap?.[modId] ?? 0;
              const inFaction = factionSnap?.[modId] ?? 0;
              const src: "personal" | "faction" | null =
                inPersonal > 0 ? "personal" : inFaction > 0 ? "faction" : null;
              if (!src) {
                errMsg =
                  personalSnap === null && factionSnap === null
                    ? `Storage snapshots unavailable at ${loc} while locating module ${modId}`
                    : `Module ${modId} not found in cargo, personal storage, or faction storage at ${loc}`;
                break;
              }
              const pullRes = await ctx.execute(
                [
                  prayerActions.transfer({
                    from: toEndpoint(src),
                    to: { kind: "cargo" },
                    subject: { kind: "item", id: modId, quantity: 1 },
                  }),
                ],
                `withdraw module ${modId} from ${src}`,
              );
              ticks += 1;
              if (!pullRes.ok) {
                if (pullRes.uncertain || pullRes.disposition === "reconcile") reconcileHit = true;
                errMsg = pullRes.message;
                break;
              }
              snap = pullRes.snapshot;
              entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
            }

            const instRes = await ctx.execute(
              [prayerActions.installMod({ module: modId })],
              `install module ${modId}`,
            );
            ticks += 1;
            if (!instRes.ok) {
              if (instRes.uncertain || instRes.disposition === "reconcile") reconcileHit = true;
              errMsg = instRes.message;
              break;
            }
            added += 1;
            snap = instRes.snapshot;
            entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
          }

          if (errMsg) {
            subjects.push({
              id: modId,
              kind: "module",
              action: added > 0 ? "updated" : "none",
              ok: false,
              before: { installed: have },
              desired: { installed: want },
              after: { installed: have + added },
              message: errMsg,
            });
          } else {
            subjects.push({
              id: modId,
              kind: "module",
              action: have === 0 ? "created" : "updated",
              ok: true,
              before: { installed: have },
              desired: { installed: want },
              after: { installed: have + added },
            });
          }
        }
      }

      const result = reconciled(subjects, ticks, {
        context: { baseId: opts.baseId, phase, uninstalledStorage },
      });
      return reconcileHit ? { ...result, reconcileRequired: true } : result;
    },
  };
}

export function ensureMarketbook(opts: GoalOptionsMap["ensure-marketbook"]): Goal {
  const tolerance = opts.priceTolerance ?? 0;
  const toleranceMode = opts.toleranceMode ?? "absolute";
  const cancelUnmatched = opts.cancelUnmatched ?? false;

  return {
    name: `ensure-marketbook(${opts.targetOrders.length})`,
    async isSatisfied(_ctx: GoalContext): Promise<boolean> {
      return false;
    },
    async execute(ctx: GoalContext): Promise<ReconcileResult> {
      let snap = await ctx.snapshot(true);
      let entry = snap.fleet.bots[ctx.botId];
      if (!entry) {
        return reconciled(
          [{ id: ctx.botId, kind: "account", action: "none", ok: false, before: {}, message: "Bot missing" }],
          0,
        );
      }

      const existingOrders: Array<ExchangeOrder & { side: "buy" | "sell" }> = [
        ...(entry.state.own_buy_orders ?? []).map((o) => ({ ...o, side: "buy" as const })),
        ...(entry.state.own_sell_orders ?? []).map((o) => ({ ...o, side: "sell" as const })),
      ];
      const matchedOrderIds = new Set<string>();
      const subjects: ReconcileSubject[] = [];
      let ticks = 0;
      let reconcileHit = false;

      for (const target of opts.targetOrders) {
        const subjectId = `${target.side}:${target.itemId}`;
        const existing = existingOrders.find(
          (o) => !matchedOrderIds.has(o.order_id) && o.side === target.side && o.item_id === target.itemId,
        );
        if (existing) matchedOrderIds.add(existing.order_id);

        if (reconcileHit) {
          subjects.push({
            id: subjectId,
            kind: "order",
            action: "none",
            ok: false,
            before: existing
              ? { orderId: existing.order_id, price: existing.price_each, remaining: existing.remaining }
              : {},
            desired: { price: target.price, quantity: target.quantity },
            message: "Skipped after uncertain write requiring reconcile",
          });
          continue;
        }

        if (existing) {
          const priceDiff = Math.abs(existing.price_each - target.price);
          const withinTolerance =
            toleranceMode === "ratio"
              ? target.price > 0
                ? priceDiff / target.price <= tolerance
                : priceDiff === 0
              : priceDiff <= tolerance;
          const qtyMatches = existing.remaining >= target.quantity;
          if (withinTolerance && qtyMatches) {
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "none",
              ok: true,
              before: { orderId: existing.order_id, price: existing.price_each, remaining: existing.remaining },
              desired: { price: target.price, quantity: target.quantity },
              after: { orderId: existing.order_id, price: existing.price_each, remaining: existing.remaining },
              message: "Order already within price tolerance and quantity",
            });
            continue;
          }

          if (qtyMatches && !withinTolerance) {
            const modRes = await ctx.execute(
              [prayerActions.modifyOrder({ order_id: existing.order_id, price_each: target.price })],
              `modify ${subjectId} order ${existing.order_id} -> ${target.price}`,
            );
            ticks += 1;
            if (!modRes.ok) {
              if (modRes.uncertain || modRes.disposition === "reconcile") reconcileHit = true;
              subjects.push({
                id: subjectId,
                kind: "order",
                action: "none",
                ok: false,
                before: { orderId: existing.order_id, price: existing.price_each, remaining: existing.remaining },
                desired: { price: target.price, quantity: target.quantity },
                message: modRes.message,
              });
              continue;
            }
            snap = modRes.snapshot;
            entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "updated",
              ok: true,
              before: { orderId: existing.order_id, price: existing.price_each, remaining: existing.remaining },
              desired: { price: target.price, quantity: target.quantity },
              after: { orderId: existing.order_id, price: target.price, remaining: existing.remaining },
            });
            continue;
          }

          // Quantity deficit -> cancel and re-create at target qty & price.
          const cancelRes = await ctx.execute(
            [prayerActions.cancelOrder({ order_id: existing.order_id })],
            `cancel under-sized order ${existing.order_id}`,
          );
          ticks += 1;
          if (!cancelRes.ok) {
            if (cancelRes.uncertain || cancelRes.disposition === "reconcile") reconcileHit = true;
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "none",
              ok: false,
              before: { orderId: existing.order_id, price: existing.price_each, remaining: existing.remaining },
              desired: { price: target.price, quantity: target.quantity },
              message: cancelRes.message,
            });
            continue;
          }
          snap = cancelRes.snapshot;
          entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
        }

        // Create new order (either brand new or replacing an under-sized cancelled order).
        if (target.side === "buy") {
          const cost = target.quantity * target.price;
          if (playerCredits(entry) < cost) {
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "none",
              ok: false,
              before: { credits: playerCredits(entry) },
              desired: { price: target.price, quantity: target.quantity },
              message: `Insufficient credits (${playerCredits(entry)}) for buy order costing ${cost}`,
            });
            continue;
          }
          const res = await ctx.execute(
            [
              prayerActions.buy({
                item: target.itemId,
                quantity: target.quantity,
                max_price: target.price,
                place_order: true,
                deliver_to: target.deliverTo ?? null,
              }),
            ],
            `create buy order ${target.quantity}x ${target.itemId} @ ${target.price}`,
          );
          ticks += 1;
          if (!res.ok) {
            if (res.uncertain || res.disposition === "reconcile") reconcileHit = true;
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "none",
              ok: false,
              before: existing ? { orderId: existing.order_id } : {},
              desired: { price: target.price, quantity: target.quantity },
              message: res.message,
            });
            continue;
          }
          snap = res.snapshot;
          entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
          subjects.push({
            id: subjectId,
            kind: "order",
            action: existing ? "updated" : "created",
            ok: true,
            before: existing ? { orderId: existing.order_id, price: existing.price_each, remaining: existing.remaining } : {},
            desired: { price: target.price, quantity: target.quantity },
            after: { price: target.price, quantity: target.quantity },
          });
        } else {
          const have = cargoQty(entry, target.itemId);
          if (have < target.quantity) {
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "none",
              ok: false,
              before: { cargo: have },
              desired: { price: target.price, quantity: target.quantity },
              message: `Insufficient cargo (${have}) for sell order of ${target.quantity}x ${target.itemId}`,
            });
            continue;
          }
          const res = await ctx.execute(
            [
              prayerActions.sell({
                item: target.itemId,
                quantity: target.quantity,
                min_price: target.price,
                place_order: true,
              }),
            ],
            `create sell order ${target.quantity}x ${target.itemId} @ ${target.price}`,
          );
          ticks += 1;
          if (!res.ok) {
            if (res.uncertain || res.disposition === "reconcile") reconcileHit = true;
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "none",
              ok: false,
              before: existing ? { orderId: existing.order_id } : {},
              desired: { price: target.price, quantity: target.quantity },
              message: res.message,
            });
            continue;
          }
          snap = res.snapshot;
          entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
          subjects.push({
            id: subjectId,
            kind: "order",
            action: existing ? "updated" : "created",
            ok: true,
            before: existing ? { orderId: existing.order_id, price: existing.price_each, remaining: existing.remaining } : {},
            desired: { price: target.price, quantity: target.quantity },
            after: { price: target.price, quantity: target.quantity },
          });
        }
      }

      if (cancelUnmatched) {
        for (const extra of existingOrders) {
          if (matchedOrderIds.has(extra.order_id)) continue;
          const subjectId = `${extra.side}:${extra.item_id}:${extra.order_id}`;
          if (reconcileHit) {
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "none",
              ok: false,
              before: { orderId: extra.order_id, price: extra.price_each, remaining: extra.remaining },
              message: "Skipped cancelUnmatched after uncertain write requiring reconcile",
            });
            continue;
          }
          const res = await ctx.execute(
            [prayerActions.cancelOrder({ order_id: extra.order_id })],
            `cancel unmatched order ${extra.order_id}`,
          );
          ticks += 1;
          if (!res.ok) {
            if (res.uncertain || res.disposition === "reconcile") reconcileHit = true;
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "none",
              ok: false,
              before: { orderId: extra.order_id, price: extra.price_each, remaining: extra.remaining },
              message: res.message,
            });
          } else {
            subjects.push({
              id: subjectId,
              kind: "order",
              action: "removed",
              ok: true,
              before: { orderId: extra.order_id, price: extra.price_each, remaining: extra.remaining },
              after: {},
            });
          }
        }
      }

      const result = reconciled(subjects, ticks, {
        context: { priceTolerance: tolerance, toleranceMode, cancelUnmatched },
      });
      return reconcileHit ? { ...result, reconcileRequired: true } : result;
    },
  };
}
