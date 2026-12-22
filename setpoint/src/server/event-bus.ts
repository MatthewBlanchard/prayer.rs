/**
 * Zero-dependency in-process event bus for Prayer Setpoint.
 * Powers `GET /api/events` (SSE) and in-process subscribers across multi-bot ops.
 */

export type SetpointEventType =
  | "job.created"
  | "job.completed"
  | "job.failed"
  | "job.cancelled"
  | "loop.started"
  | "loop.patched"
  | "loop.stopped"
  | "lease.acquired"
  | "lease.renewed"
  | "lease.released"
  | "lease.expired"
  | "account.released";

export interface SetpointEvent {
  id: string;
  type: SetpointEventType;
  timestamp: string;
  accountId?: string;
  botId?: string;
  jobId?: string;
  leaseId?: string;
  data?: Record<string, unknown>;
}

export interface SetpointEventFilter {
  account?: string;
  types?: readonly SetpointEventType[];
}

export type SetpointEventListener = (event: SetpointEvent) => void;

interface Subscription {
  listener: SetpointEventListener;
  accountLower?: string;
  types?: Set<SetpointEventType>;
}

export class SetpointEventBus {
  private seq = 0;
  private readonly subs = new Set<Subscription>();
  private readonly history: SetpointEvent[] = [];
  private readonly maxHistory: number;

  constructor(options: { maxHistory?: number } = {}) {
    this.maxHistory = options.maxHistory ?? 200;
  }

  emit(input: Omit<SetpointEvent, "id" | "timestamp">): SetpointEvent {
    this.seq += 1;
    const event: SetpointEvent = {
      id: String(this.seq),
      timestamp: new Date().toISOString(),
      ...input,
    };

    this.history.push(event);
    if (this.history.length > this.maxHistory) {
      this.history.shift();
    }

    for (const sub of this.subs) {
      if (sub.types && !sub.types.has(event.type)) continue;
      if (sub.accountLower) {
        const acctMatch = event.accountId?.toLowerCase() === sub.accountLower;
        const botMatch = event.botId?.toLowerCase() === sub.accountLower;
        const accountsData = Array.isArray(event.data?.["accounts"])
          ? (event.data?.["accounts"] as unknown[]).some(
              (a) => typeof a === "string" && a.toLowerCase() === sub.accountLower,
            )
          : false;
        if (!acctMatch && !botMatch && !accountsData) continue;
      }
      try {
        sub.listener(event);
      } catch {
        // Isolate subscriber errors so one broken consumer never stalls Setpoint.
      }
    }

    return event;
  }

  subscribe(listener: SetpointEventListener, filter?: SetpointEventFilter): () => void {
    const sub: Subscription = {
      listener,
      ...(filter?.account ? { accountLower: filter.account.trim().toLowerCase() } : {}),
      ...(filter?.types && filter.types.length > 0 ? { types: new Set(filter.types) } : {}),
    };
    this.subs.add(sub);
    return () => {
      this.subs.delete(sub);
    };
  }

  recent(limit = 50): SetpointEvent[] {
    return this.history.slice(-Math.max(0, limit));
  }

  clear(): void {
    this.subs.clear();
  }
}
