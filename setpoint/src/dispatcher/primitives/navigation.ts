/**
 * Navigation & docking primitives backed by stateless single-step Prayer actions
 * (`undock`, `jump`, `travel`, `jump_wormhole`, `dock`, `refuel`).
 */

import { type FleetEntry, type FuelQuote, prayerActions, type StateSnapshot } from "../../prayer/types.js";
import type { GoalOptionsMap } from "../../protocol/goals.js";
import { alreadySatisfied, failed, type GoalResult, succeeded } from "../../protocol/results.js";
import { hopRefuel, hopSystemId } from "../../protocol/routes.js";
import {
  batchResultMeta,
  fromBatchFailure,
  type Goal,
  type GoalContext,
  isDocked,
  shipFuel,
} from "../goal-context.js";

type FuelPrepResult =
  | { ok: true; entry: FleetEntry; ticks: number }
  | { ok: false; result: GoalResult };

type TransitMeta = { prayerRunId?: string; data?: Record<string, unknown> };

type PoiTransitResult =
  | { ok: true; snap: StateSnapshot; entry: FleetEntry; ticks: number; meta: TransitMeta }
  | { ok: false; result: GoalResult };

function bfsSystemPath(
  snap: StateSnapshot,
  entry: FleetEntry,
  fromSys: string,
  toSys: string,
): string[] | null {
  if (fromSys === toSys) return [fromSys];
  const adj = new Map<string, string[]>();
  for (const sys of snap.world.map?.systems ?? []) {
    if (sys.connections && sys.connections.length > 0) {
      adj.set(sys.id, [...sys.connections]);
    }
  }
  const liveConns = entry.state.location.connections;
  if (liveConns && liveConns.length > 0) {
    const existing = adj.get(fromSys) ?? [];
    const merged = new Set([...existing, ...liveConns]);
    adj.set(fromSys, [...merged]);
  }
  const parent = new Map<string, string | null>([[fromSys, null]]);
  const queue: string[] = [fromSys];
  for (let head = 0; head < queue.length; head++) {
    const cur = queue[head]!;
    for (const next of adj.get(cur) ?? []) {
      if (parent.has(next)) continue;
      parent.set(next, cur);
      if (next === toSys) {
        const path: string[] = [];
        let node: string | null = toSys;
        while (node !== null) {
          path.push(node);
          node = parent.get(node) ?? null;
        }
        path.reverse();
        return path;
      }
      queue.push(next);
    }
  }
  return null;
}

async function resolveSystemHops(
  ctx: GoalContext,
  snap: StateSnapshot,
  entry: FleetEntry,
  fromSys: string,
  toSys: string,
  opts?: { safe?: boolean },
): Promise<string[] | null> {
  if (fromSys === toSys) return [fromSys];
  const route = await ctx.resolveRoute(fromSys, toSys, opts);
  if (route && route.length > 0) {
    return route.map(hopSystemId);
  }
  return bfsSystemPath(snap, entry, fromSys, toSys);
}

function estimateJumpBurn(snap: StateSnapshot, entry: FleetEntry): number {
  const classId = entry.state.ship.class_id ?? "";
  const scale = snap.catalog?.shipsById?.[classId]?.scale;
  const speed = entry.state.ship.speed;
  if (typeof scale === "number" && scale > 0 && typeof speed === "number" && speed > 0) {
    return Math.ceil(scale ** 1.5 * speed);
  }
  return 0;
}

/**
 * Execute single-step jumps (if targetPoiId is in another known system) and an
 * in-system `travel` to reach `targetPoiId` undocked. Never emits compound `go`.
 */
async function travelToPoiSingleStep(
  ctx: GoalContext,
  initialSnap: StateSnapshot,
  initialEntry: FleetEntry,
  targetPoiId: string,
  priorTicks: number,
): Promise<PoiTransitResult> {
  let snap = initialSnap;
  let entry = initialEntry;
  let ticks = 0;
  let lastMeta: TransitMeta = {};

  const knownPoi = ctx.accounts.findPoiForLocation(snap, targetPoiId);
  const resolvedPoiId = knownPoi?.id ?? targetPoiId;
  const targetSystemId = knownPoi?.systemId;

  if (targetSystemId && entry.state.location.system_id && entry.state.location.system_id !== targetSystemId) {
    const curSys = entry.state.location.system_id;
    const hops = await resolveSystemHops(ctx, snap, entry, curSys, targetSystemId);
    if (!hops || hops.length === 0) {
      return {
        ok: false,
        result: failed(
          `No known system route from ${curSys} to ${targetSystemId} for POI ${targetPoiId}`,
          priorTicks + ticks,
        ),
      };
    }
    const curIdx = hops.indexOf(curSys);
    const remaining = curIdx >= 0 ? hops.slice(curIdx + 1) : hops;

    for (const nextSys of remaining) {
      if (ctx.isAborted()) {
        return {
          ok: false,
          result: failed(`Navigation aborted before jumping to ${nextSys}`, priorTicks + ticks),
        };
      }
      if (entry.state.location.system_id === nextSys) continue;
      if (isDocked(entry)) {
        const undockRes = await ctx.execute([prayerActions.undock()], `undock before jump to ${nextSys}`);
        ticks += 1;
        if (!undockRes.ok) return { ok: false, result: fromBatchFailure(undockRes, priorTicks + ticks) };
        lastMeta = batchResultMeta(undockRes);
        snap = undockRes.snapshot;
        entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      }
      const jumpRes = await ctx.execute([prayerActions.jump(nextSys)], `jump to ${nextSys}`);
      ticks += 1;
      if (!jumpRes.ok) return { ok: false, result: fromBatchFailure(jumpRes, priorTicks + ticks) };
      lastMeta = batchResultMeta(jumpRes);
      snap = jumpRes.snapshot;
      entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
    }

    if (entry.state.location.system_id !== targetSystemId) {
      return {
        ok: false,
        result: failed(
          `Expected system ${targetSystemId} before traveling to ${resolvedPoiId}, observed ${entry.state.location.system_id ?? "unknown"}`,
          priorTicks + ticks,
          lastMeta,
        ),
      };
    }
  }

  if (entry.state.location.poi_id !== resolvedPoiId) {
    if (isDocked(entry)) {
      const undockRes = await ctx.execute([prayerActions.undock()], `undock before travel to ${resolvedPoiId}`);
      ticks += 1;
      if (!undockRes.ok) return { ok: false, result: fromBatchFailure(undockRes, priorTicks + ticks) };
      lastMeta = batchResultMeta(undockRes);
      snap = undockRes.snapshot;
      entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
    }
    const travelRes = await ctx.execute(
      [prayerActions.travel(resolvedPoiId)],
      `travel to POI ${resolvedPoiId}`,
    );
    ticks += 1;
    if (!travelRes.ok) return { ok: false, result: fromBatchFailure(travelRes, priorTicks + ticks) };
    lastMeta = batchResultMeta(travelRes);
    snap = travelRes.snapshot;
    entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
  }

  return { ok: true, snap, entry, ticks, meta: lastMeta };
}

/**
 * Query `/api/v1/routes/fuel` before undocking or leaving the current POI so we
 * execute every required refuel stop (including refueling at the current
 * station before undocking) and refuse to launch into an unfeasible route.
 */
async function prepareFuelForTravel(
  ctx: GoalContext,
  initialSnap: StateSnapshot,
  initialEntry: FleetEntry,
  targetPoiId: string,
): Promise<FuelPrepResult> {
  if (!ctx.accounts.hasFuelRouteQuoter()) {
    return { ok: true, entry: initialEntry, ticks: 0 };
  }
  if (initialEntry.state.location.poi_id === targetPoiId) {
    return { ok: true, entry: initialEntry, ticks: 0 };
  }

  let snap = initialSnap;
  let entry = initialEntry;
  let ticks = 0;
  const { fuel } = shipFuel(entry);
  const knownTarget = ctx.accounts.findPoiForLocation(snap, targetPoiId);

  let quote: FuelQuote | null | undefined;
  try {
    const quotes = await ctx.accounts.quoteFuelRoutes(
      ctx.botId,
      [{ from: targetPoiId, to: targetPoiId }],
      { signal: ctx.signal },
    );
    quote = Array.isArray(quotes) ? quotes[0] : undefined;
  } catch (err) {
    if (ctx.isAborted()) {
      return {
        ok: false,
        result: failed(`Fuel route check aborted before travel to ${targetPoiId}`, 0),
      };
    }
    const msg = err instanceof Error ? err.message : String(err);
    return {
      ok: false,
      result: failed(`Fuel route check failed for ${targetPoiId}: ${msg}`, 0),
    };
  }

  if (quote === null) {
    if (knownTarget || fuel <= 0) {
      return {
        ok: false,
        result: failed(
          `No fuel-feasible route to ${targetPoiId} with ${fuel} fuel and known refueling stations`,
          0,
        ),
      };
    }
    return { ok: true, entry, ticks: 0 };
  }

  const stops = quote?.approach?.stops ?? [];
  for (const stopPoi of stops) {
    if (ctx.isAborted()) {
      return {
        ok: false,
        result: failed(`Navigation aborted before refuel stop ${stopPoi}`, ticks),
      };
    }

    if (entry.state.location.poi_id !== stopPoi) {
      const transit = await travelToPoiSingleStep(ctx, snap, entry, stopPoi, ticks);
      if (!transit.ok) return transit;
      snap = transit.snap;
      entry = transit.entry;
      ticks += transit.ticks;
      if (entry.state.location.poi_id !== stopPoi) {
        return {
          ok: false,
          result: failed(
            `Expected refuel stop POI ${stopPoi} after travel, observed ${entry.state.location.poi_id ?? "unknown"}`,
            ticks,
          ),
        };
      }
    }

    if (!isDocked(entry)) {
      const dockRes = await ctx.execute([prayerActions.dock()], `dock at refuel stop ${stopPoi}`);
      ticks += 1;
      if (!dockRes.ok) return { ok: false, result: fromBatchFailure(dockRes, ticks) };

      snap = dockRes.snapshot;
      entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      if (!isDocked(entry)) {
        return {
          ok: false,
          result: failed(`Dock command finished at refuel stop ${stopPoi} but bot is not docked`, ticks),
        };
      }
    }

    const before = shipFuel(entry);
    if (before.fuel < before.maxFuel) {
      const refuelRes = await ctx.execute([prayerActions.refuel()], `refuel at stop ${stopPoi}`);
      ticks += 1;
      if (!refuelRes.ok) return { ok: false, result: fromBatchFailure(refuelRes, ticks) };

      snap = refuelRes.snapshot;
      entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      const after = shipFuel(entry);
      if (after.fuel <= before.fuel && after.fuel < after.maxFuel) {
        return {
          ok: false,
          result: failed(
            `Refuel at stop ${stopPoi} did not increase fuel (${after.fuel}/${after.maxFuel})`,
            ticks,
          ),
        };
      }
    }
  }

  return { ok: true, entry, ticks };
}

export function ensureDocked(): Goal {
  return {
    name: "ensure-docked",
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return isDocked(entry);
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      if (isDocked(entry)) {
        return alreadySatisfied(`Already docked at ${entry.state.location.docked_at}`);
      }
      const res = await ctx.execute([prayerActions.dock()], "dock at current station");
      if (!res.ok) return fromBatchFailure(res, 1);
      const after = res.snapshot.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      if (!isDocked(after)) {
        return failed("Dock command finished but bot is not docked", 1, batchResultMeta(res));
      }
      return succeeded(`Docked at ${after.state.location.docked_at}`, 1, batchResultMeta(res));
    },
  };
}

export function ensureUndocked(): Goal {
  return {
    name: "ensure-undocked",
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return !isDocked(entry);
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const entry = await ctx.botEntry();
      if (!isDocked(entry)) {
        return alreadySatisfied("Already undocked");
      }
      const res = await ctx.execute([prayerActions.undock()], "undock");
      if (!res.ok) return fromBatchFailure(res, 1);
      return succeeded("Undocked from station", 1, batchResultMeta(res));
    },
  };
}

export function goToPoi(opts: GoalOptionsMap["go-to-poi"]): Goal {
  return {
    name: `go-to-poi(${opts.targetPoiId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return entry.state.location.poi_id === opts.targetPoiId && !isDocked(entry);
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      let snap = await ctx.snapshot(true);
      let entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      const knownPoi = ctx.accounts.findPoiForLocation(snap, opts.targetPoiId);
      const resolvedPoiId = knownPoi?.id ?? opts.targetPoiId;

      if (entry.state.location.poi_id === resolvedPoiId) {
        if (!isDocked(entry)) {
          return alreadySatisfied(`Already at POI ${resolvedPoiId}`);
        }
        const undockRes = await ctx.execute([prayerActions.undock()], "undock at target POI");
        if (!undockRes.ok) return fromBatchFailure(undockRes, 1);
        return succeeded(`Undocked at POI ${resolvedPoiId}`, 1, batchResultMeta(undockRes));
      }

      const prep = await prepareFuelForTravel(ctx, snap, entry, resolvedPoiId);
      if (!prep.ok) return prep.result;
      entry = prep.entry;
      let ticks = prep.ticks;
      if (ticks > 0) snap = await ctx.snapshot(false);

      if (entry.state.location.poi_id === resolvedPoiId) {
        if (!isDocked(entry)) {
          return succeeded(`Arrived at POI ${resolvedPoiId}`, ticks);
        }
        const undockRes = await ctx.execute([prayerActions.undock()], "undock at target POI");
        ticks += 1;
        if (!undockRes.ok) return fromBatchFailure(undockRes, ticks);
        return succeeded(`Arrived at POI ${resolvedPoiId}`, ticks, batchResultMeta(undockRes));
      }

      const transit = await travelToPoiSingleStep(ctx, snap, entry, resolvedPoiId, ticks);
      if (!transit.ok) return transit.result;
      ticks += transit.ticks;
      entry = transit.entry;

      if (entry.state.location.poi_id !== resolvedPoiId) {
        return failed(
          `Expected POI ${resolvedPoiId} after travel, observed ${entry.state.location.poi_id ?? "unknown"}`,
          ticks,
          transit.meta,
        );
      }
      return succeeded(`Arrived at POI ${resolvedPoiId}`, ticks, transit.meta);
    },
  };
}

export function dockAt(opts: GoalOptionsMap["dock-at"]): Goal {
  return {
    name: `dock-at(${opts.targetBaseId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return (
        isDocked(entry) &&
        (entry.state.location.docked_at === opts.targetBaseId ||
          (opts.targetPoiId !== undefined && entry.state.location.poi_id === opts.targetPoiId))
      );
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      let snap = await ctx.snapshot(true);
      let entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      if (
        isDocked(entry) &&
        (entry.state.location.docked_at === opts.targetBaseId ||
          (opts.targetPoiId !== undefined && entry.state.location.poi_id === opts.targetPoiId))
      ) {
        return alreadySatisfied(`Already docked at ${opts.targetBaseId}`);
      }

      const knownPoi = ctx.accounts.findPoiForLocation(snap, opts.targetPoiId ?? opts.targetBaseId);
      const targetPoiId = knownPoi?.id ?? opts.targetPoiId;

      let ticks = 0;
      if (targetPoiId && entry.state.location.poi_id !== targetPoiId) {
        const prep = await prepareFuelForTravel(ctx, snap, entry, targetPoiId);
        if (!prep.ok) return prep.result;
        entry = prep.entry;
        ticks += prep.ticks;
        if (prep.ticks > 0) snap = await ctx.snapshot(false);
      }

      if (
        isDocked(entry) &&
        (entry.state.location.docked_at === opts.targetBaseId ||
          (targetPoiId !== undefined && entry.state.location.poi_id === targetPoiId))
      ) {
        return ticks > 0
          ? succeeded(`Docked at ${entry.state.location.docked_at ?? opts.targetBaseId}`, ticks)
          : alreadySatisfied(`Already docked at ${opts.targetBaseId}`);
      }

      if (targetPoiId && entry.state.location.poi_id !== targetPoiId) {
        const transit = await travelToPoiSingleStep(ctx, snap, entry, targetPoiId, ticks);
        if (!transit.ok) return transit.result;
        snap = transit.snap;
        entry = transit.entry;
        ticks += transit.ticks;
      } else if (isDocked(entry) && entry.state.location.docked_at !== opts.targetBaseId) {
        const undockRes = await ctx.execute([prayerActions.undock()], "undock from other station");
        ticks += 1;
        if (!undockRes.ok) return fromBatchFailure(undockRes, ticks);
        snap = undockRes.snapshot;
        entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      }

      const dockRes = await ctx.execute([prayerActions.dock()], `dock at ${opts.targetBaseId}`);
      ticks += 1;
      if (!dockRes.ok) return fromBatchFailure(dockRes, ticks);

      entry = dockRes.snapshot.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      if (!isDocked(entry)) {
        return failed(
          `Dock command finished but bot is not docked at ${opts.targetBaseId}`,
          ticks,
          batchResultMeta(dockRes),
        );
      }
      return succeeded(
        `Docked at ${entry.state.location.docked_at ?? opts.targetBaseId}`,
        ticks,
        batchResultMeta(dockRes),
      );
    },
  };
}

export function navigateViaRoute(opts: GoalOptionsMap["navigate-via-route"]): Goal {
  const finalSystem = hopSystemId(opts.route[opts.route.length - 1]!);
  const checkSatisfied = (entry: FleetEntry): boolean => {
    const atDest = opts.targetPoiId
      ? entry.state.location.poi_id === opts.targetPoiId ||
        entry.state.location.docked_at === opts.targetPoiId
      : entry.state.location.system_id === finalSystem;
    if (!atDest) return false;
    if (opts.dock) return isDocked(entry);
    return true;
  };

  return {
    name: `navigate-via-route(${opts.targetPoiId ?? finalSystem})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return checkSatisfied(entry);
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      let snap = await ctx.snapshot(true);
      let entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      if (checkSatisfied(entry)) {
        return alreadySatisfied(
          opts.targetPoiId
            ? `Already at ${opts.targetPoiId}${opts.dock ? " (docked)" : ""}`
            : `Already in system ${finalSystem}${opts.dock ? " (docked)" : ""}`,
        );
      }

      const systems = opts.route.map(hopSystemId);
      const currentSys = entry.state.location.system_id;
      const curIdx = systems.findIndex((s) => s === currentSys);

      if (opts.direct) {
        if (curIdx < 0 && systems.length > 0 && currentSys) {
          return failed(
            `Direct route rejected: current system ${currentSys} is not on route [${systems.join(" -> ")}]`,
            0,
          );
        }
        const remainingJumps = curIdx >= 0 ? systems.length - 1 - curIdx : systems.length;
        const reserve = opts.fuelReserve ?? 0;
        const { fuel } = shipFuel(entry);
        const burn = estimateJumpBurn(snap, entry);
        if (burn > 0) {
          const legs = remainingJumps + (opts.roundTrip ? systems.length : 0);
          const required = burn * legs + reserve;
          if (fuel < required) {
            return failed(
              `Insufficient onboard fuel (${fuel}) for direct route requiring ${required} fuel (reserve ${reserve})`,
              0,
            );
          }
        } else if (reserve > 0 && remainingJumps > 0 && fuel <= reserve) {
          return failed(
            `Insufficient fuel (${fuel}) for reserve ${reserve} on direct route`,
            0,
          );
        }
      }

      // Skip already-passed prefix if the bot is already partway along the route.
      const hopsToRun = curIdx >= 0 ? opts.route.slice(curIdx + 1) : opts.route;

      let ticks = 0;
      const reserve = opts.fuelReserve ?? 0;
      let lastMeta: TransitMeta = {};

      for (const hop of hopsToRun) {
        if (ctx.isAborted()) {
          return failed(`Navigation aborted before hop ${hopSystemId(hop)}`, ticks);
        }
        const nextSys = hopSystemId(hop);
        if (entry.state.location.system_id !== nextSys) {
          const { fuel } = shipFuel(entry);
          if (reserve > 0 && fuel <= reserve) {
            return failed(
              `Insufficient fuel (${fuel}) for reserve ${reserve} before jumping to ${nextSys}`,
              ticks,
            );
          }

          if (isDocked(entry)) {
            const undockRes = await ctx.execute([prayerActions.undock()], "undock before jump");
            ticks += 1;
            if (!undockRes.ok) return fromBatchFailure(undockRes, ticks);
            snap = undockRes.snapshot;
            entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
          }

          const jumpRes = await ctx.execute(
            [prayerActions.jump(nextSys)],
            `jump to ${nextSys}`,
          );
          ticks += 1;
          if (!jumpRes.ok) return fromBatchFailure(jumpRes, ticks);
          lastMeta = batchResultMeta(jumpRes);

          snap = jumpRes.snapshot;
          entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
        }

        if (!opts.direct && hopRefuel(hop)) {
          const sysView = ctx.accounts.getSystemView(snap, nextSys);
          const stationPoi = sysView.pois.find((p) => p.hasBase || p.baseId);
          if (!stationPoi) {
            return failed(`Refuel hop requested in ${nextSys}, but no station POI is known`, ticks);
          }
          const dockRes = await dockAt({
            targetBaseId: stationPoi.baseId ?? stationPoi.id,
            targetPoiId: stationPoi.id,
          }).execute(ctx);
          ticks += dockRes.ticksUsed;
          if (!dockRes.success) return failed(dockRes.message, ticks, { reconcileRequired: dockRes.reconcileRequired });

          const refuelRes = await ctx.execute([prayerActions.refuel()], `refuel at ${nextSys}`);
          ticks += 1;
          if (!refuelRes.ok) return fromBatchFailure(refuelRes, ticks);
          lastMeta = batchResultMeta(refuelRes);

          snap = refuelRes.snapshot;
          entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
        }
      }

      if (entry.state.location.system_id !== finalSystem) {
        return failed(
          `Route finished in ${entry.state.location.system_id ?? "unknown"}, expected ${finalSystem}`,
          ticks,
          lastMeta,
        );
      }

      if (opts.targetPoiId) {
        const knownPoi = ctx.accounts.findPoiForLocation(snap, opts.targetPoiId);
        const resolvedPoiId = knownPoi?.id ?? opts.targetPoiId;
        if (opts.direct) {
          if (entry.state.location.poi_id !== resolvedPoiId && entry.state.location.docked_at !== opts.targetPoiId) {
            if (isDocked(entry)) {
              const undockRes = await ctx.execute([prayerActions.undock()], "undock before final travel");
              ticks += 1;
              if (!undockRes.ok) return fromBatchFailure(undockRes, ticks);
              snap = undockRes.snapshot;
              entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
            }
            const travelRes = await ctx.execute([prayerActions.travel(resolvedPoiId)], `travel to ${resolvedPoiId}`);
            ticks += 1;
            if (!travelRes.ok) return fromBatchFailure(travelRes, ticks);
            lastMeta = batchResultMeta(travelRes);
            snap = travelRes.snapshot;
            entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
          }
          if (opts.dock && !isDocked(entry)) {
            const dockRes = await ctx.execute([prayerActions.dock()], `dock at ${resolvedPoiId}`);
            ticks += 1;
            if (!dockRes.ok) return fromBatchFailure(dockRes, ticks);
            lastMeta = batchResultMeta(dockRes);
            snap = dockRes.snapshot;
            entry = snap.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
          }
          if (
            entry.state.location.poi_id !== resolvedPoiId &&
            entry.state.location.docked_at !== opts.targetPoiId
          ) {
            return failed(
              `Direct route finished at POI ${entry.state.location.poi_id ?? "unknown"}, expected ${opts.targetPoiId}`,
              ticks,
              lastMeta,
            );
          }
          if (opts.dock && !isDocked(entry)) {
            return failed(
              `Direct route finished at ${opts.targetPoiId} but bot is not docked`,
              ticks,
              lastMeta,
            );
          }
          return succeeded(
            `Direct navigated to ${opts.targetPoiId}${opts.dock ? " (docked)" : ""}`,
            ticks,
            lastMeta,
          );
        }

        const finalStep = opts.dock
          ? await dockAt({ targetBaseId: opts.targetPoiId, targetPoiId: resolvedPoiId }).execute(ctx)
          : await goToPoi({ targetPoiId: resolvedPoiId }).execute(ctx);
        ticks += finalStep.ticksUsed;
        if (!finalStep.success) {
          return failed(finalStep.message, ticks, {
            reconcileRequired: finalStep.reconcileRequired,
            prayerRunId: finalStep.prayerRunId,
            data: finalStep.data,
          });
        }
        return succeeded(
          `Navigated to ${opts.targetPoiId}${opts.dock ? " (docked)" : ""}`,
          ticks,
          {
            prayerRunId: finalStep.prayerRunId ?? lastMeta.prayerRunId,
            data: finalStep.data ?? lastMeta.data,
          },
        );
      }

      if (opts.dock && !isDocked(entry)) {
        const sysView = ctx.accounts.getSystemView(snap, finalSystem);
        const stationPoi = sysView.pois.find((p) => p.hasBase || p.baseId);
        const dockStep = stationPoi
          ? await dockAt({
              targetBaseId: stationPoi.baseId ?? stationPoi.id,
              targetPoiId: stationPoi.id,
            }).execute(ctx)
          : await ensureDocked().execute(ctx);
        ticks += dockStep.ticksUsed;
        if (!dockStep.success) {
          return failed(dockStep.message, ticks, {
            reconcileRequired: dockStep.reconcileRequired,
            prayerRunId: dockStep.prayerRunId,
            data: dockStep.data,
          });
        }
        return succeeded(`Navigated to system ${finalSystem} (docked)`, ticks, {
          prayerRunId: dockStep.prayerRunId ?? lastMeta.prayerRunId,
          data: dockStep.data ?? lastMeta.data,
        });
      }

      return succeeded(`Navigated to system ${finalSystem}`, ticks, lastMeta);
    },
  };
}

export function navigateToSystem(opts: GoalOptionsMap["navigate-to-system"]): Goal {
  return {
    name: `navigate-to-system(${opts.targetSystemId})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      const entry = await ctx.botEntry();
      return entry.state.location.system_id === opts.targetSystemId;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);
      const curSys = entry.state.location.system_id;
      if (curSys === opts.targetSystemId) {
        return alreadySatisfied(`Already in system ${opts.targetSystemId}`);
      }

      if (curSys) {
        const hops = await resolveSystemHops(ctx, snap, entry, curSys, opts.targetSystemId, {
          safe: opts.safe,
        });
        if (hops && hops.length > 0) {
          return navigateViaRoute({
            route: hops,
            ...(opts.fuelReserve !== undefined ? { fuelReserve: opts.fuelReserve } : {}),
          }).execute(ctx);
        }
      }

      const { fuel } = shipFuel(entry);
      if (opts.fuelReserve !== undefined && fuel <= opts.fuelReserve) {
        return failed(
          `Insufficient fuel (${fuel}) for reserve ${opts.fuelReserve} before navigating to ${opts.targetSystemId}`,
          0,
        );
      }

      let ticks = 0;
      if (isDocked(entry)) {
        const undockRes = await ctx.execute([prayerActions.undock()], "undock before system jump");
        ticks += 1;
        if (!undockRes.ok) return fromBatchFailure(undockRes, ticks);
      }

      const jumpRes = await ctx.execute(
        [prayerActions.jump(opts.targetSystemId)],
        `jump to ${opts.targetSystemId}`,
      );
      ticks += 1;
      if (!jumpRes.ok) return fromBatchFailure(jumpRes, ticks);

      const after = jumpRes.snapshot.fleet.bots[ctx.botId] ?? (await ctx.botEntry());
      if (after.state.location.system_id !== opts.targetSystemId) {
        return failed(
          `Expected system ${opts.targetSystemId}, observed ${after.state.location.system_id ?? "unknown"}`,
          ticks,
          batchResultMeta(jumpRes),
        );
      }
      return succeeded(`Navigated to system ${opts.targetSystemId}`, ticks, batchResultMeta(jumpRes));
    },
  };
}

/**
 * Resolve a legacy Prayer `go` identifier (`wormhole:<poi>`, `rescue:<origin>:<dest>`,
 * `explore:<dest>`, or plain POI/base/system id) into single-step Prayer primitives.
 */
export function navigateToIdentifier(opts: GoalOptionsMap["navigate-to-identifier"]): Goal {
  const raw = opts.target.trim();
  return {
    name: `navigate-to-identifier(${raw})`,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      if (raw.startsWith("wormhole:")) return false;
      const snap = await ctx.snapshot(false);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return false;
      const dest = raw.startsWith("rescue:")
        ? raw.slice("rescue:".length).split(":").slice(1).join(":")
        : raw.startsWith("explore:")
          ? raw.slice("explore:".length)
          : raw;
      if (!dest) return false;
      const poi = ctx.accounts.findPoiForLocation(snap, dest);
      if (poi) return entry.state.location.poi_id === poi.id && !isDocked(entry);
      return entry.state.location.system_id === dest;
    },
    async execute(ctx: GoalContext): Promise<GoalResult> {
      const snap = await ctx.snapshot(true);
      const entry = snap.fleet.bots[ctx.botId];
      if (!entry) return failed(`Bot ${ctx.botId} missing from snapshot`, 0);

      if (raw.startsWith("wormhole:")) {
        const poiId = raw.slice("wormhole:".length).trim();
        if (!poiId || isDocked(entry) || entry.state.location.poi_id !== poiId) {
          return failed("Crossing requires an undocked ship at the specified entrance", 0);
        }
        const res = await ctx.execute([prayerActions.jumpWormhole(poiId)], `jump wormhole ${poiId}`);
        if (!res.ok) return fromBatchFailure(res, 1);
        return succeeded(`Jumped wormhole ${poiId}`, 1, batchResultMeta(res));
      }

      if (raw.startsWith("rescue:")) {
        const rest = raw.slice("rescue:".length);
        const sep = rest.indexOf(":");
        if (sep <= 0 || sep === rest.length - 1) {
          return failed("Expected rescue:origin:destination", 0);
        }
        const origin = rest.slice(0, sep);
        const dest = rest.slice(sep + 1);
        const here = entry.state.location.system_id;
        const poi = ctx.accounts.findPoiForLocation(snap, dest);
        if (poi) {
          if (here === poi.systemId && entry.state.location.poi_id === poi.id && !isDocked(entry)) {
            return alreadySatisfied("Rescue leg complete.");
          }
          const isLocalMouth = poi.systemId === origin && poi.type === "wormhole_entrance";
          const burn = estimateJumpBurn(snap, entry);
          const { fuel, maxFuel } = shipFuel(entry);
          const funded = burn <= 0 || (Math.floor(fuel / burn) >= 5 && fuel <= maxFuel);
          if (here !== origin || !isLocalMouth || !funded) {
            return failed("Rescue needs a direct lane or local entrance and four burns in reserve", 0);
          }
          let ticks = 0;
          if (isDocked(entry)) {
            const u = await ctx.execute([prayerActions.undock()], "undock for rescue");
            ticks += 1;
            if (!u.ok) return fromBatchFailure(u, ticks);
          }
          const t = await ctx.execute([prayerActions.travel(poi.id)], `rescue travel to ${poi.id}`);
          ticks += 1;
          if (!t.ok) return fromBatchFailure(t, ticks);
          return succeeded(`Rescue traveled to ${poi.id}`, ticks, batchResultMeta(t));
        }

        if (here === dest) {
          return alreadySatisfied("Rescue leg complete.");
        }
        const sysRec = snap.world.map?.systems.find((s) => s.id === origin);
        const directLane =
          Boolean(entry.state.location.connections?.includes(dest)) ||
          Boolean(sysRec?.connections?.includes(dest));
        const burn = estimateJumpBurn(snap, entry);
        const { fuel, maxFuel } = shipFuel(entry);
        const funded = burn <= 0 || (Math.floor(fuel / burn) >= 5 && fuel <= maxFuel);
        if (here !== origin || !directLane || !funded) {
          return failed("Rescue needs a direct lane or local entrance and four burns in reserve", 0);
        }
        let ticks = 0;
        if (isDocked(entry)) {
          const u = await ctx.execute([prayerActions.undock()], "undock for rescue jump");
          ticks += 1;
          if (!u.ok) return fromBatchFailure(u, ticks);
        }
        const j = await ctx.execute([prayerActions.jump(dest)], `rescue jump to ${dest}`);
        ticks += 1;
        if (!j.ok) return fromBatchFailure(j, ticks);
        return succeeded(`Rescue jumped to ${dest}`, ticks, batchResultMeta(j));
      }

      const dest = raw.startsWith("explore:") ? raw.slice("explore:".length).trim() : raw;
      if (!dest) return failed(`Empty navigation identifier '${opts.target}'`, 0);

      const knownPoi = ctx.accounts.findPoiForLocation(snap, dest);
      if (knownPoi) {
        return goToPoi({ targetPoiId: knownPoi.id }).execute(ctx);
      }
      const knownSys = snap.world.map?.systems.find((s) => s.id === dest);
      if (knownSys) {
        return navigateToSystem({ targetSystemId: knownSys.id }).execute(ctx);
      }
      return goToPoi({ targetPoiId: dest }).execute(ctx);
    },
  };
}
