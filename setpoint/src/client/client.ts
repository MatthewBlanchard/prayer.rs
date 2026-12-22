/**
 * Typed Setpoint client for TypeScript consumers (application plugins, `smctl`, scripts).
 *
 * Supports two interchangeable transports with identical semantics:
 * 1. HTTP transport (`{ baseUrl, token? }`) — talks to standalone `setpoint/daemon.ts`
 *    or any remote Setpoint HTTP server (same JSON/HTTP + SSE contract used by Python/Rust/Go clients).
 * 2. Direct in-process transport (`{ service }`) — zero-overhead local dispatch when
 *    embedded inside an application without `SETPOINT_URL`.
 */

import type {
  AssignFleetResult,
  FleetHandoffParams,
  FleetHandoffResult,
  FleetPlanItem,
  FleetTaskSpec,
} from "../fleet/fleet-ops.js";
import { AccountNotFoundError } from "../prayer/account-manager.js";
import type { GoalOptionsMap, GoalType } from "../protocol/goals.js";
import { GoalValidationError } from "../protocol/goals.js";
import type { LoopOptionsMap, LoopType } from "../protocol/loops.js";
import type {
  FleetOperationResult,
  GoalResult,
  JobRecord,
  JobStatus,
  LoopStatus,
} from "../protocol/results.js";
import type { RouteHop } from "../protocol/routes.js";
import type { ForceReleaseResult } from "../server/account-release.js";
import type { SetpointEvent, SetpointEventFilter, SetpointEventListener } from "../server/event-bus.js";
import type { WaitJobResult } from "../server/job-manager.js";
import type { AcquireLeaseResult, LeaseRecord } from "../server/lease-manager.js";
import {
  AccountBusyError,
  type AccountListFilter,
  type SetpointAccountDetail,
  type SetpointAccountSummary,
  type SetpointSchemaDoc,
  type SetpointService,
  type SetpointStatusSnapshot,
} from "../server/service.js";
import {
  SetpointBusyError,
  SetpointError,
  SetpointNotFoundError,
  SetpointValidationError,
} from "./errors.js";

export type SetpointClientOptions =
  | { baseUrl: string; token?: string; fetchImpl?: typeof fetch }
  | { service: SetpointService };

function isInProcess(opts: SetpointClientOptions): opts is { service: SetpointService } {
  return "service" in opts && opts.service !== undefined;
}

function wrapInProcessError(err: unknown): never {
  if (err instanceof AccountBusyError) throw new SetpointBusyError(err.message);
  if (err instanceof AccountNotFoundError)
    throw new SetpointNotFoundError(err.message, "account_not_found");
  if (err instanceof GoalValidationError) throw new SetpointValidationError(err.message);
  throw err;
}

export class SetpointClient {
  private readonly service?: SetpointService;
  private readonly baseUrl?: string;
  private readonly token?: string;
  private readonly fetchImpl: typeof fetch;

  constructor(options: SetpointClientOptions) {
    if (isInProcess(options)) {
      this.service = options.service;
      this.fetchImpl = globalThis.fetch;
    } else {
      this.baseUrl = options.baseUrl.replace(/\/+$/, "");
      this.token = options.token;
      this.fetchImpl = options.fetchImpl ?? globalThis.fetch;
    }
  }

  /** Convenience account-scoped handle mirroring upstream `@setpoint/client`. */
  account(accountId: string, leaseId?: string): AccountClient {
    return new AccountClient(this, accountId, leaseId);
  }

  async health(signal?: AbortSignal): Promise<{
    ok: boolean;
    service: string;
    uptimeSec: number;
    activeJobs: number;
    activeLoops: number;
    activeLeases: number;
  }> {
    if (this.service) {
      return {
        ok: true,
        service: "prayer-setpoint",
        uptimeSec: this.service.uptimeSec,
        activeJobs: this.service.listJobs({ status: "running" }).length,
        activeLoops: Object.values(this.service.listLoops()).filter((l) => l.running).length,
        activeLeases: this.service.listLeases().length,
      };
    }
    return this.request("GET", "/health", undefined, signal);
  }

  async schema(signal?: AbortSignal): Promise<SetpointSchemaDoc> {
    if (this.service) return this.service.getSchema();
    return this.request("GET", "/api/schema", undefined, signal);
  }

  async status(signal?: AbortSignal): Promise<SetpointStatusSnapshot> {
    if (this.service) return this.service.getStatus();
    return this.request("GET", "/api/status", undefined, signal);
  }

  async listAccounts(
    filter?: AccountListFilter,
    signal?: AbortSignal,
  ): Promise<SetpointAccountSummary[]> {
    if (this.service) return this.service.listAccounts(filter);
    const q = new URLSearchParams();
    if (filter?.idle !== undefined) q.set("idle", String(filter.idle));
    if (filter?.connected !== undefined) q.set("connected", String(filter.connected));
    if (filter?.docked !== undefined) q.set("docked", String(filter.docked));
    if (filter?.systemId) q.set("system", filter.systemId);
    if (filter?.leaseOwner) q.set("leaseOwner", filter.leaseOwner);
    const qs = q.toString();
    const res = await this.request<{ accounts: SetpointAccountSummary[] }>(
      "GET",
      `/api/accounts${qs ? `?${qs}` : ""}`,
      undefined,
      signal,
    );
    return res.accounts;
  }

  async getAccount(accountId: string, signal?: AbortSignal): Promise<SetpointAccountDetail> {
    if (this.service) {
      try {
        return await this.service.getAccountDetail(accountId);
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request("GET", `/api/accounts/${encodeURIComponent(accountId)}`, undefined, signal);
  }

  async forceRelease(
    accountId: string,
    reason?: string,
    signal?: AbortSignal,
  ): Promise<ForceReleaseResult> {
    if (this.service) {
      try {
        return await this.service.forceRelease(accountId, reason);
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request(
      "POST",
      `/api/accounts/${encodeURIComponent(accountId)}/release`,
      reason ? { reason } : {},
      signal,
    );
  }

  // --- Leases ---

  async acquireLease(
    params: {
      accounts: readonly string[];
      owner: string;
      ttlSec?: number;
      allOrNothing?: boolean;
      metadata?: Record<string, unknown>;
    },
    signal?: AbortSignal,
  ): Promise<AcquireLeaseResult> {
    if (this.service) {
      try {
        return await this.service.acquireLease(params);
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request("POST", "/api/leases", params, signal);
  }

  async listLeases(filter?: { owner?: string }, signal?: AbortSignal): Promise<LeaseRecord[]> {
    if (this.service) return this.service.listLeases(filter);
    const q = new URLSearchParams();
    if (filter?.owner) q.set("owner", filter.owner);
    const qs = q.toString();
    const res = await this.request<{ leases: LeaseRecord[] }>(
      "GET",
      `/api/leases${qs ? `?${qs}` : ""}`,
      undefined,
      signal,
    );
    return res.leases;
  }

  async getLease(leaseId: string, signal?: AbortSignal): Promise<LeaseRecord> {
    if (this.service) {
      const lease = this.service.getLease(leaseId);
      if (!lease)
        throw new SetpointNotFoundError(`Lease '${leaseId}' not found or expired`, "lease_not_found");
      return lease;
    }
    const res = await this.request<{ lease: LeaseRecord }>(
      "GET",
      `/api/leases/${encodeURIComponent(leaseId)}`,
      undefined,
      signal,
    );
    return res.lease;
  }

  async renewLease(leaseId: string, ttlSec?: number, signal?: AbortSignal): Promise<LeaseRecord> {
    if (this.service) {
      try {
        const lease = this.service.renewLease(leaseId, ttlSec);
        if (!lease) {
          throw new SetpointNotFoundError(
            `Lease '${leaseId}' not found or expired`,
            "lease_not_found",
          );
        }
        return lease;
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    const res = await this.request<{ lease: LeaseRecord }>(
      "POST",
      `/api/leases/${encodeURIComponent(leaseId)}/renew`,
      ttlSec !== undefined ? { ttlSec } : {},
      signal,
    );
    return res.lease;
  }

  async releaseLease(
    leaseId: string,
    signal?: AbortSignal,
  ): Promise<{ released: boolean; lease: LeaseRecord }> {
    if (this.service) {
      const lease = this.service.releaseLease(leaseId);
      if (!lease) {
        throw new SetpointNotFoundError(`Lease '${leaseId}' not found or expired`, "lease_not_found");
      }
      return { released: true, lease };
    }
    return this.request("DELETE", `/api/leases/${encodeURIComponent(leaseId)}`, undefined, signal);
  }

  // --- Goals & Jobs ---

  async runGoal<T extends GoalType>(
    account: string,
    type: T,
    options?: GoalOptionsMap[T],
    extra?: { routes?: Record<string, RouteHop[]>; leaseId?: string; signal?: AbortSignal },
  ): Promise<GoalResult> {
    if (this.service) {
      try {
        return await this.service.runGoal({
          account,
          type,
          options,
          ...(extra?.routes ? { routes: extra.routes } : {}),
          ...(extra?.leaseId ? { leaseId: extra.leaseId } : {}),
          ...(extra?.signal ? { signal: extra.signal } : {}),
        });
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request(
      "POST",
      "/api/goals",
      {
        account,
        type,
        options: options ?? {},
        ...(extra?.routes ? { routes: extra.routes } : {}),
        ...(extra?.leaseId ? { leaseId: extra.leaseId } : {}),
      },
      extra?.signal,
    );
  }

  async submitJob<T extends GoalType>(
    account: string,
    type: T,
    options?: GoalOptionsMap[T],
    extra?: { routes?: Record<string, RouteHop[]>; leaseId?: string; signal?: AbortSignal },
  ): Promise<JobRecord> {
    if (this.service) {
      try {
        return await this.service.submitJob({
          account,
          type,
          options,
          ...(extra?.routes ? { routes: extra.routes } : {}),
          ...(extra?.leaseId ? { leaseId: extra.leaseId } : {}),
        });
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request(
      "POST",
      "/api/jobs",
      {
        account,
        type,
        options: options ?? {},
        ...(extra?.routes ? { routes: extra.routes } : {}),
        ...(extra?.leaseId ? { leaseId: extra.leaseId } : {}),
      },
      extra?.signal,
    );
  }

  async listJobs(
    filter?: { account?: string; status?: JobStatus },
    signal?: AbortSignal,
  ): Promise<JobRecord[]> {
    if (this.service) {
      return this.service.listJobs({
        ...(filter?.account ? { accountId: filter.account } : {}),
        ...(filter?.status ? { status: filter.status } : {}),
      });
    }
    const q = new URLSearchParams();
    if (filter?.account) q.set("account", filter.account);
    if (filter?.status) q.set("status", filter.status);
    const qs = q.toString();
    const res = await this.request<{ jobs: JobRecord[] }>(
      "GET",
      `/api/jobs${qs ? `?${qs}` : ""}`,
      undefined,
      signal,
    );
    return res.jobs;
  }

  async getJob(jobId: string, signal?: AbortSignal): Promise<JobRecord> {
    if (this.service) {
      const job = this.service.getJob(jobId);
      if (!job) throw new SetpointNotFoundError(`Job '${jobId}' not found`, "job_not_found");
      return job;
    }
    return this.request("GET", `/api/jobs/${encodeURIComponent(jobId)}`, undefined, signal);
  }

  async waitForJob(
    jobId: string,
    opts: { timeoutMs?: number; pollMs?: number; signal?: AbortSignal } = {},
  ): Promise<JobRecord> {
    const chunkTimeoutMs = opts.timeoutMs ?? 30_000;
    if (this.service) {
      while (!opts.signal?.aborted) {
        const waited = await this.service.waitForJob(jobId, chunkTimeoutMs, opts.signal);
        if (!waited) throw new SetpointNotFoundError(`Job '${jobId}' not found`, "job_not_found");
        if (!waited.timedOut || opts.timeoutMs !== undefined) {
          return waited.job;
        }
      }
      throw new SetpointError(`Aborted while waiting for job '${jobId}'`, 499, "aborted");
    }

    while (!opts.signal?.aborted) {
      const waited = await this.request<WaitJobResult>(
        "GET",
        `/api/jobs/${encodeURIComponent(jobId)}/wait?timeoutMs=${encodeURIComponent(String(chunkTimeoutMs))}`,
        undefined,
        opts.signal,
      );
      if (!waited.timedOut || opts.timeoutMs !== undefined) {
        return waited.job;
      }
    }
    throw new SetpointError(`Aborted while waiting for job '${jobId}'`, 499, "aborted");
  }

  async cancelJob(
    jobId: string,
    signal?: AbortSignal,
  ): Promise<{ cancelled: boolean; jobId: string }> {
    if (this.service) {
      const cancelled = await this.service.cancelJob(jobId);
      if (!cancelled) {
        throw new SetpointNotFoundError(`Running job '${jobId}' not found`, "job_not_found");
      }
      return { cancelled: true, jobId };
    }
    return this.request("DELETE", `/api/jobs/${encodeURIComponent(jobId)}`, undefined, signal);
  }

  // --- Loops ---

  async listLoops(signal?: AbortSignal): Promise<Record<string, LoopStatus>> {
    if (this.service) return this.service.listLoops();
    const res = await this.request<{ loops: Record<string, LoopStatus> }>(
      "GET",
      "/api/loops",
      undefined,
      signal,
    );
    return res.loops;
  }

  async getLoop(account: string, signal?: AbortSignal): Promise<LoopStatus> {
    if (this.service) {
      try {
        const loop = await this.service.getLoop(account);
        if (!loop) throw new SetpointNotFoundError(`No loop for '${account}'`, "loop_not_found");
        return loop;
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request("GET", `/api/loops/${encodeURIComponent(account)}`, undefined, signal);
  }

  async startLoop<T extends LoopType>(
    account: string,
    type: T,
    options: LoopOptionsMap[T],
    extra?: AbortSignal | { leaseId?: string; signal?: AbortSignal },
  ): Promise<LoopStatus> {
    const signal = extra instanceof AbortSignal ? extra : extra?.signal;
    const leaseId = extra instanceof AbortSignal ? undefined : extra?.leaseId;
    if (this.service) {
      try {
        return await this.service.startLoop({
          account,
          type,
          options,
          ...(leaseId ? { leaseId } : {}),
        });
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request(
      "POST",
      "/api/loops",
      { account, type, options, ...(leaseId ? { leaseId } : {}) },
      signal,
    );
  }

  async patchLoop(
    account: string,
    optionsPatch: Record<string, unknown>,
    signal?: AbortSignal,
  ): Promise<LoopStatus> {
    if (this.service) {
      try {
        return await this.service.patchLoop(account, optionsPatch);
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request(
      "PATCH",
      `/api/loops/${encodeURIComponent(account)}`,
      { options: optionsPatch },
      signal,
    );
  }

  async stopLoop(
    account: string,
    signal?: AbortSignal,
  ): Promise<{ stopped: boolean; status: LoopStatus }> {
    if (this.service) {
      try {
        const status = await this.service.stopLoop(account);
        if (!status) throw new SetpointNotFoundError(`No loop for '${account}'`, "loop_not_found");
        return { stopped: true, status };
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request("DELETE", `/api/loops/${encodeURIComponent(account)}`, undefined, signal);
  }

  // --- Fleet Ops ---

  async batchGoal<T extends GoalType>(
    accounts: readonly string[],
    type: T,
    options?: GoalOptionsMap[T],
    extra?: AbortSignal | { leaseId?: string; allOrNothing?: boolean; signal?: AbortSignal },
  ): Promise<FleetOperationResult> {
    const signal = extra instanceof AbortSignal ? extra : extra?.signal;
    const leaseId = extra instanceof AbortSignal ? undefined : extra?.leaseId;
    const allOrNothing = extra instanceof AbortSignal ? undefined : extra?.allOrNothing;
    if (this.service) {
      try {
        return await this.service.batchGoal({
          accounts,
          type,
          options,
          ...(leaseId ? { leaseId } : {}),
          ...(allOrNothing !== undefined ? { allOrNothing } : {}),
          ...(signal ? { signal } : {}),
        });
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request(
      "POST",
      "/api/fleet/batch-goal",
      {
        accounts,
        type,
        options: options ?? {},
        ...(leaseId ? { leaseId } : {}),
        ...(allOrNothing !== undefined ? { allOrNothing } : {}),
      },
      signal,
    );
  }

  async fleetPlan(
    params: {
      items: readonly FleetPlanItem[];
      allOrNothing?: boolean;
      leaseId?: string;
    },
    signal?: AbortSignal,
  ): Promise<FleetOperationResult> {
    if (this.service) {
      try {
        return await this.service.fleetPlan({ ...params, signal });
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request("POST", "/api/fleet/plan", params, signal);
  }

  async fleetMove(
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
    if (this.service) {
      try {
        return await this.service.fleetMove({ ...params, signal });
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request("POST", "/api/fleet/move", params, signal);
  }

  async fleetHandoff(
    params: FleetHandoffParams,
    signal?: AbortSignal,
  ): Promise<FleetHandoffResult> {
    if (this.service) {
      try {
        return await this.service.fleetHandoff({ ...params, signal });
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request("POST", "/api/fleet/handoff", params, signal);
  }

  async assignFleet(
    params: {
      tasks: readonly FleetTaskSpec[];
      accounts?: readonly string[];
      safe?: boolean;
      dryRun?: boolean;
      leaseId?: string;
      leaseOwner?: string;
      leaseTtlSec?: number;
    },
    signal?: AbortSignal,
  ): Promise<AssignFleetResult> {
    if (this.service) {
      try {
        return await this.service.assignFleet({ ...params, signal });
      } catch (err) {
        wrapInProcessError(err);
      }
    }
    return this.request("POST", "/api/fleet/assign", params, signal);
  }

  // --- Event Stream (in-process or HTTP SSE) ---

  /**
   * Subscribe to real-time Setpoint lifecycle events (`job.*`, `loop.*`, `lease.*`, `account.released`).
   * Returns a cleanup function that terminates the subscription / SSE connection.
   */
  subscribeEvents(
    listener: SetpointEventListener,
    opts: SetpointEventFilter & { signal?: AbortSignal; onError?: (err: unknown) => void } = {},
  ): () => void {
    if (this.service) {
      const unsub = this.service.events.subscribe(listener, opts);
      if (opts.signal) {
        if (opts.signal.aborted) {
          unsub();
          return () => undefined;
        }
        opts.signal.addEventListener("abort", unsub, { once: true });
      }
      return () => {
        opts.signal?.removeEventListener("abort", unsub);
        unsub();
      };
    }

    const ac = new AbortController();
    const onExternalAbort = () => ac.abort();
    opts.signal?.addEventListener("abort", onExternalAbort, { once: true });

    const q = new URLSearchParams();
    if (opts.account) q.set("account", opts.account);
    if (opts.types && opts.types.length > 0) q.set("types", opts.types.join(","));
    const qs = q.toString();
    const url = `${this.baseUrl}/api/events${qs ? `?${qs}` : ""}`;
    const headers: Record<string, string> = { Accept: "text/event-stream" };
    if (this.token) headers["Authorization"] = `Bearer ${this.token}`;

    void (async () => {
      try {
        const res = await this.fetchImpl(url, { method: "GET", headers, signal: ac.signal });
        if (!res.ok || !res.body) {
          throw new SetpointError(`SSE stream failed with HTTP ${res.status}`, res.status, "sse_error");
        }
        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        let buf = "";

        while (!ac.signal.aborted) {
          const { done, value } = await reader.read();
          if (done) break;
          buf += decoder.decode(value, { stream: true });

          let sepIdx = buf.indexOf("\n\n");
          while (sepIdx !== -1) {
            const rawFrame = buf.slice(0, sepIdx);
            buf = buf.slice(sepIdx + 2);
            const dataLines: string[] = [];
            for (const line of rawFrame.split("\n")) {
              if (line.startsWith("data:")) {
                dataLines.push(line.slice(5).trimStart());
              }
            }
            if (dataLines.length > 0) {
              try {
                const parsed = JSON.parse(dataLines.join("\n")) as SetpointEvent;
                listener(parsed);
              } catch {
                // Ignore malformed non-JSON frame
              }
            }
            sepIdx = buf.indexOf("\n\n");
          }
        }
      } catch (err) {
        if (!ac.signal.aborted) {
          opts.onError?.(err);
        }
      }
    })();

    return () => {
      opts.signal?.removeEventListener("abort", onExternalAbort);
      ac.abort();
    };
  }

  private async request<T>(
    method: string,
    path: string,
    body?: unknown,
    signal?: AbortSignal,
  ): Promise<T> {
    const url = `${this.baseUrl}${path}`;
    const headers: Record<string, string> = { Accept: "application/json" };
    if (this.token) headers["Authorization"] = `Bearer ${this.token}`;
    if (body !== undefined) headers["Content-Type"] = "application/json";

    const res = await this.fetchImpl(url, {
      method,
      headers,
      ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
      ...(signal ? { signal } : {}),
    });

    const text = await res.text();
    let parsed: unknown = {};
    if (text) {
      try {
        parsed = JSON.parse(text);
      } catch {
        parsed = { message: text };
      }
    }

    if (!res.ok) {
      const errObj = (parsed && typeof parsed === "object" ? parsed : {}) as {
        error?: string;
        message?: string;
      };
      const msg = errObj.message ?? `HTTP ${res.status} ${res.statusText}`;
      const code = errObj.error ?? "http_error";
      if (res.status === 409) throw new SetpointBusyError(msg);
      if (res.status === 404) throw new SetpointNotFoundError(msg, code);
      if (res.status === 400) throw new SetpointValidationError(msg);
      throw new SetpointError(msg, res.status, code);
    }

    return parsed as T;
  }
}

/** Ergonomic account-bound wrapper around SetpointClient. */
export class AccountClient {
  private readonly client: SetpointClient;
  readonly accountId: string;
  readonly leaseId?: string;

  constructor(client: SetpointClient, accountId: string, leaseId?: string) {
    this.client = client;
    this.accountId = accountId;
    this.leaseId = leaseId;
  }

  detail(signal?: AbortSignal): Promise<SetpointAccountDetail> {
    return this.client.getAccount(this.accountId, signal);
  }

  goal<T extends GoalType>(
    type: T,
    options?: GoalOptionsMap[T],
    extra?: { routes?: Record<string, RouteHop[]>; leaseId?: string; signal?: AbortSignal },
  ): Promise<GoalResult> {
    const leaseId = extra?.leaseId ?? this.leaseId;
    return this.client.runGoal(this.accountId, type, options, {
      ...extra,
      ...(leaseId ? { leaseId } : {}),
    });
  }

  submit<T extends GoalType>(
    type: T,
    options?: GoalOptionsMap[T],
    extra?: { routes?: Record<string, RouteHop[]>; leaseId?: string; signal?: AbortSignal },
  ): Promise<JobRecord> {
    const leaseId = extra?.leaseId ?? this.leaseId;
    return this.client.submitJob(this.accountId, type, options, {
      ...extra,
      ...(leaseId ? { leaseId } : {}),
    });
  }

  startLoop<T extends LoopType>(
    type: T,
    options: LoopOptionsMap[T],
    extra?: AbortSignal | { leaseId?: string; signal?: AbortSignal },
  ): Promise<LoopStatus> {
    const signal = extra instanceof AbortSignal ? extra : extra?.signal;
    const leaseId = (extra instanceof AbortSignal ? undefined : extra?.leaseId) ?? this.leaseId;
    return this.client.startLoop(this.accountId, type, options, {
      ...(leaseId ? { leaseId } : {}),
      ...(signal ? { signal } : {}),
    });
  }

  patchLoop(optionsPatch: Record<string, unknown>, signal?: AbortSignal): Promise<LoopStatus> {
    return this.client.patchLoop(this.accountId, optionsPatch, signal);
  }

  stopLoop(signal?: AbortSignal): Promise<{ stopped: boolean; status: LoopStatus }> {
    return this.client.stopLoop(this.accountId, signal);
  }

  release(reason?: string, signal?: AbortSignal): Promise<ForceReleaseResult> {
    return this.client.forceRelease(this.accountId, reason, signal);
  }
}
