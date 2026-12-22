/**
 * TTL-bounded bot lease manager for multi-bot, multi-consumer orchestration.
 *
 * Lets a consumer (plugin, CLI, or external-language client) reserve one or
 * more bots exclusively across multiple sequential goals without another
 * consumer stealing a bot between steps.
 *
 * All-or-nothing acquisition (`allOrNothing: true`, default) prevents partial
 * locks during coordinated multi-bot workflows (e.g. handoffs, convoys, pairs).
 */

import { randomUUID } from "node:crypto";
import { GoalValidationError } from "../protocol/goals.js";

export class AccountBusyError extends Error {
  readonly botId: string;
  readonly reason: string;
  constructor(botId: string, reason: string) {
    super(`Account '${botId}' is busy (${reason}); use force-release to interrupt`);
    this.name = "AccountBusyError";
    this.botId = botId;
    this.reason = reason;
  }
}

export interface LeaseRecord {
  leaseId: string;
  owner: string;
  /** Resolved botIds held by this lease. */
  accounts: string[];
  createdAt: string;
  expiresAt: string;
  ttlSec: number;
  metadata?: Record<string, unknown>;
}

export interface AccountLeaseSummary {
  leaseId: string;
  owner: string;
  expiresAt: string;
}

export interface AcquireLeaseResult {
  lease: LeaseRecord;
  /** Present when `allOrNothing: false` and some requested bots were busy/leased. */
  skipped?: Record<string, string>;
}

interface InternalLease {
  record: LeaseRecord;
  expiresAtMs: number;
}

export interface LeaseManagerCallbacks {
  onAcquire?: (lease: LeaseRecord) => void;
  onRenew?: (lease: LeaseRecord) => void;
  onRelease?: (lease: LeaseRecord) => void;
  onExpire?: (lease: LeaseRecord) => void;
}

const DEFAULT_TTL_SEC = 120;
const MAX_TTL_SEC = 3600;

function validateTtlSec(raw: number | undefined): number {
  const ttl = raw ?? DEFAULT_TTL_SEC;
  if (typeof ttl !== "number" || !Number.isFinite(ttl) || ttl <= 0 || ttl > MAX_TTL_SEC) {
    throw new GoalValidationError(`'ttlSec' must be a number in (0, ${MAX_TTL_SEC}]`);
  }
  return ttl;
}

function cloneLease(record: LeaseRecord): LeaseRecord {
  return {
    ...record,
    accounts: [...record.accounts],
    ...(record.metadata ? { metadata: { ...record.metadata } } : {}),
  };
}

export class LeaseManager {
  private readonly leases = new Map<string, InternalLease>();
  private readonly botToLease = new Map<string, string>();
  private readonly callbacks: LeaseManagerCallbacks;

  constructor(callbacks: LeaseManagerCallbacks = {}) {
    this.callbacks = callbacks;
  }

  /** Remove all expired leases and emit `onExpire` notifications. */
  pruneExpired(now = Date.now()): LeaseRecord[] {
    const expired: LeaseRecord[] = [];
    for (const [leaseId, item] of this.leases.entries()) {
      if (item.expiresAtMs <= now) {
        for (const botId of item.record.accounts) {
          if (this.botToLease.get(botId) === leaseId) {
            this.botToLease.delete(botId);
          }
        }
        this.leases.delete(leaseId);
        const snap = cloneLease(item.record);
        expired.push(snap);
        this.callbacks.onExpire?.(snap);
      }
    }
    return expired;
  }

  acquire(params: {
    botIds: readonly string[];
    owner: string;
    ttlSec?: number;
    allOrNothing?: boolean;
    metadata?: Record<string, unknown>;
    /** Check whether a bot is currently busy with a sync goal, job, or loop. */
    getActiveWorkReason?: (botId: string) => string | null;
    now?: number;
  }): AcquireLeaseResult {
    const now = params.now ?? Date.now();
    this.pruneExpired(now);

    const owner = params.owner.trim();
    if (!owner) {
      throw new GoalValidationError("'owner' must be a non-empty string");
    }
    const ttlSec = validateTtlSec(params.ttlSec);
    const allOrNothing = params.allOrNothing ?? true;

    const uniqueBots = [...new Set(params.botIds.map((b) => b.trim()).filter(Boolean))];
    if (uniqueBots.length === 0) {
      throw new GoalValidationError("'accounts' must contain at least one account");
    }

    const acquired: string[] = [];
    const skipped: Record<string, string> = {};
    let firstConflict: { botId: string; reason: string } | null = null;

    for (const botId of uniqueBots) {
      const existingLeaseId = this.botToLease.get(botId);
      if (existingLeaseId) {
        const existing = this.leases.get(existingLeaseId);
        const reason = existing
          ? `leased by '${existing.record.owner}' (${existing.record.leaseId})`
          : `leased (${existingLeaseId})`;
        skipped[botId] = reason;
        if (!firstConflict) firstConflict = { botId, reason };
        continue;
      }

      const workReason = params.getActiveWorkReason?.(botId) ?? null;
      if (workReason) {
        skipped[botId] = workReason;
        if (!firstConflict) firstConflict = { botId, reason: workReason };
        continue;
      }

      acquired.push(botId);
    }

    if (firstConflict && (allOrNothing || acquired.length === 0)) {
      throw new AccountBusyError(firstConflict.botId, firstConflict.reason);
    }

    const leaseId = `lease_${randomUUID().slice(0, 12)}`;
    const expiresAtMs = now + Math.round(ttlSec * 1000);
    const record: LeaseRecord = {
      leaseId,
      owner,
      accounts: acquired,
      createdAt: new Date(now).toISOString(),
      expiresAt: new Date(expiresAtMs).toISOString(),
      ttlSec,
      ...(params.metadata ? { metadata: { ...params.metadata } } : {}),
    };

    this.leases.set(leaseId, { record, expiresAtMs });
    for (const botId of acquired) {
      this.botToLease.set(botId, leaseId);
    }

    const snap = cloneLease(record);
    this.callbacks.onAcquire?.(snap);
    return {
      lease: snap,
      ...(Object.keys(skipped).length > 0 ? { skipped } : {}),
    };
  }

  renew(leaseId: string, ttlSec?: number, now = Date.now()): LeaseRecord | undefined {
    this.pruneExpired(now);
    const item = this.leases.get(leaseId);
    if (!item) return undefined;
    const nextTtl = ttlSec !== undefined ? validateTtlSec(ttlSec) : item.record.ttlSec;
    item.record.ttlSec = nextTtl;
    item.expiresAtMs = now + Math.round(nextTtl * 1000);
    item.record.expiresAt = new Date(item.expiresAtMs).toISOString();
    const snap = cloneLease(item.record);
    this.callbacks.onRenew?.(snap);
    return snap;
  }

  release(leaseId: string, now = Date.now()): LeaseRecord | undefined {
    this.pruneExpired(now);
    const item = this.leases.get(leaseId);
    if (!item) return undefined;
    for (const botId of item.record.accounts) {
      if (this.botToLease.get(botId) === leaseId) {
        this.botToLease.delete(botId);
      }
    }
    this.leases.delete(leaseId);
    const snap = cloneLease(item.record);
    this.callbacks.onRelease?.(snap);
    return snap;
  }

  /** Remove a single bot from its active lease (used by explicit forceRelease). */
  revokeBot(botId: string, now = Date.now()): boolean {
    this.pruneExpired(now);
    const leaseId = this.botToLease.get(botId);
    if (!leaseId) return false;
    this.botToLease.delete(botId);
    const item = this.leases.get(leaseId);
    if (!item) return true;
    item.record.accounts = item.record.accounts.filter((b) => b !== botId);
    if (item.record.accounts.length === 0) {
      this.leases.delete(leaseId);
      this.callbacks.onRelease?.(cloneLease(item.record));
    }
    return true;
  }

  get(leaseId: string, now = Date.now()): LeaseRecord | undefined {
    this.pruneExpired(now);
    const item = this.leases.get(leaseId);
    return item ? cloneLease(item.record) : undefined;
  }

  getForBot(botId: string, now = Date.now()): LeaseRecord | undefined {
    this.pruneExpired(now);
    const leaseId = this.botToLease.get(botId);
    if (!leaseId) return undefined;
    const item = this.leases.get(leaseId);
    return item ? cloneLease(item.record) : undefined;
  }

  getSummaryForBot(botId: string, now = Date.now()): AccountLeaseSummary | null {
    const rec = this.getForBot(botId, now);
    if (!rec) return null;
    return {
      leaseId: rec.leaseId,
      owner: rec.owner,
      expiresAt: rec.expiresAt,
    };
  }

  list(filter?: { owner?: string }, now = Date.now()): LeaseRecord[] {
    this.pruneExpired(now);
    const out: LeaseRecord[] = [];
    for (const { record } of this.leases.values()) {
      if (filter?.owner && record.owner !== filter.owner) continue;
      out.push(cloneLease(record));
    }
    return out.sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  }

  /** Returns a human-readable conflict reason if `botId` cannot be used with `leaseId`. */
  getLeaseConflict(botId: string, leaseId?: string, now = Date.now()): string | null {
    this.pruneExpired(now);
    const activeLeaseId = this.botToLease.get(botId);
    if (leaseId !== undefined) {
      const supplied = this.leases.get(leaseId);
      if (!supplied) {
        return `lease '${leaseId}' not found or expired`;
      }
      if (activeLeaseId !== leaseId) {
        if (activeLeaseId) {
          const other = this.leases.get(activeLeaseId);
          return other
            ? `leased by '${other.record.owner}' (${other.record.leaseId})`
            : `leased (${activeLeaseId})`;
        }
        return `lease '${leaseId}' does not cover account '${botId}'`;
      }
      return null;
    }

    if (activeLeaseId) {
      const active = this.leases.get(activeLeaseId);
      return active
        ? `leased by '${active.record.owner}' (${active.record.leaseId})`
        : `leased (${activeLeaseId})`;
    }
    return null;
  }

  /**
   * Enforce lease ownership before executing a goal, job, or loop on `botId`.
   * - Missing/wrong `leaseId` when bot is leased by someone else -> `AccountBusyError` (HTTP 409).
   * - Explicitly passed unknown/expired/non-covering `leaseId` -> `GoalValidationError` (HTTP 400)
   *   unless the bot is actually leased by someone else (`AccountBusyError` 409).
   */
  assertLeaseAllows(botId: string, leaseId?: string, now = Date.now()): void {
    this.pruneExpired(now);
    const activeLeaseId = this.botToLease.get(botId);

    if (leaseId !== undefined) {
      const supplied = this.leases.get(leaseId);
      if (!supplied) {
        if (activeLeaseId) {
          const other = this.leases.get(activeLeaseId);
          throw new AccountBusyError(
            botId,
            other
              ? `leased by '${other.record.owner}' (${other.record.leaseId})`
              : `leased (${activeLeaseId})`,
          );
        }
        throw new GoalValidationError(`Lease '${leaseId}' not found or expired`);
      }
      if (activeLeaseId !== leaseId) {
        if (activeLeaseId) {
          const other = this.leases.get(activeLeaseId);
          throw new AccountBusyError(
            botId,
            other
              ? `leased by '${other.record.owner}' (${other.record.leaseId})`
              : `leased (${activeLeaseId})`,
          );
        }
        throw new GoalValidationError(`Lease '${leaseId}' does not cover account '${botId}'`);
      }
      return;
    }

    if (activeLeaseId) {
      const active = this.leases.get(activeLeaseId);
      throw new AccountBusyError(
        botId,
        active
          ? `leased by '${active.record.owner}' (${active.record.leaseId})`
          : `leased (${activeLeaseId})`,
      );
    }
  }

  clearAll(): void {
    this.leases.clear();
    this.botToLease.clear();
  }
}
