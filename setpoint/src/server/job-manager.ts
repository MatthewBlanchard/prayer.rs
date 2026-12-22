/**
 * In-memory async job lifecycle manager for Setpoint.
 * Tracks submitted goal/fleet jobs, AbortControllers, derived outcomes,
 * bounded wait helpers, event notifications, and pruning.
 */

import { randomUUID } from "node:crypto";
import type {
  FleetOperationResult,
  GoalResult,
  JobOutcome,
  JobRecord,
  JobStatus,
} from "../protocol/results.js";

export interface ManagedJob {
  botId: string;
  record: JobRecord;
  controller: AbortController;
  promise: Promise<void>;
}

export type JobLifecycleEvent = "created" | "completed" | "failed" | "cancelled";

export interface JobManagerOptions {
  maxRetainedJobs?: number;
  onEvent?: (event: JobLifecycleEvent, record: JobRecord, botId: string) => void;
}

export interface WaitJobResult {
  job: JobRecord;
  timedOut: boolean;
}

export class JobManager {
  private readonly jobs = new Map<string, ManagedJob>();
  private readonly activeByBot = new Map<string, string>();
  private readonly maxRetainedJobs: number;
  private readonly onEvent?: (event: JobLifecycleEvent, record: JobRecord, botId: string) => void;

  constructor(options: JobManagerOptions = {}) {
    this.maxRetainedJobs = options.maxRetainedJobs ?? 500;
    this.onEvent = options.onEvent;
  }

  getActiveJobIdForBot(botId: string): string | undefined {
    return this.activeByBot.get(botId);
  }

  isBotRunningJob(botId: string): boolean {
    return this.activeByBot.has(botId);
  }

  submit(params: {
    botId: string;
    accountId: string;
    goalType: string;
    goalOptions: unknown;
    run: (signal: AbortSignal) => Promise<GoalResult | FleetOperationResult>;
  }): JobRecord {
    const jobId = `job_${randomUUID().slice(0, 12)}`;
    const controller = new AbortController();
    const record: JobRecord = {
      jobId,
      accountId: params.accountId,
      goalType: params.goalType,
      goalOptions: params.goalOptions,
      submittedAt: new Date().toISOString(),
      status: "running",
    };

    this.activeByBot.set(params.botId, jobId);

    const promise = (async () => {
      try {
        const result = await params.run(controller.signal);
        const aborted = controller.signal.aborted;
        const outcome: JobOutcome = aborted ? "aborted" : result.success ? "succeeded" : "failed";
        const status: JobStatus = result.success && !aborted ? "completed" : "failed";
        record.status = status;
        record.outcome = outcome;
        record.result = result;
        record.completedAt = new Date().toISOString();
        if (!result.success) {
          record.error = result.message;
        }
      } catch (err) {
        const aborted = controller.signal.aborted;
        record.status = "failed";
        record.outcome = aborted ? "aborted" : "failed";
        record.error = err instanceof Error ? err.message : String(err);
        record.completedAt = new Date().toISOString();
      } finally {
        if (this.activeByBot.get(params.botId) === jobId) {
          this.activeByBot.delete(params.botId);
        }
        const snap = { ...record };
        this.onEvent?.(
          snap.outcome === "aborted" ? "cancelled" : snap.status === "completed" ? "completed" : "failed",
          snap,
          params.botId,
        );
        this.prune();
      }
    })();

    this.jobs.set(jobId, { botId: params.botId, record, controller, promise });
    const created = { ...record };
    this.onEvent?.("created", created, params.botId);
    return created;
  }

  get(jobId: string): JobRecord | undefined {
    const item = this.jobs.get(jobId);
    return item ? { ...item.record } : undefined;
  }

  list(filter?: { accountId?: string; status?: JobStatus }): JobRecord[] {
    const out: JobRecord[] = [];
    for (const { record } of this.jobs.values()) {
      if (filter?.accountId && record.accountId !== filter.accountId) continue;
      if (filter?.status && record.status !== filter.status) continue;
      out.push({ ...record });
    }
    return out.sort((a, b) => b.submittedAt.localeCompare(a.submittedAt));
  }

  async wait(jobId: string): Promise<JobRecord | undefined> {
    const item = this.jobs.get(jobId);
    if (!item) return undefined;
    await item.promise;
    return { ...item.record };
  }

  async waitWithTimeout(
    jobId: string,
    timeoutMs: number,
    signal?: AbortSignal,
  ): Promise<WaitJobResult | undefined> {
    const item = this.jobs.get(jobId);
    if (!item) return undefined;
    if (item.record.status === "completed" || item.record.status === "failed") {
      return { job: { ...item.record }, timedOut: false };
    }
    if (signal?.aborted) {
      return { job: { ...item.record }, timedOut: true };
    }

    let timer: ReturnType<typeof setTimeout> | undefined;
    let onAbort: (() => void) | undefined;
    let timedOut = false;

    const raceWait = new Promise<void>((resolve) => {
      if (Number.isFinite(timeoutMs) && timeoutMs > 0) {
        timer = setTimeout(() => {
          timedOut = true;
          resolve();
        }, timeoutMs);
        timer.unref?.();
      }
      if (signal) {
        onAbort = () => {
          timedOut = true;
          resolve();
        };
        signal.addEventListener("abort", onAbort, { once: true });
      }
    });

    try {
      await Promise.race([item.promise, raceWait]);
    } finally {
      if (timer !== undefined) clearTimeout(timer);
      if (signal && onAbort) signal.removeEventListener("abort", onAbort);
    }

    const finalStatus = item.record.status as JobStatus;
    const done = finalStatus === "completed" || finalStatus === "failed";
    return { job: { ...item.record }, timedOut: !done && timedOut };
  }

  cancel(jobId: string): boolean {
    const item = this.jobs.get(jobId);
    if (!item || item.record.status !== "running") return false;
    item.controller.abort();
    return true;
  }

  cancelForBot(botId: string): boolean {
    const jobId = this.activeByBot.get(botId);
    if (!jobId) return false;
    return this.cancel(jobId);
  }

  cancelAll(): void {
    for (const item of this.jobs.values()) {
      if (item.record.status === "running") {
        item.controller.abort();
      }
    }
  }

  private prune(): void {
    if (this.jobs.size <= this.maxRetainedJobs) return;
    const completed = [...this.jobs.values()]
      .filter((j) => j.record.status !== "running")
      .sort((a, b) => a.record.submittedAt.localeCompare(b.record.submittedAt));
    const excess = this.jobs.size - this.maxRetainedJobs;
    for (let i = 0; i < excess && i < completed.length; i++) {
      this.jobs.delete(completed[i]!.record.jobId);
    }
  }
}
