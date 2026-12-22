/**
 * Per-bot declarative loop lifecycle manager with live option patching and
 * optional lightweight JSON-file persistence (zero SQLite dependency).
 */

import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { makeGoalContext } from "../dispatcher/goal-context.js";
import { buildLoopGoals } from "../dispatcher/loops/index.js";
import { runLoop } from "../dispatcher/loops.js";
import type { PrayerAccountManager } from "../prayer/account-manager.js";
import type { PrayerActionExecutor } from "../prayer/executor.js";
import {
  type LoopOptionsMap,
  type LoopType,
  validateLoopOptions,
  validateLoopPatch,
} from "../protocol/loops.js";
import type { LoopStatus } from "../protocol/results.js";

interface PersistedLoopConfig {
  accountId: string;
  botId: string;
  type: LoopType;
  options: Record<string, unknown>;
}

interface ActiveLoopEntry {
  botId: string;
  accountId: string;
  type: LoopType;
  options: LoopOptionsMap[LoopType];
  status: LoopStatus;
  controller: AbortController;
  promise: Promise<void>;
}

export class LoopManager {
  private readonly loops = new Map<string, ActiveLoopEntry>();
  private readonly configPath: string | null;

  private readonly accounts: PrayerAccountManager;
  private readonly executor: PrayerActionExecutor;

  constructor(
    accounts: PrayerAccountManager,
    executor: PrayerActionExecutor,
    options: { configDir?: string } = {},
  ) {
    this.accounts = accounts;
    this.executor = executor;
    if (options.configDir) {
      mkdirSync(options.configDir, { recursive: true });
      this.configPath = join(options.configDir, "loops.json");
    } else {
      this.configPath = null;
    }
  }

  isBotRunningLoop(botId: string): boolean {
    const entry = this.loops.get(botId);
    return Boolean(entry?.status.running);
  }

  getStatus(botId: string): LoopStatus | undefined {
    const entry = this.loops.get(botId);
    return entry ? { ...entry.status } : undefined;
  }

  list(): Record<string, LoopStatus> {
    const out: Record<string, LoopStatus> = {};
    for (const [botId, entry] of this.loops.entries()) {
      out[botId] = { ...entry.status };
    }
    return out;
  }

  async start<T extends LoopType>(params: {
    botId: string;
    accountId: string;
    username: string;
    type: T;
    options: LoopOptionsMap[T];
  }): Promise<LoopStatus> {
    const validated = validateLoopOptions(params.type, params.options);
    const controller = new AbortController();
    const status: LoopStatus = {
      type: params.type,
      startedAt: new Date().toISOString(),
      running: true,
      consecutiveFailures: 0,
      options: validated as unknown as Record<string, unknown>,
    };

    const entry: ActiveLoopEntry = {
      botId: params.botId,
      accountId: params.accountId,
      type: params.type,
      options: validated,
      status,
      controller,
      promise: Promise.resolve(),
    };

    const ctx = makeGoalContext({
      accountId: params.accountId,
      botId: params.botId,
      username: params.username,
      accounts: this.accounts,
      executor: this.executor,
      signal: controller.signal,
      ...(validated.routes ? { routes: validated.routes } : {}),
    });

    entry.promise = (async () => {
      try {
        const result = await runLoop({
          name: `${params.type}-loop(${params.username})`,
          getOptions: () => entry.options,
          makeIterationGoals: (iter, opts) => buildLoopGoals(entry.type, iter, opts, ctx),
          ctx,
          callbacks: {
            onStep: (stepName) => {
              entry.status.lastStep = stepName;
              entry.status.lastStepAt = new Date().toISOString();
            },
            onIterationComplete: (iter) => {
              if (iter.result.success) {
                entry.status.consecutiveFailures = 0;
              }
            },
            onFailure: (count, message) => {
              entry.status.consecutiveFailures = count;
              entry.status.lastFailure = message;
              entry.status.lastFailureAt = new Date().toISOString();
            },
          },
        });
        entry.status.result = result;
      } catch (err) {
        entry.status.lastFailure = err instanceof Error ? err.message : String(err);
        entry.status.lastFailureAt = new Date().toISOString();
      } finally {
        entry.status.running = false;
        this.persist();
      }
    })();

    this.loops.set(params.botId, entry);
    this.persist();
    return { ...status };
  }

  patch(botId: string, patchRaw: unknown): LoopStatus {
    const entry = this.loops.get(botId);
    if (!entry || !entry.status.running) {
      throw new Error(`No running loop for account '${botId}'`);
    }
    const merged = validateLoopPatch(entry.type, entry.options, patchRaw);
    entry.options = merged;
    entry.status.options = merged as unknown as Record<string, unknown>;
    this.persist();
    return { ...entry.status };
  }

  async stop(botId: string): Promise<LoopStatus | undefined> {
    const entry = this.loops.get(botId);
    if (!entry) return undefined;
    entry.controller.abort();
    await this.executor.haltBot(botId, "loop stopped").catch(() => undefined);
    await entry.promise.catch(() => undefined);
    this.persist();
    return { ...entry.status };
  }

  async stopAll(): Promise<void> {
    await Promise.all([...this.loops.keys()].map((id) => this.stop(id)));
  }

  /** Restore loops saved in `configDir/loops.json` (best-effort on daemon startup). */
  async restorePersisted(): Promise<string[]> {
    if (!this.configPath || !existsSync(this.configPath)) return [];
    let configs: PersistedLoopConfig[] = [];
    try {
      const raw = JSON.parse(readFileSync(this.configPath, "utf8")) as unknown;
      if (Array.isArray(raw)) configs = raw as PersistedLoopConfig[];
    } catch {
      return [];
    }

    const restored: string[] = [];
    for (const cfg of configs) {
      try {
        const resolved = await this.accounts.resolveBot(cfg.botId || cfg.accountId);
        await this.start({
          botId: resolved.botId,
          accountId: cfg.accountId,
          username: resolved.username,
          type: cfg.type,
          options: validateLoopOptions(cfg.type, cfg.options),
        });
        restored.push(resolved.botId);
      } catch {
        // Ignore accounts not currently in Prayer roster.
      }
    }
    return restored;
  }

  private persist(): void {
    if (!this.configPath) return;
    const running: PersistedLoopConfig[] = [];
    for (const entry of this.loops.values()) {
      if (!entry.status.running) continue;
      running.push({
        accountId: entry.accountId,
        botId: entry.botId,
        type: entry.type,
        options: entry.options as unknown as Record<string, unknown>,
      });
    }
    try {
      const tmp = `${this.configPath}.tmp`;
      writeFileSync(tmp, JSON.stringify(running, null, 2), "utf8");
      renameSync(tmp, this.configPath);
    } catch {
      // Non-fatal persistence failure.
    }
  }
}
