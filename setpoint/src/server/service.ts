/**
 * Core SetpointService orchestrating stateless Prayer bots.
 *
 * Enforces single-writer per-bot ownership with ZERO silent preemption:
 * - If a bot is running a sync goal, async job, continuous loop, or held by
 *   another caller's TTL lease, concurrent requests receive AccountBusyError
 *   (HTTP 409) instead of stomping its lane.
 * - Callers holding a `leaseId` can execute sequential goals/jobs on their
 *   leased bots without losing ownership between steps.
 * - Explicit `forceRelease(account)` is the only way to cancel & halt an active bot.
 */

import { makeGoalContext } from "../dispatcher/goal-context.js";
import { createGoal, createGoalFromRaw } from "../dispatcher/goal-registry.js";
import {
  type AssignFleetResult,
  assignFleet,
  batchGoal,
  type FleetDispatcher,
  type FleetHandoffParams,
  type FleetHandoffResult,
  fleetHandoff,
  fleetMove,
  type FleetPlanItem,
  fleetPlan,
  type FleetTaskSpec,
} from "../fleet/fleet-ops.js";
import { isConnectedStatus, PrayerAccountManager } from "../prayer/account-manager.js";
import { PrayerActionExecutor, type PrayerActionExecutorOptions } from "../prayer/executor.js";
import type { PrayerClientLike, StateSnapshot } from "../prayer/types.js";
import {
  GOAL_TYPES,
  type GoalOptionsMap,
  type GoalType,
  GoalValidationError,
} from "../protocol/goals.js";
import {
  isLoopType,
  LOOP_TYPES,
  type LoopOptionsMap,
  type LoopType,
  validateLoopOptions,
} from "../protocol/loops.js";
import type {
  FleetOperationResult,
  GoalResult,
  JobRecord,
  JobStatus,
  LoopStatus,
  ProgressRef,
} from "../protocol/results.js";
import { type RouteHop, validateRoutesMap } from "../protocol/routes.js";
import { forceReleaseAccount, type ForceReleaseResult } from "./account-release.js";
import { SetpointEventBus } from "./event-bus.js";
import { JobManager, type WaitJobResult } from "./job-manager.js";
import {
  AccountBusyError,
  type AccountLeaseSummary,
  type AcquireLeaseResult,
  LeaseManager,
  type LeaseRecord,
} from "./lease-manager.js";
import { LoopManager } from "./loop-manager.js";

export { AccountBusyError };

export interface SetpointAccountSummary {
  botId: string;
  username: string;
  connection: string;
  connected: boolean;
  systemId: string | null;
  poiId: string | null;
  dockedAt: string | null;
  credits: number;
  fuel: number;
  maxFuel: number;
  hull: number;
  maxHull: number;
  cargoUsed: number;
  cargoCapacity: number;
  busy: boolean;
  busyReason: string | null;
  activeJobId: string | null;
  activeLoop: LoopStatus | null;
  lease: AccountLeaseSummary | null;
}

export interface SetpointAccountDetail extends SetpointAccountSummary {
  cargo: Record<string, number>;
  installedModules: string[];
  personalStorage: Record<string, number>;
  factionStorage: Record<string, number>;
  factionTreasury: number | null;
  ownBuyOrders: unknown[];
  ownSellOrders: unknown[];
}

export interface AccountListFilter {
  idle?: boolean;
  connected?: boolean;
  docked?: boolean;
  systemId?: string;
  leaseOwner?: string;
}

export interface SetpointStatusSnapshot {
  ok: true;
  service: "prayer-setpoint";
  uptimeSec: number;
  accounts: SetpointAccountSummary[];
  activeLoops: Record<string, LoopStatus>;
  runningJobs: JobRecord[];
  activeLeases: LeaseRecord[];
}

export interface SetpointSchemaDoc {
  service: "prayer-setpoint";
  protocolVersion: "1.1";
  goalTypes: readonly GoalType[];
  loopTypes: readonly LoopType[];
  endpoints: readonly string[];
}

export interface SetpointServiceOptions {
  prayer: PrayerClientLike;
  configDir?: string;
  executor?: PrayerActionExecutorOptions;
  maxRetainedJobs?: number;
}

export class SetpointService implements FleetDispatcher {
  readonly accounts: PrayerAccountManager;
  readonly executor: PrayerActionExecutor;
  readonly jobs: JobManager;
  readonly loops: LoopManager;
  readonly leases: LeaseManager;
  readonly events: SetpointEventBus;

  private readonly startedAt = Date.now();
  private readonly syncControllers = new Map<string, AbortController>();
  private readonly syncProgress = new Map<string, ProgressRef>();

  constructor(options: SetpointServiceOptions) {
    this.accounts = new PrayerAccountManager(options.prayer);
    this.executor = new PrayerActionExecutor(this.accounts, options.executor);
    this.events = new SetpointEventBus();
    this.jobs = new JobManager({
      maxRetainedJobs: options.maxRetainedJobs,
      onEvent: (kind, record, botId) => {
        this.events.emit({
          type: `job.${kind}`,
          accountId: record.accountId,
          botId,
          jobId: record.jobId,
          data: {
            goalType: record.goalType,
            status: record.status,
            ...(record.outcome ? { outcome: record.outcome } : {}),
            ...(record.error ? { error: record.error } : {}),
          },
        });
      },
    });
    this.loops = new LoopManager(this.accounts, this.executor, {
      ...(options.configDir ? { configDir: options.configDir } : {}),
    });
    this.leases = new LeaseManager({
      onAcquire: (lease) => {
        this.events.emit({
          type: "lease.acquired",
          leaseId: lease.leaseId,
          data: { owner: lease.owner, accounts: lease.accounts, expiresAt: lease.expiresAt },
        });
      },
      onRenew: (lease) => {
        this.events.emit({
          type: "lease.renewed",
          leaseId: lease.leaseId,
          data: { owner: lease.owner, accounts: lease.accounts, expiresAt: lease.expiresAt },
        });
      },
      onRelease: (lease) => {
        this.events.emit({
          type: "lease.released",
          leaseId: lease.leaseId,
          data: { owner: lease.owner, accounts: lease.accounts },
        });
      },
      onExpire: (lease) => {
        this.events.emit({
          type: "lease.expired",
          leaseId: lease.leaseId,
          data: { owner: lease.owner, accounts: lease.accounts },
        });
      },
    });
  }

  get uptimeSec(): number {
    return Math.floor((Date.now() - this.startedAt) / 1000);
  }

  getSchema(): SetpointSchemaDoc {
    return {
      service: "prayer-setpoint",
      protocolVersion: "1.1",
      goalTypes: GOAL_TYPES,
      loopTypes: LOOP_TYPES,
      endpoints: [
        "GET /health",
        "GET /api/schema",
        "GET /api/status",
        "GET /api/events",
        "GET /api/accounts",
        "GET /api/accounts/:account",
        "POST /api/accounts/:account/release",
        "GET /api/leases",
        "POST /api/leases",
        "GET /api/leases/:leaseId",
        "POST /api/leases/:leaseId/renew",
        "DELETE /api/leases/:leaseId",
        "POST /api/goals",
        "POST /api/jobs",
        "GET /api/jobs",
        "GET /api/jobs/:jobId",
        "GET /api/jobs/:jobId/wait",
        "DELETE /api/jobs/:jobId",
        "GET /api/loops",
        "GET /api/loops/:account",
        "POST /api/loops",
        "PATCH /api/loops/:account",
        "DELETE /api/loops/:account",
        "POST /api/fleet/batch-goal",
        "POST /api/fleet/plan",
        "POST /api/fleet/move",
        "POST /api/fleet/handoff",
        "POST /api/fleet/assign",
      ],
    };
  }

  private getActiveWorkReason(botId: string): string | null {
    if (this.syncControllers.has(botId)) return "executing synchronous goal";
    const jobId = this.jobs.getActiveJobIdForBot(botId);
    if (jobId) return `running job ${jobId}`;
    const loop = this.loops.getStatus(botId);
    if (loop?.running) return `running ${loop.type} loop`;
    return null;
  }

  private getBusyReason(botId: string, leaseId?: string): string | null {
    const work = this.getActiveWorkReason(botId);
    if (work) return work;
    return this.leases.getLeaseConflict(botId, leaseId);
  }

  isAccountBusy(botId: string, leaseId?: string): boolean {
    return this.getBusyReason(botId, leaseId) !== null;
  }

  private assertCanDispatch(botId: string, leaseId?: string): void {
    this.leases.assertLeaseAllows(botId, leaseId);
    const work = this.getActiveWorkReason(botId);
    if (work) throw new AccountBusyError(botId, work);
  }

  acquireInternalLease(params: {
    botIds: readonly string[];
    owner: string;
    ttlSec?: number;
    allOrNothing?: boolean;
  }): LeaseRecord {
    const res = this.leases.acquire({
      botIds: params.botIds,
      owner: params.owner,
      ttlSec: params.ttlSec,
      allOrNothing: params.allOrNothing ?? true,
      getActiveWorkReason: (botId) => this.getActiveWorkReason(botId),
    });
    return res.lease;
  }

  releaseInternalLease(leaseId: string): void {
    this.leases.release(leaseId);
  }

  async acquireLease(params: {
    accounts: readonly string[];
    owner: string;
    ttlSec?: number;
    allOrNothing?: boolean;
    metadata?: Record<string, unknown>;
  }): Promise<AcquireLeaseResult> {
    if (!Array.isArray(params.accounts) || params.accounts.length === 0) {
      throw new GoalValidationError("'accounts' must be a non-empty array of account selectors");
    }
    const resolved = await Promise.all(
      params.accounts.map((a) => this.accounts.resolveBot(a)),
    );
    return this.leases.acquire({
      botIds: resolved.map((r) => r.botId),
      owner: params.owner,
      ttlSec: params.ttlSec,
      allOrNothing: params.allOrNothing ?? true,
      metadata: params.metadata,
      getActiveWorkReason: (botId) => this.getActiveWorkReason(botId),
    });
  }

  getLease(leaseId: string): LeaseRecord | undefined {
    return this.leases.get(leaseId);
  }

  listLeases(filter?: { owner?: string }): LeaseRecord[] {
    return this.leases.list(filter);
  }

  renewLease(leaseId: string, ttlSec?: number): LeaseRecord | undefined {
    return this.leases.renew(leaseId, ttlSec);
  }

  releaseLease(leaseId: string): LeaseRecord | undefined {
    return this.leases.release(leaseId);
  }

  async listAccounts(filter?: AccountListFilter): Promise<SetpointAccountSummary[]> {
    const snap = await this.accounts.refreshState();
    const roster = await this.accounts.listBots().catch(() => []);
    const seen = new Set<string>();
    const out: SetpointAccountSummary[] = [];

    for (const [botId, entry] of Object.entries(snap.fleet.bots)) {
      seen.add(botId);
      out.push(this.projectSummary(botId, entry));
    }
    for (const b of roster) {
      if (seen.has(b.botId)) continue;
      const busyReason = this.getBusyReason(b.botId);
      const loop = this.loops.getStatus(b.botId) ?? null;
      const lease = this.leases.getSummaryForBot(b.botId);
      out.push({
        botId: b.botId,
        username: b.name ?? b.botId,
        connection: b.connection,
        connected: isConnectedStatus(b.connection),
        systemId: null,
        poiId: null,
        dockedAt: null,
        credits: 0,
        fuel: 0,
        maxFuel: 0,
        hull: 0,
        maxHull: 0,
        cargoUsed: 0,
        cargoCapacity: 0,
        busy: busyReason !== null,
        busyReason,
        activeJobId: this.jobs.getActiveJobIdForBot(b.botId) ?? null,
        activeLoop: loop,
        lease,
      });
    }

    const filtered = out.filter((acct) => {
      if (filter?.idle === true && acct.busy) return false;
      if (filter?.idle === false && !acct.busy) return false;
      if (filter?.connected === true && !acct.connected) return false;
      if (filter?.connected === false && acct.connected) return false;
      if (filter?.docked === true && !acct.dockedAt) return false;
      if (filter?.docked === false && acct.dockedAt) return false;
      if (filter?.systemId && acct.systemId !== filter.systemId) return false;
      if (filter?.leaseOwner && acct.lease?.owner !== filter.leaseOwner) return false;
      return true;
    });

    return filtered.sort((a, b) => a.username.localeCompare(b.username));
  }

  async getAccountDetail(accountSelector: string): Promise<SetpointAccountDetail> {
    const resolved = await this.accounts.resolveBot(accountSelector, { force: true });
    const snap = await this.accounts.getSnapshot({ force: false });
    const entry = resolved.entry ?? snap.fleet.bots[resolved.botId];
    if (!entry) {
      const busyReason = this.getBusyReason(resolved.botId);
      return {
        botId: resolved.botId,
        username: resolved.username,
        connection: resolved.connection,
        connected: resolved.connected,
        systemId: null,
        poiId: null,
        dockedAt: null,
        credits: 0,
        fuel: 0,
        maxFuel: 0,
        hull: 0,
        maxHull: 0,
        cargoUsed: 0,
        cargoCapacity: 0,
        busy: busyReason !== null,
        busyReason,
        activeJobId: this.jobs.getActiveJobIdForBot(resolved.botId) ?? null,
        activeLoop: this.loops.getStatus(resolved.botId) ?? null,
        lease: this.leases.getSummaryForBot(resolved.botId),
        cargo: {},
        installedModules: [],
        personalStorage: {},
        factionStorage: {},
        factionTreasury: null,
        ownBuyOrders: [],
        ownSellOrders: [],
      };
    }

    const summary = this.projectSummary(resolved.botId, entry);
    const loc = entry.state.location.docked_at ?? entry.state.location.poi_id ?? "";
    return {
      ...summary,
      cargo: { ...entry.state.cargo },
      installedModules: [...entry.state.installed_modules],
      personalStorage: this.accounts.getPersonalStorage(snap, resolved.botId, loc),
      factionStorage: this.accounts.getFactionStorage(snap, resolved.botId, loc),
      factionTreasury: this.accounts.getFactionTreasury(snap, resolved.botId),
      ownBuyOrders: entry.state.own_buy_orders ?? [],
      ownSellOrders: entry.state.own_sell_orders ?? [],
    };
  }

  async getStatus(): Promise<SetpointStatusSnapshot> {
    const accounts = await this.listAccounts();
    return {
      ok: true,
      service: "prayer-setpoint",
      uptimeSec: this.uptimeSec,
      accounts,
      activeLoops: this.loops.list(),
      runningJobs: this.jobs.list({ status: "running" }),
      activeLeases: this.leases.list(),
    };
  }

  async runGoal<T extends GoalType>(params: {
    account: string;
    type: T;
    options?: GoalOptionsMap[T];
    routes?: Record<string, RouteHop[]>;
    leaseId?: string;
    signal?: AbortSignal;
  }): Promise<GoalResult> {
    const resolved = await this.accounts.resolveBot(params.account, { signal: params.signal });
    this.assertCanDispatch(resolved.botId, params.leaseId);

    const validatedRoutes = params.routes ? validateRoutesMap(params.routes) : undefined;
    const { goal } = createGoalFromRaw(params.type, params.options ?? {});

    const controller = new AbortController();
    const onExternalAbort = () => controller.abort();
    params.signal?.addEventListener("abort", onExternalAbort, { once: true });

    const progress: ProgressRef = { completedSteps: [], remainingSteps: [] };
    this.syncControllers.set(resolved.botId, controller);
    this.syncProgress.set(resolved.botId, progress);

    try {
      const ctx = makeGoalContext({
        accountId: params.account,
        botId: resolved.botId,
        username: resolved.username,
        accounts: this.accounts,
        executor: this.executor,
        signal: controller.signal,
        progress,
        ...(validatedRoutes ? { routes: validatedRoutes } : {}),
      });
      return await goal.execute(ctx);
    } finally {
      params.signal?.removeEventListener("abort", onExternalAbort);
      this.syncControllers.delete(resolved.botId);
      this.syncProgress.delete(resolved.botId);
    }
  }

  /** FleetDispatcher implementation (used by batchGoal/fleetPlan/fleetMove/fleetHandoff/assignFleet). */
  async runGoalForAccount<T extends GoalType>(
    accountId: string,
    type: T,
    options: GoalOptionsMap[T],
    signal?: AbortSignal,
    extra?: { routes?: Record<string, RouteHop[]>; leaseId?: string },
  ): Promise<GoalResult> {
    return this.runGoal({
      account: accountId,
      type,
      options,
      signal,
      ...(extra?.routes ? { routes: extra.routes } : {}),
      ...(extra?.leaseId ? { leaseId: extra.leaseId } : {}),
    });
  }

  async submitJob(params: {
    account: string;
    type: string;
    options?: unknown;
    routes?: Record<string, RouteHop[]>;
    leaseId?: string;
  }): Promise<JobRecord> {
    const resolved = await this.accounts.resolveBot(params.account);
    this.assertCanDispatch(resolved.botId, params.leaseId);

    const validatedRoutes = params.routes ? validateRoutesMap(params.routes) : undefined;
    const { type, options, goal } = createGoalFromRaw(params.type, params.options ?? {});

    return this.jobs.submit({
      botId: resolved.botId,
      accountId: params.account,
      goalType: type,
      goalOptions: options,
      run: async (signal) => {
        const ctx = makeGoalContext({
          accountId: params.account,
          botId: resolved.botId,
          username: resolved.username,
          accounts: this.accounts,
          executor: this.executor,
          signal,
          ...(validatedRoutes ? { routes: validatedRoutes } : {}),
        });
        return goal.execute(ctx);
      },
    });
  }

  getJob(jobId: string): JobRecord | undefined {
    return this.jobs.get(jobId);
  }

  waitForJob(
    jobId: string,
    timeoutMs = 30_000,
    signal?: AbortSignal,
  ): Promise<WaitJobResult | undefined> {
    return this.jobs.waitWithTimeout(jobId, timeoutMs, signal);
  }

  listJobs(filter?: { accountId?: string; status?: JobStatus }): JobRecord[] {
    return this.jobs.list(filter);
  }

  async cancelJob(jobId: string): Promise<boolean> {
    const rec = this.jobs.get(jobId);
    if (!rec) return false;
    const cancelled = this.jobs.cancel(jobId);
    if (cancelled) {
      const resolved = await this.accounts.resolveBot(rec.accountId).catch(() => null);
      if (resolved) {
        await this.executor.haltBot(resolved.botId, `job ${jobId} cancelled`).catch(() => undefined);
      }
    }
    return cancelled;
  }

  async startLoop<T extends LoopType>(params: {
    account: string;
    type: T;
    options: LoopOptionsMap[T];
    leaseId?: string;
  }): Promise<LoopStatus> {
    if (!isLoopType(params.type)) {
      throw new GoalValidationError(`Unknown loop type: '${String(params.type)}'`);
    }
    const validated = validateLoopOptions(params.type, params.options);
    const resolved = await this.accounts.resolveBot(params.account);
    this.assertCanDispatch(resolved.botId, params.leaseId);

    const status = await this.loops.start({
      botId: resolved.botId,
      accountId: params.account,
      username: resolved.username,
      type: params.type,
      options: validated,
    });
    this.events.emit({
      type: "loop.started",
      accountId: params.account,
      botId: resolved.botId,
      data: { loopType: params.type },
    });
    return status;
  }

  async patchLoop(accountSelector: string, patch: unknown): Promise<LoopStatus> {
    const resolved = await this.accounts.resolveBot(accountSelector);
    const status = await this.loops.patch(resolved.botId, patch);
    this.events.emit({
      type: "loop.patched",
      accountId: accountSelector,
      botId: resolved.botId,
      data: { loopType: status.type },
    });
    return status;
  }

  async stopLoop(accountSelector: string): Promise<LoopStatus | undefined> {
    const resolved = await this.accounts.resolveBot(accountSelector);
    const status = await this.loops.stop(resolved.botId);
    if (status) {
      this.events.emit({
        type: "loop.stopped",
        accountId: accountSelector,
        botId: resolved.botId,
        data: { loopType: status.type },
      });
    }
    return status;
  }

  async getLoop(accountSelector: string): Promise<LoopStatus | undefined> {
    const resolved = await this.accounts.resolveBot(accountSelector);
    return this.loops.getStatus(resolved.botId);
  }

  listLoops(): Record<string, LoopStatus> {
    return this.loops.list();
  }

  async forceRelease(accountSelector: string, reason?: string): Promise<ForceReleaseResult> {
    const resolved = await this.accounts.resolveBot(accountSelector);
    const res = await forceReleaseAccount({
      botId: resolved.botId,
      syncControllers: this.syncControllers,
      jobs: this.jobs,
      loops: this.loops,
      leases: this.leases,
      executor: this.executor,
      reason,
    });
    this.events.emit({
      type: "account.released",
      accountId: accountSelector,
      botId: resolved.botId,
      data: { ...res, ...(reason ? { reason } : {}) },
    });
    return res;
  }

  async batchGoal<T extends GoalType>(params: {
    accounts: readonly string[];
    type: T;
    options?: GoalOptionsMap[T];
    leaseId?: string;
    allOrNothing?: boolean;
    signal?: AbortSignal;
  }): Promise<FleetOperationResult> {
    const { type, options } = createGoalFromRaw(params.type, params.options ?? {});
    return batchGoal(
      this,
      this.accounts,
      params.accounts,
      type,
      options as GoalOptionsMap[typeof type],
      params.signal,
      {
        ...(params.leaseId ? { leaseId: params.leaseId } : {}),
        ...(params.allOrNothing !== undefined ? { allOrNothing: params.allOrNothing } : {}),
      },
    );
  }

  async fleetPlan(params: {
    items: readonly FleetPlanItem[];
    allOrNothing?: boolean;
    leaseId?: string;
    signal?: AbortSignal;
  }): Promise<FleetOperationResult> {
    return fleetPlan(
      this,
      this.accounts,
      {
        items: params.items,
        ...(params.allOrNothing !== undefined ? { allOrNothing: params.allOrNothing } : {}),
        ...(params.leaseId ? { leaseId: params.leaseId } : {}),
      },
      params.signal,
    );
  }

  async fleetMove(params: {
    accounts: readonly string[];
    systemId: string;
    poiId?: string;
    baseId?: string;
    refuel?: boolean;
    repair?: boolean;
    safe?: boolean;
    allOrNothing?: boolean;
    leaseId?: string;
    signal?: AbortSignal;
  }): Promise<FleetOperationResult> {
    return fleetMove(this, this.accounts, params, params.signal);
  }

  async fleetHandoff(
    params: FleetHandoffParams & { signal?: AbortSignal },
  ): Promise<FleetHandoffResult> {
    return fleetHandoff(this, this.accounts, params, params.signal);
  }

  async assignFleet(params: {
    tasks: readonly FleetTaskSpec[];
    accounts?: readonly string[];
    safe?: boolean;
    dryRun?: boolean;
    leaseId?: string;
    leaseOwner?: string;
    leaseTtlSec?: number;
    signal?: AbortSignal;
  }): Promise<AssignFleetResult> {
    return assignFleet(this, this.accounts, params, params.signal);
  }

  async shutdown(): Promise<void> {
    for (const ctrl of this.syncControllers.values()) {
      ctrl.abort();
    }
    this.jobs.cancelAll();
    this.leases.clearAll();
    this.events.clear();
    await this.loops.stopAll();
  }

  private projectSummary(
    botId: string,
    entry: StateSnapshot["fleet"]["bots"][string],
  ): SetpointAccountSummary {
    const busyReason = this.getBusyReason(botId);
    const conn = entry.connection;
    return {
      botId,
      username: entry.username ?? entry.state.player.username ?? botId,
      connection: conn,
      connected: isConnectedStatus(conn),
      systemId: entry.state.location.system_id ?? null,
      poiId: entry.state.location.poi_id ?? null,
      dockedAt: entry.state.location.docked_at ?? null,
      credits: entry.state.player.credits ?? 0,
      fuel: entry.state.fuel ?? entry.state.ship.fuel ?? 0,
      maxFuel: entry.state.max_fuel ?? entry.state.ship.max_fuel ?? 0,
      hull: entry.state.ship.hull ?? 0,
      maxHull: entry.state.ship.max_hull ?? 0,
      cargoUsed: entry.state.cargo_used,
      cargoCapacity: entry.state.cargo_capacity,
      busy: busyReason !== null,
      busyReason,
      activeJobId: this.jobs.getActiveJobIdForBot(botId) ?? null,
      activeLoop: this.loops.getStatus(botId) ?? null,
      lease: this.leases.getSummaryForBot(botId),
    };
  }
}

export { createGoal };
