import type { ActionInput, Prayer } from "./client.js";
import type { PrayerApi } from "./generated/api.js";
import type {
  ActionRunResponse,
  QueueResponse,
  MarketMovementReserveRequest,
} from "./generated/types.js";

/** Describe the queue without claiming it or interpreting plugin policy. */
export function queueFacts(queue: QueueResponse) {
  const s = queue.scheduler;
  const occupied = !!(
    s.owner ||
    s.halted ||
    s.runningAction ||
    s.interruptActive ||
    s.pendingActions
  );
  const confirmedIdle =
    !s.owner &&
    s.halted === false &&
    s.runningAction === false &&
    s.interruptActive === false &&
    s.pendingActions === 0;
  const script = queue.scriptExecution;
  return {
    occupied,
    confirmedIdle,
    scriptRunning: script?.state === "running",
    scriptStopped: !script || script.state === "stopped",
    idle: confirmedIdle && (!script || script.state === "stopped"),
  };
}

type ReceiptReader = Pick<PrayerApi, "getActionRun">;

/** Scope a read to an existing handle. A matching handle alone says nothing about success. */
export async function readActionRun(
  api: ReceiptReader,
  bot: string,
  id: string,
  signal?: AbortSignal,
) {
  signal?.throwIfAborted();
  if (!bot || !id) throw Error("Missing action identity");
  const r = await api.getActionRun(bot, id, { signal });
  if (r.botId !== bot || r.runId !== id)
    throw Error("Action receipt identity changed");
  return r;
}

/** Wait only for an existing, intent-verified run. No submission or cancellation. */
export async function recoverAction(
  prayer: Prayer,
  bot: string,
  key: string,
  actions: ActionInput,
  options: {
    signal: AbortSignal;
    expectedId?: string;
    /** Synchronously revalidate a checkpoint after lookup, including on a miss. */
    validate?: () => void;
    /** A journal owner must recheck its slot and only join an existing dispatch. */
    join?: (id: string) => Promise<ActionRunResponse>;
  },
) {
  const { signal, expectedId, join } = options;
  signal.throwIfAborted();
  if (!bot.trim() || !key.trim()) throw Error("Missing action identity");
  const id = await prayer.lookupRun(bot, "actions", key, actions, { signal });
  signal.throwIfAborted();
  options.validate?.();
  if (!id) {
    if (expectedId !== undefined || join)
      throw Error("Action receipt unresolved");
    return null;
  }
  if (expectedId !== undefined && expectedId !== id)
    throw Error("Action receipt identity changed");
  let result: ActionRunResponse;
  if (join) {
    result = await join(id);
  } else {
    result = await readActionRun(prayer.advanced.api, bot, id, signal);
    if (result.status === "running") {
      const handle = await (
        await prayer.bot(bot, { signal })
      ).actionRun(id, { signal });
      if (handle.id !== id || handle.snapshot.botId !== bot)
        throw Error("Action handle identity changed");
      result = await handle.wait({ signal });
    }
  }
  if (
    result.botId !== bot ||
    result.runId !== id ||
    result.status === "running" ||
    result.progress?.disposition === "reconcile" ||
    (result.status === "succeeded"
      ? !["succeeded", "queued"].includes(result.outcome.status)
      : result.status !== result.outcome.status)
  )
    throw Error("Action receipt unresolved");
  return result;
}

/** Read consecutive pages, stopping at the caller's proof boundary.
 * Returns undefined on a gap, rejected page or exhausted bound. Never returns a partial prefix. */
export async function readHistory<T>(
  read: (
    page: number,
  ) => Promise<{ entries: readonly T[]; has_more?: boolean }>,
  options: {
    maxPages: number;
    signal?: AbortSignal;
    complete: (rows: readonly T[], more: boolean | undefined) => boolean;
    accept?: (page: readonly T[], previous: readonly T[]) => boolean;
  },
): Promise<T[] | undefined> {
  if (!Number.isSafeInteger(options.maxPages) || options.maxPages < 1)
    throw RangeError("Invalid page limit");
  const rows: T[] = [];
  for (let page = 1; page <= options.maxPages; page++) {
    options.signal?.throwIfAborted();
    const response = await read(page);
    options.signal?.throwIfAborted();
    if (options.accept && !options.accept(response.entries, rows)) return;
    rows.push(...response.entries);
    if (options.complete(rows, response.has_more)) return rows;
    if (!response.entries.length || response.has_more === false) return;
  }
}

/** Save a reservation before any later transition. Caller supplies the original key
 * and owns recovery after a failed checkpoint. No automatic start, release or retry. */
export async function reserveMovement(
  api: Pick<PrayerApi, "reserveMarketMovement">,
  request: MarketMovementReserveRequest,
  key: string,
  persist: (id: string) => Promise<void>,
  unavailable: string,
) {
  if (!key.trim()) throw Error("Missing reservation key");
  const r = await api.reserveMarketMovement(request, key);
  if (!r.accepted || !r.movement?.movementId) throw Error(unavailable);
  await persist(r.movement.movementId);
  return r.movement.movementId;
}

/** Validate contiguous history for a closed time interval. The newest page is first.
 * Require an older boundary or explicit exhaustion. Equal timestamps may cross pages. */
export async function historyBetween<
  T extends { id: number; created_at: string },
>(
  read: (
    page: number,
  ) => Promise<{ entries: readonly T[]; has_more?: boolean }>,
  from: number,
  until: number,
  maxPages: number,
  signal?: AbortSignal,
) {
  if (!Number.isFinite(from) || !Number.isFinite(until) || from > until) return;
  const seen = new Set<number>();
  let last = Infinity;
  const rows = await readHistory(read, {
    maxPages,
    signal,
    accept(page) {
      if (!page.length) return false;
      for (const row of page) {
        const time = Date.parse(row.created_at);
        if (
          !Number.isSafeInteger(row.id) ||
          seen.has(row.id) ||
          !Number.isFinite(time) ||
          time > last
        )
          return false;
        seen.add(row.id);
        last = time;
      }
      return true;
    },
    complete: (_, more) => last < from || more === false,
  });
  return rows?.filter((row) => {
    const time = Date.parse(row.created_at);
    return time >= from && time <= until;
  });
}

/** Check terminal identity and disposition before interpreting a failure.
 * Legacy records can lack progress. This predicate is never authority to retry. */
export function stoppedFailure(
  r: {
    runId: string;
    botId: string;
    status: string;
    outcome?: { status?: string } | null;
    progress?: ActionRunResponse["progress"];
  },
  bot: string,
  id: string,
) {
  const p = r.progress;
  return (
    !!bot &&
    !!id &&
    r.botId === bot &&
    r.runId === id &&
    r.status === "failed" &&
    r.outcome?.status === "failed" &&
    (!p ||
      (p.disposition === "stop" &&
        p.nativeSuccess !== true &&
        !p.interrupt &&
        ["interrupted", "refused", "rejected"].includes(p.reason)))
  );
}
