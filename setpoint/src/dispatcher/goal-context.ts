/**
 * Goal execution context and core Goal interface for Setpoint on stateless Prayer.
 */

import type { PrayerAccountManager } from "../prayer/account-manager.js";
import type { ExecuteBatchResult, PrayerActionExecutor } from "../prayer/executor.js";
import type { FleetEntry, PrayerAction, StateSnapshot } from "../prayer/types.js";
import type { GoalResult, ProgressRef } from "../protocol/results.js";
import type { RouteHop } from "../protocol/routes.js";

export interface GoalContext {
  /** Account selector (botId or username) as requested by caller. */
  readonly accountId: string;
  /** Canonical Prayer botId. */
  readonly botId: string;
  /** Live in-game username. */
  readonly username: string;
  readonly accounts: PrayerAccountManager;
  readonly executor: PrayerActionExecutor;
  readonly signal?: AbortSignal;
  readonly progress?: ProgressRef;
  readonly routes?: Record<string, RouteHop[]>;
  readonly onStep?: (stepName: string) => void;

  /** Fetch live state snapshot from Prayer. */
  snapshot(force?: boolean): Promise<StateSnapshot>;
  /** Fetch live FleetEntry for this bot. Throws if bot is missing from snapshot. */
  botEntry(force?: boolean): Promise<FleetEntry>;
  /** Execute one atomic action batch via stateless Prayer. */
  execute(actions: readonly PrayerAction[], description?: string): Promise<ExecuteBatchResult>;
  /** Check whether execution has been aborted. */
  isAborted(): boolean;
  /** Resolve a route between two systems using configured overrides or Prayer's route solver. */
  resolveRoute(
    fromSystemId: string,
    toSystemId: string,
    opts?: { safe?: boolean },
  ): Promise<RouteHop[] | null>;
}

export interface Goal {
  readonly name: string;
  isSatisfied(ctx: GoalContext): Promise<boolean>;
  execute(ctx: GoalContext): Promise<GoalResult>;
}

export interface MakeGoalContextOptions {
  accountId: string;
  botId: string;
  username: string;
  accounts: PrayerAccountManager;
  executor: PrayerActionExecutor;
  signal?: AbortSignal;
  progress?: ProgressRef;
  routes?: Record<string, RouteHop[]>;
  onStep?: (stepName: string) => void;
}

export function makeGoalContext(opts: MakeGoalContextOptions): GoalContext {
  return {
    accountId: opts.accountId,
    botId: opts.botId,
    username: opts.username,
    accounts: opts.accounts,
    executor: opts.executor,
    ...(opts.signal ? { signal: opts.signal } : {}),
    ...(opts.progress ? { progress: opts.progress } : {}),
    ...(opts.routes ? { routes: opts.routes } : {}),
    ...(opts.onStep ? { onStep: opts.onStep } : {}),

    async snapshot(force = true): Promise<StateSnapshot> {
      return opts.accounts.getSnapshot({ force, signal: opts.signal });
    },

    async botEntry(force = true): Promise<FleetEntry> {
      const snap = await opts.accounts.getSnapshot({ force, signal: opts.signal });
      const entry = snap.fleet.bots[opts.botId];
      if (!entry) {
        throw new Error(`Bot '${opts.botId}' (${opts.username}) not present in Prayer state snapshot`);
      }
      return entry;
    },

    async execute(
      actions: readonly PrayerAction[],
      description?: string,
    ): Promise<ExecuteBatchResult> {
      return opts.executor.execute(opts.botId, actions, {
        signal: opts.signal,
        description,
      });
    },

    isAborted(): boolean {
      return Boolean(opts.signal?.aborted);
    },

    async resolveRoute(
      fromSystemId: string,
      toSystemId: string,
      routeOpts?: { safe?: boolean },
    ): Promise<RouteHop[] | null> {
      if (fromSystemId === toSystemId) return [toSystemId];
      const key = `${fromSystemId}->${toSystemId}`;
      const explicit = opts.routes?.[key];
      if (explicit && explicit.length > 0) {
        return explicit;
      }
      const route = await opts.accounts.route(fromSystemId, toSystemId, routeOpts, {
        signal: opts.signal,
      });
      if (!route || route.hops.length === 0) return null;
      return route.hops;
    },
  };
}

/** Normalize a bot's live cargo into a positive itemId -> quantity map. */
export function cargoMap(entry: FleetEntry): Record<string, number> {
  const out: Record<string, number> = {};
  for (const [itemId, qty] of Object.entries(entry.state.cargo)) {
    if (typeof qty === "number" && qty > 0) {
      out[itemId] = qty;
    }
  }
  return out;
}

/** Return total quantity of an item currently in cargo. */
export function cargoQty(entry: FleetEntry, itemId: string): number {
  const qty = entry.state.cargo[itemId];
  return typeof qty === "number" && qty > 0 ? qty : 0;
}

/** Return remaining cargo capacity (conservative lower bound). */
export function freeCargoCapacity(entry: FleetEntry): number {
  return Math.max(0, entry.state.cargo_capacity - entry.state.cargo_used);
}

/** Return unit cargo volume for an item from catalog or live cargo metadata (defaults to 1). */
export function itemUnitSize(snap: StateSnapshot | undefined, entry: FleetEntry | undefined, itemId: string): number {
  const catalogSize = snap?.catalog?.itemsById?.[itemId]?.size;
  if (typeof catalogSize === "number" && Number.isFinite(catalogSize) && catalogSize > 0) {
    return catalogSize;
  }
  const cargoItemSize = entry?.state.cargo_items?.find((i) => i.item_id === itemId)?.size;
  if (typeof cargoItemSize === "number" && Number.isFinite(cargoItemSize) && cargoItemSize > 0) {
    return cargoItemSize;
  }
  return 1;
}

/** Return maximum whole units of `itemId` that fit in remaining cargo volume. */
export function maxUnitsForFreeCargo(snap: StateSnapshot | undefined, entry: FleetEntry, itemId: string): number {
  const free = freeCargoCapacity(entry);
  if (free <= 0) return 0;
  const size = itemUnitSize(snap, entry, itemId);
  return Math.floor(free / size);
}

/** Return true if the bot is docked at a base. */
export function isDocked(entry: FleetEntry): boolean {
  const base = entry.state.location.docked_at;
  return typeof base === "string" && base.length > 0;
}

/** Return the active station location key (docked base or current POI). */
export function currentLocationKey(entry: FleetEntry): string {
  return entry.state.location.docked_at ?? entry.state.location.poi_id ?? "";
}

/** Return live ship fuel and maxFuel. */
export function shipFuel(entry: FleetEntry): { fuel: number; maxFuel: number } {
  const fuel = entry.state.fuel ?? entry.state.ship.fuel ?? 0;
  const maxFuel = entry.state.max_fuel ?? entry.state.ship.max_fuel ?? fuel;
  return { fuel, maxFuel };
}

/** Return live ship hull and maxHull. */
export function shipHull(entry: FleetEntry): { hull: number; maxHull: number } {
  const hull = entry.state.ship.hull ?? 0;
  const maxHull = entry.state.ship.max_hull ?? hull;
  return { hull, maxHull };
}

/** Return live player credits. */
export function playerCredits(entry: FleetEntry): number {
  return entry.state.player.credits ?? 0;
}

/** Extract standardized metadata from a completed Prayer batch result. */
export function batchResultMeta(res: ExecuteBatchResult): {
  prayerRunId?: string;
  data?: Record<string, unknown>;
} {
  const data: Record<string, unknown> = {};
  if (res.response?.progress) data["progress"] = res.response.progress;
  if (res.response) data["response"] = res.response;
  return {
    ...(res.runId ? { prayerRunId: res.runId } : {}),
    ...(Object.keys(data).length > 0 ? { data } : {}),
  };
}

/** Convert an ExecuteBatchResult failure into a standard GoalResult, preserving reconcileRequired and metadata. */
export function fromBatchFailure(res: ExecuteBatchResult, ticksUsed: number): GoalResult {
  const meta = batchResultMeta(res);
  return {
    success: false,
    message: res.message,
    alreadySatisfied: false,
    ticksUsed,
    ...(res.uncertain || res.disposition === "reconcile" ? { reconcileRequired: true } : {}),
    ...meta,
  };
}
