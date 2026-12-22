/**
 * Fleet-wide orchestration primitives over stateless Prayer:
 * - `batchGoal`: run one declarative goal across multiple idle bots concurrently (no preemption).
 * - `fleetPlan`: run distinct declarative goals across multiple bots concurrently, with optional all-or-nothing reservation.
 * - `fleetMove`: relocate a group of bots to a target system/POI/base.
 * - `fleetHandoff`: generic two-bot rendezvous and credit/item transfer (plus optional recipient deposit).
 * - `assignFleet`: global conflict-free minimum-cost assignment of connected idle bots to tasks
 *   using live `prayer.state()` + `prayer.routes()` (Hungarian / Kuhn-Munkres solver), with
 *   rich capability filters and optional atomic auto-lease of assigned bots.
 */

import { createGoalFromRaw } from "../dispatcher/goal-registry.js";
import { isConnectedStatus, type PrayerAccountManager } from "../prayer/account-manager.js";
import type { FleetEntry, StateSnapshot } from "../prayer/types.js";
import {
  type GoalOptionsMap,
  type GoalType,
  GoalValidationError,
  type SequenceStepSpec,
} from "../protocol/goals.js";
import {
  failed,
  fleetOperation,
  type FleetOperationResult,
  type GoalResult,
} from "../protocol/results.js";
import { type RouteHop, validateRoutesMap } from "../protocol/routes.js";
import { AccountBusyError, type LeaseRecord } from "../server/lease-manager.js";

export interface FleetTaskSpec {
  /** Stable identifier for this task (e.g. route/lane/station/contract ID). */
  taskId: string;
  /** Target system for travel-cost scoring (optional; 0 travel cost if omitted). */
  targetSystemId?: string;
  /** Optional minimum cargo capacity required. */
  minCargoCapacity?: number;
  /** Optional minimum liquid credits required. */
  minCredits?: number;
  /** Optional minimum fuel percentage (0..100) required. */
  minFuelPct?: number;
  /** Optional requirement that the bot is currently docked. */
  requireDocked?: boolean;
  /** Optional required ship class IDs (any match allowed). */
  requiredShipClasses?: string[];
  /** Optional required installed module IDs (all must be present). */
  requiredModules?: string[];
  /** Optional candidate allowlist (botId or username). */
  allowedAccounts?: string[];
  /** Optional candidate denylist (botId or username). */
  excludeAccounts?: string[];
  /** Optional excluded current system IDs (skip bots currently in these systems). */
  excludeSystems?: string[];
  /** Optional maximum route jump count allowed from bot's current system to targetSystemId. */
  maxJumps?: number;
  /** Goal to dispatch when executing assignments (optional in dryRun mode). */
  goal?: { type: GoalType; options?: Record<string, unknown> };
  /** Lower number = higher priority (default 0). */
  priority?: number;
}

export interface FleetAssignmentEntry {
  taskId: string;
  accountId: string;
  botId: string;
  username: string;
  cost: number;
  jumps: number | null;
}

export interface AssignFleetResult {
  assignments: FleetAssignmentEntry[];
  unassignedTasks: Array<{ taskId: string; reason: string }>;
  unassignedAccounts: string[];
  /** Present when `leaseOwner` was requested and at least one bot was assigned. */
  lease?: LeaseRecord;
  execution?: FleetOperationResult;
}

export interface FleetPlanItem {
  account: string;
  type: GoalType;
  options?: Record<string, unknown>;
  routes?: Record<string, RouteHop[]>;
}

export interface FleetHandoffParams {
  donor: string;
  recipient: string;
  systemId: string;
  poiId?: string;
  baseId?: string;
  credits?: number;
  items?: Array<{ itemId: string; quantity: number }>;
  donorFrom?: "cargo" | "storage";
  recipientDepositTo?: "none" | "personal" | "faction";
  refuel?: boolean;
  safe?: boolean;
  leaseId?: string;
}

export interface FleetHandoffResult {
  success: boolean;
  message: string;
  ticksUsed: number;
  reconcileRequired?: boolean;
  phase: "completed" | "rendezvous" | "transfer" | "deposit";
  donor: { botId: string; username: string };
  recipient: { botId: string; username: string };
  rendezvous: FleetOperationResult;
  transfer?: GoalResult;
  deposit?: GoalResult;
}

export interface FleetDispatcher {
  isAccountBusy(botId: string, leaseId?: string): boolean;
  runGoalForAccount<T extends GoalType>(
    accountId: string,
    type: T,
    options: GoalOptionsMap[T],
    signal?: AbortSignal,
    extra?: { routes?: Record<string, RouteHop[]>; leaseId?: string },
  ): Promise<GoalResult>;
  acquireInternalLease?(params: {
    botIds: readonly string[];
    owner: string;
    ttlSec?: number;
    allOrNothing?: boolean;
  }): LeaseRecord;
  releaseInternalLease?(leaseId: string): void;
}

function withTemporaryLease<T>(
  dispatcher: FleetDispatcher,
  botIds: readonly string[],
  owner: string,
  callerLeaseId: string | undefined,
  fn: (effectiveLeaseId: string | undefined) => Promise<T>,
): Promise<T> {
  if (callerLeaseId !== undefined || !dispatcher.acquireInternalLease) {
    return fn(callerLeaseId);
  }
  const lease = dispatcher.acquireInternalLease({
    botIds,
    owner,
    ttlSec: 300,
    allOrNothing: true,
  });
  return fn(lease.leaseId).finally(() => {
    dispatcher.releaseInternalLease?.(lease.leaseId);
  });
}

/**
 * Execute one declarative goal concurrently across a set of accounts.
 * Busy accounts are skipped cleanly (zero preemption) unless `allOrNothing: true`,
 * in which case all target bots are atomically reserved or `AccountBusyError` is thrown.
 */
export async function batchGoal<T extends GoalType>(
  dispatcher: FleetDispatcher,
  accountsManager: PrayerAccountManager,
  accountIds: readonly string[],
  type: T,
  options: GoalOptionsMap[T],
  signal?: AbortSignal,
  extra?: { leaseId?: string; allOrNothing?: boolean },
): Promise<FleetOperationResult> {
  if (accountIds.length === 0) {
    return fleetOperation({}, 0, "No accounts specified");
  }

  if (extra?.allOrNothing) {
    const resolvedList = await Promise.all(
      accountIds.map(async (accountId) => ({
        accountId,
        resolved: await accountsManager.resolveBot(accountId, { signal }),
      })),
    );
    const botIds = [...new Set(resolvedList.map((r) => r.resolved.botId))];
    if (extra.leaseId !== undefined) {
      for (const botId of botIds) {
        if (dispatcher.isAccountBusy(botId, extra.leaseId)) {
          throw new AccountBusyError(botId, "busy or not covered by supplied lease");
        }
      }
    }

    return withTemporaryLease(dispatcher, botIds, "internal:batch-goal", extra.leaseId, async (leaseId) => {
      const results: Record<string, GoalResult> = {};
      await Promise.all(
        resolvedList.map(async ({ accountId, resolved }) => {
          try {
            results[accountId] = await dispatcher.runGoalForAccount(
              resolved.botId,
              type,
              options,
              signal,
              { ...(leaseId ? { leaseId } : {}) },
            );
          } catch (err) {
            results[accountId] = failed(err instanceof Error ? err.message : String(err), 0);
          }
        }),
      );
      return fleetOperation(results);
    });
  }

  const results: Record<string, GoalResult> = {};
  await Promise.all(
    accountIds.map(async (accountId) => {
      try {
        const resolved = await accountsManager.resolveBot(accountId, { signal });
        if (dispatcher.isAccountBusy(resolved.botId, extra?.leaseId)) {
          results[accountId] = failed(
            `Account '${accountId}' (${resolved.botId}) is busy; skipped without preemption`,
            0,
          );
          return;
        }
        results[accountId] = await dispatcher.runGoalForAccount(
          resolved.botId,
          type,
          options,
          signal,
          { ...(extra?.leaseId ? { leaseId: extra.leaseId } : {}) },
        );
      } catch (err) {
        results[accountId] = failed(err instanceof Error ? err.message : String(err), 0);
      }
    }),
  );

  return fleetOperation(results);
}

/**
 * Execute a heterogeneous set of declarative goals concurrently across multiple accounts.
 * Validates all goal payloads and routes before touching any bot.
 * Rejects duplicate target bots in the same plan.
 */
export async function fleetPlan(
  dispatcher: FleetDispatcher,
  accountsManager: PrayerAccountManager,
  params: {
    items: readonly FleetPlanItem[];
    allOrNothing?: boolean;
    leaseId?: string;
  },
  signal?: AbortSignal,
): Promise<FleetOperationResult> {
  if (!Array.isArray(params.items) || params.items.length === 0) {
    throw new GoalValidationError("'items' must be a non-empty array of fleet plan items");
  }

  // Up-front validation of every goal and route before any bot mutation.
  const validated = params.items.map((item, idx) => {
    if (!item || typeof item.account !== "string" || !item.account.trim()) {
      throw new GoalValidationError(`items[${idx}].account must be a non-empty string`);
    }
    if (typeof item.type !== "string" || !item.type.trim()) {
      throw new GoalValidationError(`items[${idx}].type must be a non-empty string`);
    }
    const { type, options } = createGoalFromRaw(item.type, item.options ?? {});
    const routes = item.routes ? validateRoutesMap(item.routes) : undefined;
    return { account: item.account, type, options, routes };
  });

  // Resolve all bots and ensure no bot appears twice in the same concurrent plan.
  const resolvedItems = await Promise.all(
    validated.map(async (item) => ({
      ...item,
      resolved: await accountsManager.resolveBot(item.account, { signal }),
    })),
  );

  const seenBots = new Set<string>();
  for (const item of resolvedItems) {
    if (seenBots.has(item.resolved.botId)) {
      throw new GoalValidationError(
        `Duplicate target account '${item.account}' (${item.resolved.botId}) in fleet plan`,
      );
    }
    seenBots.add(item.resolved.botId);
  }

  const botIds = resolvedItems.map((i) => i.resolved.botId);

  if (params.allOrNothing) {
    if (params.leaseId !== undefined) {
      for (const botId of botIds) {
        if (dispatcher.isAccountBusy(botId, params.leaseId)) {
          throw new AccountBusyError(botId, "busy or not covered by supplied lease");
        }
      }
    }
    return withTemporaryLease(dispatcher, botIds, "internal:fleet-plan", params.leaseId, async (leaseId) => {
      const results: Record<string, GoalResult> = {};
      await Promise.all(
        resolvedItems.map(async (item) => {
          try {
            results[item.account] = await dispatcher.runGoalForAccount(
              item.resolved.botId,
              item.type,
              item.options as GoalOptionsMap[typeof item.type],
              signal,
              {
                ...(item.routes ? { routes: item.routes } : {}),
                ...(leaseId ? { leaseId } : {}),
              },
            );
          } catch (err) {
            results[item.account] = failed(err instanceof Error ? err.message : String(err), 0);
          }
        }),
      );
      return fleetOperation(results);
    });
  }

  const results: Record<string, GoalResult> = {};
  await Promise.all(
    resolvedItems.map(async (item) => {
      try {
        if (dispatcher.isAccountBusy(item.resolved.botId, params.leaseId)) {
          results[item.account] = failed(
            `Account '${item.account}' (${item.resolved.botId}) is busy; skipped without preemption`,
            0,
          );
          return;
        }
        results[item.account] = await dispatcher.runGoalForAccount(
          item.resolved.botId,
          item.type,
          item.options as GoalOptionsMap[typeof item.type],
          signal,
          {
            ...(item.routes ? { routes: item.routes } : {}),
            ...(params.leaseId ? { leaseId: params.leaseId } : {}),
          },
        );
      } catch (err) {
        results[item.account] = failed(err instanceof Error ? err.message : String(err), 0);
      }
    }),
  );
  return fleetOperation(results);
}

/** Move a group of accounts to a system/POI/station (and optionally refuel/repair). */
export async function fleetMove(
  dispatcher: FleetDispatcher,
  accountsManager: PrayerAccountManager,
  params: {
    accounts: readonly string[];
    systemId: string;
    poiId?: string;
    baseId?: string;
    refuel?: boolean;
    repair?: boolean;
    safe?: boolean;
    allOrNothing?: boolean;
    leaseId?: string;
  },
  signal?: AbortSignal,
): Promise<FleetOperationResult> {
  const extra = {
    ...(params.leaseId ? { leaseId: params.leaseId } : {}),
    ...(params.allOrNothing !== undefined ? { allOrNothing: params.allOrNothing } : {}),
  };

  if (params.baseId && params.poiId) {
    return batchGoal(
      dispatcher,
      accountsManager,
      params.accounts,
      "prepare-at-station",
      {
        systemId: params.systemId,
        poiId: params.poiId,
        baseId: params.baseId,
        refuel: params.refuel ?? true,
        repair: params.repair ?? false,
      },
      signal,
      extra,
    );
  }
  if (params.poiId) {
    return batchGoal(
      dispatcher,
      accountsManager,
      params.accounts,
      "sequence",
      {
        name: `move-to-poi(${params.systemId}/${params.poiId})`,
        steps: [
          {
            type: "navigate-to-system",
            options: {
              targetSystemId: params.systemId,
              ...(params.safe !== undefined ? { safe: params.safe } : {}),
            },
          },
          {
            type: "go-to-poi",
            options: { targetPoiId: params.poiId },
          },
        ],
      },
      signal,
      extra,
    );
  }
  return batchGoal(
    dispatcher,
    accountsManager,
    params.accounts,
    "navigate-to-system",
    {
      targetSystemId: params.systemId,
      ...(params.safe !== undefined ? { safe: params.safe } : {}),
    },
    signal,
    extra,
  );
}

/**
 * Generic two-bot rendezvous and credit/item handoff.
 * Atomically reserves both bots across the entire rendezvous -> transfer -> optional deposit workflow.
 */
export async function fleetHandoff(
  dispatcher: FleetDispatcher,
  accountsManager: PrayerAccountManager,
  params: FleetHandoffParams,
  signal?: AbortSignal,
): Promise<FleetHandoffResult> {
  if (!params.donor?.trim()) {
    throw new GoalValidationError("'donor' must be a non-empty string");
  }
  if (!params.recipient?.trim()) {
    throw new GoalValidationError("'recipient' must be a non-empty string");
  }
  if (!params.systemId?.trim()) {
    throw new GoalValidationError("'systemId' must be a non-empty string");
  }
  const credits = params.credits ?? 0;
  if (typeof credits !== "number" || !Number.isFinite(credits) || credits < 0) {
    throw new GoalValidationError("'credits' must be a finite number >= 0");
  }
  const items = params.items ?? [];
  for (let i = 0; i < items.length; i++) {
    const it = items[i]!;
    if (!it || typeof it.itemId !== "string" || !it.itemId.trim()) {
      throw new GoalValidationError(`items[${i}].itemId must be a non-empty string`);
    }
    if (typeof it.quantity !== "number" || !Number.isFinite(it.quantity) || it.quantity < 1) {
      throw new GoalValidationError(`items[${i}].quantity must be a finite number >= 1`);
    }
  }
  if (credits <= 0 && items.length === 0) {
    throw new GoalValidationError("fleetHandoff requires either 'credits > 0' or non-empty 'items'");
  }
  if (params.donorFrom !== undefined && params.donorFrom !== "cargo" && params.donorFrom !== "storage") {
    throw new GoalValidationError("'donorFrom' must be 'cargo' or 'storage'");
  }
  if (
    params.recipientDepositTo !== undefined &&
    params.recipientDepositTo !== "none" &&
    params.recipientDepositTo !== "personal" &&
    params.recipientDepositTo !== "faction"
  ) {
    throw new GoalValidationError("'recipientDepositTo' must be 'none', 'personal', or 'faction'");
  }

  const [donorRes, recipientRes] = await Promise.all([
    accountsManager.resolveBot(params.donor, { signal }),
    accountsManager.resolveBot(params.recipient, { signal }),
  ]);

  if (donorRes.botId === recipientRes.botId) {
    throw new GoalValidationError("'donor' and 'recipient' must resolve to different accounts");
  }

  const pairIds = [donorRes.botId, recipientRes.botId];
  if (params.leaseId !== undefined) {
    for (const id of pairIds) {
      if (dispatcher.isAccountBusy(id, params.leaseId)) {
        throw new AccountBusyError(id, "busy or not covered by supplied lease");
      }
    }
  }

  const donorInfo = { botId: donorRes.botId, username: donorRes.username };
  const recipientInfo = { botId: recipientRes.botId, username: recipientRes.username };

  return withTemporaryLease(dispatcher, pairIds, "internal:fleet-handoff", params.leaseId, async (leaseId) => {
    let ticksUsed = 0;

    // Phase 1: Rendezvous both bots concurrently.
    const rendezvous = await fleetMove(
      dispatcher,
      accountsManager,
      {
        accounts: pairIds,
        systemId: params.systemId,
        ...(params.poiId ? { poiId: params.poiId } : {}),
        ...(params.baseId ? { baseId: params.baseId } : {}),
        ...(params.refuel !== undefined ? { refuel: params.refuel } : {}),
        ...(params.safe !== undefined ? { safe: params.safe } : {}),
        ...(leaseId ? { leaseId } : {}),
      },
      signal,
    );
    ticksUsed += rendezvous.ticksUsed;

    if (!rendezvous.success) {
      const reconcileRequired = Object.values(rendezvous.accounts).some((r) => r.reconcileRequired);
      return {
        success: false,
        message: `Handoff rendezvous failed: ${rendezvous.message}`,
        ticksUsed,
        ...(reconcileRequired ? { reconcileRequired: true } : {}),
        phase: "rendezvous",
        donor: donorInfo,
        recipient: recipientInfo,
        rendezvous,
      };
    }

    // Phase 2: Donor executes all credit & item gifts atomically under its lock.
    const giftSteps: SequenceStepSpec[] = [];
    if (credits > 0) {
      giftSteps.push({
        type: "gift-to-player",
        options: {
          targetName: recipientRes.username,
          credits: true,
          quantity: credits,
        },
      });
    }
    for (const it of items) {
      giftSteps.push({
        type: "gift-to-player",
        options: {
          targetName: recipientRes.username,
          itemId: it.itemId,
          quantity: it.quantity,
          ...(params.donorFrom ? { from: params.donorFrom } : {}),
        },
      });
    }

    const transfer = await dispatcher.runGoalForAccount(
      donorRes.botId,
      "sequence",
      { name: `handoff-transfer(${donorRes.username}->${recipientRes.username})`, steps: giftSteps },
      signal,
      { ...(leaseId ? { leaseId } : {}) },
    );
    ticksUsed += transfer.ticksUsed;

    if (!transfer.success) {
      return {
        success: false,
        message: `Handoff transfer failed: ${transfer.message}`,
        ticksUsed,
        ...(transfer.reconcileRequired ? { reconcileRequired: true } : {}),
        phase: "transfer",
        donor: donorInfo,
        recipient: recipientInfo,
        rendezvous,
        transfer,
      };
    }

    // Phase 3 (optional): Recipient deposits transferred items into personal or faction storage.
    const depositTarget = params.recipientDepositTo ?? "none";
    if (depositTarget !== "none" && items.length > 0) {
      const depositType = depositTarget === "faction" ? "deposit-to-faction-storage" : "deposit-to-storage";
      const depositSteps: SequenceStepSpec[] = items.map((it) => ({
        type: depositType,
        options: { itemId: it.itemId, quantity: it.quantity },
      }));
      const deposit = await dispatcher.runGoalForAccount(
        recipientRes.botId,
        "sequence",
        { name: `handoff-deposit(${recipientRes.username}:${depositTarget})`, steps: depositSteps },
        signal,
        { ...(leaseId ? { leaseId } : {}) },
      );
      ticksUsed += deposit.ticksUsed;

      if (!deposit.success) {
        return {
          success: false,
          message: `Handoff recipient deposit failed: ${deposit.message}`,
          ticksUsed,
          ...(deposit.reconcileRequired ? { reconcileRequired: true } : {}),
          phase: "deposit",
          donor: donorInfo,
          recipient: recipientInfo,
          rendezvous,
          transfer,
          deposit,
        };
      }

      return {
        success: true,
        message: `Handoff completed (${donorRes.username} -> ${recipientRes.username}, deposited to ${depositTarget})`,
        ticksUsed,
        phase: "completed",
        donor: donorInfo,
        recipient: recipientInfo,
        rendezvous,
        transfer,
        deposit,
      };
    }

    return {
      success: true,
      message: `Handoff completed (${donorRes.username} -> ${recipientRes.username})`,
      ticksUsed,
      phase: "completed",
      donor: donorInfo,
      recipient: recipientInfo,
      rendezvous,
      transfer,
    };
  });
}

const INF = 1e9;

/**
 * Hungarian algorithm (Kuhn-Munkres) for rectangular minimum-cost assignment.
 * Given an N x M cost matrix (with INF for forbidden edges), returns
 * `assignment[row] = col` (or -1 if unassigned / forbidden).
 */
export function solveMinCostAssignment(costMatrix: readonly (readonly number[])[]): number[] {
  const n = costMatrix.length;
  if (n === 0) return [];
  const m = costMatrix[0]!.length;
  if (m === 0) return Array(n).fill(-1);

  const dim = Math.max(n, m);
  const a: number[][] = Array.from({ length: dim + 1 }, () => Array(dim + 1).fill(INF));
  for (let i = 0; i < n; i++) {
    for (let j = 0; j < m; j++) {
      a[i + 1]![j + 1] = costMatrix[i]![j]!;
    }
  }
  // Dummy rows/cols have a large but finite slack cost below INF so real edges are always preferred.
  const DUMMY = INF / 2;
  for (let i = 1; i <= dim; i++) {
    for (let j = 1; j <= dim; j++) {
      if (i > n || j > m) a[i]![j] = DUMMY;
    }
  }

  const u = Array<number>(dim + 1).fill(0);
  const v = Array<number>(dim + 1).fill(0);
  const p = Array<number>(dim + 1).fill(0);
  const way = Array<number>(dim + 1).fill(0);

  for (let i = 1; i <= dim; i++) {
    p[0] = i;
    let j0 = 0;
    const minv = Array<number>(dim + 1).fill(Number.POSITIVE_INFINITY);
    const used = Array<boolean>(dim + 1).fill(false);

    do {
      used[j0] = true;
      const i0 = p[j0]!;
      let delta = Number.POSITIVE_INFINITY;
      let j1 = 0;

      for (let j = 1; j <= dim; j++) {
        if (used[j]) continue;
        const cur = a[i0]![j]! - u[i0]! - v[j]!;
        if (cur < minv[j]!) {
          minv[j] = cur;
          way[j] = j0;
        }
        if (minv[j]! < delta) {
          delta = minv[j]!;
          j1 = j;
        }
      }

      for (let j = 0; j <= dim; j++) {
        if (used[j]) {
          u[p[j]!] = u[p[j]!]! + delta;
          v[j] = v[j]! - delta;
        } else {
          minv[j] = minv[j]! - delta;
        }
      }
      j0 = j1;
    } while (p[j0]! !== 0);

    do {
      const j1 = way[j0]!;
      p[j0] = p[j1]!;
      j0 = j1;
    } while (j0 !== 0);
  }

  const rowToCol = Array<number>(n).fill(-1);
  for (let j = 1; j <= m; j++) {
    const row = p[j]!;
    if (row >= 1 && row <= n && costMatrix[row - 1]![j - 1]! < INF / 4) {
      rowToCol[row - 1] = j - 1;
    }
  }
  return rowToCol;
}

function isBotEligible(entry: FleetEntry, task: FleetTaskSpec): boolean {
  if (entry.state.ship.incapacitated) return false;
  if (task.minCargoCapacity !== undefined && entry.state.cargo_capacity < task.minCargoCapacity) {
    return false;
  }
  if (task.minCredits !== undefined && (entry.state.player.credits ?? 0) < task.minCredits) {
    return false;
  }
  if (task.minFuelPct !== undefined) {
    const fuel = entry.state.fuel ?? entry.state.ship.fuel ?? 0;
    const maxFuel = entry.state.max_fuel ?? entry.state.ship.max_fuel ?? 0;
    const pct = maxFuel > 0 ? (fuel / maxFuel) * 100 : 0;
    if (pct < task.minFuelPct) return false;
  }
  if (task.requireDocked && !entry.state.location.docked_at) {
    return false;
  }
  if (task.excludeSystems && task.excludeSystems.length > 0) {
    const curSys = entry.state.location.system_id;
    if (curSys && task.excludeSystems.includes(curSys)) return false;
  }
  if (task.requiredShipClasses && task.requiredShipClasses.length > 0) {
    const cls = entry.state.ship.class_id ?? "";
    if (!task.requiredShipClasses.includes(cls)) return false;
  }
  if (task.requiredModules && task.requiredModules.length > 0) {
    for (const mod of task.requiredModules) {
      const hasMod =
        entry.state.installed_modules.includes(mod) ||
        Boolean(entry.state.modules?.some((m) => m.module_id === mod || m.type_id === mod));
      if (!hasMod) return false;
    }
  }
  const uname = (entry.username ?? entry.state.player.username ?? "").toLowerCase();
  const idLower = entry.id.toLowerCase();
  if (task.allowedAccounts && task.allowedAccounts.length > 0) {
    const allowed = task.allowedAccounts.some(
      (a) => a.toLowerCase() === idLower || (uname && a.toLowerCase() === uname),
    );
    if (!allowed) return false;
  }
  if (task.excludeAccounts && task.excludeAccounts.length > 0) {
    const excluded = task.excludeAccounts.some(
      (a) => a.toLowerCase() === idLower || (uname && a.toLowerCase() === uname),
    );
    if (excluded) return false;
  }
  return true;
}

/**
 * Globally assign connected idle bots to tasks with zero conflicts and minimum
 * total travel + priority cost, querying live `prayer.state()` and `prayer.routes()`.
 */
export async function assignFleet(
  dispatcher: FleetDispatcher,
  accountsManager: PrayerAccountManager,
  params: {
    tasks: readonly FleetTaskSpec[];
    accounts?: readonly string[];
    safe?: boolean;
    dryRun?: boolean;
    leaseId?: string;
    /** When provided, atomically acquire a TTL lease on all assigned bots for this owner. */
    leaseOwner?: string;
    /** TTL in seconds for auto-acquired lease (default 120). */
    leaseTtlSec?: number;
  },
  signal?: AbortSignal,
): Promise<AssignFleetResult> {
  const snap: StateSnapshot = await accountsManager.refreshState({ signal });
  const allEntries = Object.values(snap.fleet.bots);

  // Filter candidate bots: connected, idle (never preempt), and within requested subset if provided.
  const candidates: FleetEntry[] = [];
  const requestedSet =
    params.accounts && params.accounts.length > 0
      ? new Set(params.accounts.map((a) => a.toLowerCase()))
      : null;

  for (const entry of allEntries) {
    if (!isConnectedStatus(entry.connection)) continue;
    if (dispatcher.isAccountBusy(entry.id, params.leaseId)) continue;
    if (requestedSet) {
      const uname = (entry.username ?? entry.state.player.username ?? "").toLowerCase();
      if (!requestedSet.has(entry.id.toLowerCase()) && !requestedSet.has(uname)) continue;
    }
    candidates.push(entry);
  }

  // Batch-query live routes from each candidate's current system to each unique task system.
  const routePairs: Array<{ from: string; to: string }> = [];
  const pairIndex = new Map<string, number>();

  for (const bot of candidates) {
    const fromSys = bot.state.location.system_id;
    if (!fromSys) continue;
    for (const task of params.tasks) {
      if (!task.targetSystemId || task.targetSystemId === fromSys) continue;
      const key = `${fromSys}->${task.targetSystemId}`;
      if (!pairIndex.has(key)) {
        pairIndex.set(key, routePairs.length);
        routePairs.push({ from: fromSys, to: task.targetSystemId });
      }
    }
  }

  const routeResults = await accountsManager.routes(
    routePairs,
    { safe: params.safe ?? true },
    { signal },
  );

  const tasks = [...params.tasks];
  const costMatrix: number[][] = [];
  const jumpMatrix: Array<Array<number | null>> = [];

  for (const task of tasks) {
    const costRow: number[] = [];
    const jumpRow: Array<number | null> = [];
    const prioBias = (task.priority ?? 0) * 100;

    for (const bot of candidates) {
      if (!isBotEligible(bot, task)) {
        costRow.push(INF);
        jumpRow.push(null);
        continue;
      }

      const fromSys = bot.state.location.system_id;
      if (!task.targetSystemId || !fromSys || task.targetSystemId === fromSys) {
        costRow.push(Math.max(0, prioBias));
        jumpRow.push(0);
        continue;
      }

      const idx = pairIndex.get(`${fromSys}->${task.targetSystemId}`);
      const route = idx !== undefined ? routeResults[idx] : null;
      if (!route) {
        costRow.push(INF);
        jumpRow.push(null);
        continue;
      }

      const jumps = route.totalJumps ?? Math.max(0, route.hops.length - 1);
      if (task.maxJumps !== undefined && jumps > task.maxJumps) {
        costRow.push(INF);
        jumpRow.push(null);
        continue;
      }

      const travelCost = Number.isFinite(route.cost) ? route.cost : jumps;
      costRow.push(Math.max(0, travelCost + prioBias));
      jumpRow.push(jumps);
    }

    costMatrix.push(costRow);
    jumpMatrix.push(jumpRow);
  }

  const assignedCols = solveMinCostAssignment(costMatrix);
  const assignments: FleetAssignmentEntry[] = [];
  const unassignedTasks: Array<{ taskId: string; reason: string }> = [];
  const usedBots = new Set<number>();

  for (let t = 0; t < tasks.length; t++) {
    const task = tasks[t]!;
    const c = assignedCols[t] ?? -1;
    if (c < 0 || c >= candidates.length) {
      unassignedTasks.push({
        taskId: task.taskId,
        reason:
          candidates.length === 0
            ? "No connected idle accounts available"
            : "No eligible reachable idle account available",
      });
      continue;
    }
    usedBots.add(c);
    const bot = candidates[c]!;
    assignments.push({
      taskId: task.taskId,
      accountId: bot.id,
      botId: bot.id,
      username: bot.username ?? bot.state.player.username ?? bot.id,
      cost: costMatrix[t]![c]!,
      jumps: jumpMatrix[t]![c]!,
    });
  }

  const unassignedAccounts = candidates
    .filter((_, idx) => !usedBots.has(idx))
    .map((b) => b.id);

  // Optionally acquire a TTL lease over all assigned bots (even in dryRun mode, so a caller
  // can plan + claim atomically and then drive multi-step workflows under the returned leaseId).
  let acquiredLease: LeaseRecord | undefined;
  if (params.leaseOwner && assignments.length > 0 && dispatcher.acquireInternalLease) {
    acquiredLease = dispatcher.acquireInternalLease({
      botIds: assignments.map((a) => a.botId),
      owner: params.leaseOwner,
      ttlSec: params.leaseTtlSec,
      allOrNothing: true,
    });
  }

  if (params.dryRun) {
    return {
      assignments,
      unassignedTasks,
      unassignedAccounts,
      ...(acquiredLease ? { lease: acquiredLease } : {}),
    };
  }

  const dispatchTargets = assignments.filter((a) => {
    const task = tasks.find((t) => t.taskId === a.taskId);
    return Boolean(task?.goal);
  });

  if (dispatchTargets.length === 0) {
    return {
      assignments,
      unassignedTasks,
      unassignedAccounts,
      ...(acquiredLease ? { lease: acquiredLease } : {}),
    };
  }

  const effectiveLeaseId = acquiredLease?.leaseId ?? params.leaseId;
  const execResults: Record<string, GoalResult> = {};
  await Promise.all(
    dispatchTargets.map(async (entry) => {
      const task = tasks.find((t) => t.taskId === entry.taskId)!;
      const goalSpec = task.goal!;
      try {
        execResults[entry.botId] = await dispatcher.runGoalForAccount(
          entry.botId,
          goalSpec.type,
          (goalSpec.options ?? {}) as GoalOptionsMap[typeof goalSpec.type],
          signal,
          { ...(effectiveLeaseId ? { leaseId: effectiveLeaseId } : {}) },
        );
      } catch (err) {
        execResults[entry.botId] = failed(err instanceof Error ? err.message : String(err), 0);
      }
    }),
  );

  return {
    assignments,
    unassignedTasks,
    unassignedAccounts,
    ...(acquiredLease ? { lease: acquiredLease } : {}),
    execution: fleetOperation(execResults),
  };
}
