/**
 * Single-step atomic action-batch executor for stateless Prayer (@prayer/sdk).
 *
 * Key stateless Prayer invariants enforced here:
 * - Zero `idempotencyKey`, zero disk receipts, zero holds/quarantines, zero `startScript`.
 * - Run IDs vanish on Prayer restart (404 / `run_not_found`).
 * - Uncertain writes return `progress.disposition === "reconcile"` while freeing the bot lane.
 * - On ANY uncertain outcome (`disposition: "reconcile"`, `run_not_found`, or transient drop
 *   mid-wait), this executor NEVER blindly retries the write. Instead, it waits for the bot
 *   lane to settle, fetches fresh live state, and reports `{ ok: false, uncertain: true,
 *   disposition: "reconcile" }` so the declarative goal reconciles from live cargo/storage/orders.
 */

import type { PrayerAccountManager } from "./account-manager.js";
import type {
  ActionRunResponse,
  PrayerAction,
  PrayerActionRunLike,
  StateSnapshot,
} from "./types.js";

export interface ExecuteBatchOptions {
  signal?: AbortSignal;
  pollMs?: number;
  reconcileWaitMs?: number;
  /** Optional description for logs/diagnostics. */
  description?: string;
}

export interface ExecuteBatchResult {
  ok: boolean;
  /** True when the action may have landed in-game and caller must reconcile live state. */
  uncertain: boolean;
  disposition?: ActionRunResponse["progress"] extends { disposition: infer D } ? D : string;
  /** True when the bot's Prayer lane was occupied by another run (HTTP 409 / lane_busy). */
  laneBusy?: boolean;
  /** True when aborted by caller's AbortSignal. */
  aborted?: boolean;
  runId?: string;
  response?: ActionRunResponse;
  /** Live state snapshot refreshed after the batch finished (or after reconcile wait). */
  snapshot: StateSnapshot;
  message: string;
}

export interface PrayerActionExecutorOptions {
  pollMs?: number;
  reconcileWaitMs?: number;
  reconcilePollMs?: number;
}

function isAbortError(err: unknown, signal?: AbortSignal): boolean {
  if (signal?.aborted) return true;
  if (err && typeof err === "object") {
    const name = (err as { name?: string }).name;
    if (name === "AbortError" || name === "PrayerAbortError") return true;
  }
  return false;
}

function isRunNotFoundError(err: unknown): boolean {
  if (!err || typeof err !== "object") return false;
  const rec = err as { status?: number; code?: string; name?: string; message?: string };
  if (rec.status === 404 || rec.name === "PrayerNotFoundError") return true;
  if (rec.code === "run_not_found") return true;
  return typeof rec.message === "string" && /run_not_found|404/i.test(rec.message);
}

function isLaneBusyError(err: unknown): boolean {
  if (!err || typeof err !== "object") return false;
  const rec = err as { status?: number; code?: string; name?: string; message?: string };
  if (rec.status === 409 || rec.name === "LaneBusyError" || rec.code === "lane_busy") return true;
  return typeof rec.message === "string" && /lane_busy|lane busy/i.test(rec.message);
}

function isTransientDrop(err: unknown): boolean {
  if (!err || typeof err !== "object") return false;
  const rec = err as { name?: string; retryable?: boolean; message?: string };
  if (rec.name === "PrayerConnectionError" || rec.name === "PrayerTimeoutError") return true;
  if (rec.retryable === true) return true;
  return (
    typeof rec.message === "string" &&
    /fetch failed|ECONN|socket|timed out|network|502|503|504/i.test(rec.message)
  );
}

function formatOutcomeError(response: ActionRunResponse): string {
  const outcome = response.outcome;
  if (outcome && outcome.status === "failed") {
    return outcome.message || `Action failed at index ${outcome.action_index}`;
  }
  if (outcome && (outcome.status === "cancelled" || outcome.status === "halted")) {
    return `${outcome.status}: ${outcome.reason}`;
  }
  if (response.progress?.reason) {
    return `${response.status} (${response.progress.reason})`;
  }
  return `Prayer action run ${response.runId} ended ${response.status}`;
}

function abortableSleep(ms: number, signal?: AbortSignal): Promise<void> {
  if (ms <= 0 || signal?.aborted) return Promise.resolve();
  return new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, ms);
    signal?.addEventListener(
      "abort",
      () => {
        clearTimeout(timer);
        resolve();
      },
      { once: true },
    );
  });
}

export class PrayerActionExecutor {
  private readonly defaultPollMs: number;
  private readonly defaultReconcileWaitMs: number;
  private readonly reconcilePollMs: number;
  private readonly activeRuns = new Map<string, PrayerActionRunLike>();

  private readonly accounts: PrayerAccountManager;

  constructor(
    accounts: PrayerAccountManager,
    options: PrayerActionExecutorOptions = {},
  ) {
    this.accounts = accounts;
    this.defaultPollMs = options.pollMs ?? 250;
    this.defaultReconcileWaitMs = options.reconcileWaitMs ?? 5_000;
    this.reconcilePollMs = options.reconcilePollMs ?? 200;
  }

  /** Cancel and halt any active Prayer run tracked by this executor for a bot. */
  async haltBot(botId: string, reason = "aborted by setpoint"): Promise<void> {
    const run = this.activeRuns.get(botId);
    this.activeRuns.delete(botId);
    if (run) {
      await run.cancel(reason).catch(() => undefined);
    }
    try {
      const bot = await this.accounts.getBotHandle(botId);
      await bot.halt(reason);
    } catch {
      // Best-effort halt; Prayer may already be idle or restarting.
    }
  }

  /** Wait until the bot's Prayer normal queue is idle (bounded), then refresh live state. */
  async waitLaneIdleAndRefresh(
    botId: string,
    opts?: { signal?: AbortSignal; timeoutMs?: number },
  ): Promise<StateSnapshot> {
    const deadline = Date.now() + (opts?.timeoutMs ?? this.defaultReconcileWaitMs);
    while (!opts?.signal?.aborted && Date.now() < deadline) {
      const idle = await this.accounts.isLaneIdle(botId, { signal: opts?.signal }).catch(() => true);
      if (idle) break;
      await abortableSleep(this.reconcilePollMs, opts?.signal);
    }
    return this.accounts.refreshState({ signal: opts?.signal });
  }

  /**
   * Execute one atomic action batch via stateless Prayer (`bot.startActions` + `handle.wait`).
   * Never passes `idempotencyKey`. Never blindly retries uncertain writes.
   */
  async execute(
    botId: string,
    actionBatch: readonly PrayerAction[],
    options: ExecuteBatchOptions = {},
  ): Promise<ExecuteBatchResult> {
    const signal = options.signal;
    if (signal?.aborted) {
      const snapshot = await this.accounts.getSnapshot().catch(() => this.emptySnapshot());
      return {
        ok: false,
        uncertain: false,
        aborted: true,
        snapshot,
        message: "Aborted before dispatching actions",
      };
    }

    if (actionBatch.length === 0) {
      const snapshot = await this.accounts.getSnapshot({ signal });
      return { ok: true, uncertain: false, snapshot, message: "No actions to execute" };
    }

    const bot = await this.accounts.getBotHandle(botId, { signal });
    let handle: PrayerActionRunLike;
    try {
      handle = await bot.startActions(actionBatch, { signal });
    } catch (err) {
      if (isAbortError(err, signal)) {
        const snapshot = await this.accounts.getSnapshot().catch(() => this.emptySnapshot());
        return {
          ok: false,
          uncertain: false,
          aborted: true,
          snapshot,
          message: "Aborted while starting action batch",
        };
      }
      if (isLaneBusyError(err)) {
        const snapshot = await this.accounts.refreshState({ signal }).catch(() => this.emptySnapshot());
        return {
          ok: false,
          uncertain: false,
          laneBusy: true,
          snapshot,
          message: err instanceof Error ? err.message : `Bot ${botId} lane is busy`,
        };
      }
      if (isTransientDrop(err)) {
        // The HTTP POST may have reached Prayer before the connection dropped.
        const snapshot = await this.waitLaneIdleAndRefresh(botId, {
          signal,
          timeoutMs: options.reconcileWaitMs,
        }).catch(() => this.emptySnapshot());
        return {
          ok: false,
          uncertain: true,
          disposition: "reconcile",
          snapshot,
          message: `Uncertain dispatch (reconcile required): ${err instanceof Error ? err.message : String(err)}`,
        };
      }
      const snapshot = await this.accounts.refreshState({ signal }).catch(() => this.emptySnapshot());
      return {
        ok: false,
        uncertain: false,
        snapshot,
        message: err instanceof Error ? err.message : String(err),
      };
    }

    this.activeRuns.set(botId, handle);
    try {
      let response: ActionRunResponse;
      try {
        response = await handle.wait({
          signal,
          pollMs: options.pollMs ?? this.defaultPollMs,
        });
      } catch (err) {
        if (isAbortError(err, signal)) {
          await handle.cancel("aborted by setpoint").catch(() => undefined);
          const snapshot = await this.accounts.getSnapshot().catch(() => this.emptySnapshot());
          return {
            ok: false,
            uncertain: false,
            aborted: true,
            runId: handle.id,
            snapshot,
            message: "Action batch aborted",
          };
        }
        if (isRunNotFoundError(err) || isTransientDrop(err)) {
          // Prayer restarted mid-flight (run IDs vanish with 404) or connection dropped.
          // Never blindly retry: wait for lane idle and return fresh state for reconciliation.
          const snapshot = await this.waitLaneIdleAndRefresh(botId, {
            signal,
            timeoutMs: options.reconcileWaitMs,
          }).catch(() => this.emptySnapshot());
          return {
            ok: false,
            uncertain: true,
            disposition: "reconcile",
            runId: handle.id,
            snapshot,
            message: isRunNotFoundError(err)
              ? `Prayer run ${handle.id} vanished (404 / restart); reconcile from live state`
              : `Connection interrupted waiting on run ${handle.id}; reconcile from live state`,
          };
        }
        const snapshot = await this.accounts.refreshState({ signal }).catch(() => this.emptySnapshot());
        return {
          ok: false,
          uncertain: false,
          runId: handle.id,
          snapshot,
          message: err instanceof Error ? err.message : String(err),
        };
      }

      if (response.runId !== handle.id || response.botId !== botId) {
        const snapshot = await this.waitLaneIdleAndRefresh(botId, {
          signal,
          timeoutMs: options.reconcileWaitMs,
        });
        return {
          ok: false,
          uncertain: true,
          disposition: "reconcile",
          runId: handle.id,
          response,
          snapshot,
          message: `Action run identity mismatch (expected ${botId}/${handle.id}, got ${response.botId}/${response.runId})`,
        };
      }

      if (response.progress?.disposition === "reconcile") {
        // Uncertain write reported by stateless Prayer while freeing the lane immediately.
        const snapshot = await this.waitLaneIdleAndRefresh(botId, {
          signal,
          timeoutMs: options.reconcileWaitMs,
        });
        return {
          ok: false,
          uncertain: true,
          disposition: "reconcile",
          runId: handle.id,
          response,
          snapshot,
          message: `Reconcile required for run ${handle.id}: ${formatOutcomeError(response)}`,
        };
      }

      const snapshot = await this.accounts.refreshState({ signal });
      if (response.status === "succeeded") {
        return {
          ok: true,
          uncertain: false,
          disposition: response.progress?.disposition,
          runId: handle.id,
          response,
          snapshot,
          message: options.description ?? `Completed ${actionBatch.length} action(s)`,
        };
      }

      return {
        ok: false,
        uncertain: false,
        disposition: response.progress?.disposition,
        runId: handle.id,
        response,
        snapshot,
        message: formatOutcomeError(response),
      };
    } finally {
      if (this.activeRuns.get(botId) === handle) {
        this.activeRuns.delete(botId);
      }
    }
  }

  private emptySnapshot(): StateSnapshot {
    return {
      fleet: { bots: {} },
      world: {
        map: null,
        stationMarkets: {},
        storageByPlayer: {},
        factionStorageByFactionPoi: {},
        facilitiesByPoi: {},
        factionBySession: {},
      },
    };
  }
}
