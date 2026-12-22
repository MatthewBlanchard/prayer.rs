/**
 * Zero-dependency HTTP client implementing `PrayerClientLike` directly against
 * stateless Prayer's `/api/v1/*` REST API.
 *
 * Used by the standalone Linux `setpoint/daemon.ts` when `@prayer/sdk` is not
 * imported directly, and completely interchangeable with `@prayer/sdk`'s `Prayer`.
 */

import type {
  ActionRunResponse,
  BotSummary,
  FuelQuote,
  PrayerAction,
  PrayerActionRunLike,
  PrayerBotLike,
  PrayerClientLike,
  QueueLane,
  RequestOptions,
  RouteSelection,
  StateSnapshot,
} from "./types.js";

export interface HttpPrayerClientOptions {
  baseUrl: string;
  token?: string;
  fetchImpl?: typeof fetch;
}

class HttpPrayerError extends Error {
  readonly status: number;
  readonly code?: string;
  readonly retryable: boolean;

  constructor(message: string, status: number, code?: string) {
    super(message);
    this.name =
      status === 404
        ? "PrayerNotFoundError"
        : status === 409
          ? "LaneBusyError"
          : "PrayerHttpError";
    this.status = status;
    this.code = code;
    this.retryable = status === 502 || status === 503 || status === 504;
  }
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

export class HttpPrayerClient implements PrayerClientLike {
  private readonly baseUrl: string;
  private readonly token?: string;
  private readonly fetchImpl: typeof fetch;
  private stateCache?: StateSnapshot;
  private stateTail: Promise<void> = Promise.resolve();

  readonly advanced: {
    api: {
      getBotNormalQueue: (botId: string, options?: RequestOptions) => Promise<QueueLane>;
    };
  };

  constructor(options: HttpPrayerClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.token = options.token;
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch;
    this.advanced = {
      api: {
        getBotNormalQueue: (botId, reqOpts) =>
          this.request<QueueLane>(
            "GET",
            `/api/v1/bots/${encodeURIComponent(botId)}/queue/normal`,
            undefined,
            reqOpts,
          ),
      },
    };
  }

  async bots(options?: RequestOptions): Promise<BotSummary[]> {
    const res = await this.request<{ bots?: BotSummary[] } | BotSummary[]>(
      "GET",
      "/api/v1/bots",
      undefined,
      options,
    );
    return Array.isArray(res) ? res : (res.bots ?? []);
  }

  async state(options?: RequestOptions): Promise<StateSnapshot> {
    const next = this.stateTail.then(() => this.loadState(options));
    this.stateTail = next.then(() => undefined, () => undefined);
    return next;
  }

  private async loadState(options?: RequestOptions): Promise<StateSnapshot> {
    const v = this.stateCache?.versions as Record<string, string | number | undefined> | undefined;
    let query = "";
    if (v && typeof v === "object") {
      const params = new URLSearchParams();
      const map: ReadonlyArray<[string, string]> = [
        ["fleet", "fleet_version"],
        ["world", "world_version"],
        ["map", "map_version"],
        ["resources", "resources_version"],
        ["wildlife", "wildlife_version"],
        ["markets", "markets_version"],
        ["storage", "storage_version"],
        ["facilities", "facilities_version"],
        ["observations", "observations_version"],
        ["communications", "communications_version"],
        ["factions", "factions_version"],
        ["catalog", "catalog_version"],
      ];
      for (const [key, param] of map) {
        const val = v[key];
        if (val !== undefined && val !== null) params.set(param, String(val));
      }
      if (params.size) {
        params.set("fleet_delta", "true");
        params.set("chat_delta", "true");
      }
      const qs = params.toString();
      if (qs) query = `?${qs}`;
    }
    const raw = await this.request<Record<string, unknown>>("GET", `/api/v1/state${query}`, undefined, options);
    const prev = this.stateCache;
    if (!raw || typeof raw !== "object" || !("versions" in raw) || !raw["versions"]) {
      return raw as unknown as StateSnapshot;
    }
    let fleet = raw["fleet"] as StateSnapshot["fleet"] | undefined;
    if (!fleet) {
      const fleetDelta = raw["fleetDelta"] as
        | { baseVersion: number; upsert: Record<string, unknown>; remove: string[] }
        | null
        | undefined;
      if (fleetDelta) {
        const prevFleetVer = (prev?.versions as Record<string, unknown> | undefined)?.["fleet"];
        if (!prev?.fleet?.bots || fleetDelta.baseVersion !== prevFleetVer) {
          this.stateCache = undefined;
          return this.loadState(options);
        }
        const bots = { ...(prev.fleet.bots as Record<string, unknown>), ...fleetDelta.upsert };
        for (const botId of fleetDelta.remove) delete bots[botId];
        fleet = { bots } as unknown as StateSnapshot["fleet"];
      } else {
        fleet = prev?.fleet;
      }
    }
    const catalog = (raw["catalog"] ?? prev?.catalog) as StateSnapshot["catalog"] | undefined;
    let world = prev?.world as Record<string, unknown> | undefined;
    const rawWorld = raw["world"] as Record<string, unknown> | null | undefined;
    if (rawWorld) {
      let stationMarkets = rawWorld["stationMarkets"] as Record<string, unknown> | null | undefined;
      if (!stationMarkets) {
        const delta = rawWorld["stationMarketDelta"] as
          | { baseVersion: number; upsert: Record<string, unknown>; remove: string[] }
          | undefined;
        if (delta) {
          const prevMarketVer = (prev?.versions as Record<string, unknown> | undefined)?.["markets"];
          if (!prev?.world?.stationMarkets || delta.baseVersion !== prevMarketVer) {
            this.stateCache = undefined;
            return this.loadState(options);
          }
          const merged = { ...(prev.world.stationMarkets as Record<string, unknown>), ...delta.upsert };
          for (const stationId of delta.remove) delete merged[stationId];
          stationMarkets = merged;
        } else {
          stationMarkets = (prev?.world?.stationMarkets as Record<string, unknown> | undefined) ?? undefined;
        }
      }
      let chatMessagesBySession = rawWorld["chatMessagesBySession"] as Record<string, unknown> | null | undefined;
      if (!chatMessagesBySession) {
        const chatDelta = rawWorld["chatMessagesDelta"] as
          | { baseVersion: number; upsert: Record<string, unknown>; remove: string[] }
          | undefined;
        if (chatDelta) {
          const prevCommVer = (prev?.versions as Record<string, unknown> | undefined)?.["communications"];
          const prevChats = (prev?.world as Record<string, unknown> | undefined)?.["chatMessagesBySession"] as
            | Record<string, unknown>
            | undefined;
          if (!prevChats || chatDelta.baseVersion !== prevCommVer) {
            this.stateCache = undefined;
            return this.loadState(options);
          }
          const merged = { ...prevChats, ...chatDelta.upsert };
          for (const sessionId of chatDelta.remove) delete merged[sessionId];
          chatMessagesBySession = merged;
        } else {
          chatMessagesBySession =
            ((prev?.world as Record<string, unknown> | undefined)?.["chatMessagesBySession"] as
              | Record<string, unknown>
              | undefined) ?? undefined;
        }
      }
      const { stationMarketDelta: _delta, chatMessagesDelta: _chatDelta, ...rest } = rawWorld;
      world = {
        ...(prev?.world ?? {}),
        ...rest,
        ...(stationMarkets ? { stationMarkets } : {}),
        ...(chatMessagesBySession ? { chatMessagesBySession } : {}),
      };
    }
    if (!fleet || !world) {
      this.stateCache = undefined;
      return this.request<StateSnapshot>("GET", "/api/v1/state", undefined, options);
    }
    const next = {
      versions: raw["versions"],
      fleet,
      world,
      catalog,
    } as unknown as StateSnapshot;
    this.stateCache = next;
    return next;
  }

  async bot(selector: string, _options?: RequestOptions): Promise<PrayerBotLike> {
    const botId = selector;
    return {
      id: botId,
      startActions: async (
        actions: PrayerAction | readonly PrayerAction[],
        reqOpts?: RequestOptions,
      ): Promise<PrayerActionRunLike> => {
        const list = Array.isArray(actions) ? actions : [actions];
        const initial = await this.request<ActionRunResponse>(
          "POST",
          `/api/v1/bots/${encodeURIComponent(botId)}/action-runs`,
          { actions: list },
          reqOpts,
        );
        return this.makeRunHandle(botId, initial);
      },
      halt: async (reason?: string, reqOpts?: RequestOptions): Promise<void> => {
        await this.request(
          "POST",
          `/api/v1/bots/${encodeURIComponent(botId)}/halt`,
          reason ? { reason } : {},
          reqOpts,
        );
      },
      normalQueue: (reqOpts?: RequestOptions) =>
        this.advanced.api.getBotNormalQueue(botId, reqOpts),
    };
  }

  async route(
    from: string,
    to: string,
    opts?: { safe?: boolean },
    reqOpts?: RequestOptions,
  ): Promise<RouteSelection | null> {
    const [first] = await this.routes([{ from, to }], opts, reqOpts);
    return first ?? null;
  }

  async routes(
    pairs: readonly { from: string; to: string }[],
    opts?: { safe?: boolean },
    reqOpts?: RequestOptions,
  ): Promise<Array<RouteSelection | null>> {
    if (pairs.length === 0) return [];
    const res = await this.request<{ routes?: Array<RouteSelection | null> } | Array<RouteSelection | null>>(
      "POST",
      "/api/v1/routes",
      { pairs, safe: opts?.safe ?? true },
      reqOpts,
    );
    return Array.isArray(res) ? res : (res.routes ?? pairs.map(() => null));
  }

  async quoteFuelRoutes(
    pilot: string,
    lanes: readonly { from: string; to: string }[],
    reqOpts?: RequestOptions,
  ): Promise<Array<FuelQuote | null>> {
    if (lanes.length === 0) return [];
    const res = await this.request<{ quotes?: Array<FuelQuote | null> } | Array<FuelQuote | null>>(
      "POST",
      "/api/v1/routes/fuel",
      { pilot, lanes },
      reqOpts,
    );
    return Array.isArray(res) ? res : (res.quotes ?? lanes.map(() => null));
  }

  private makeRunHandle(botId: string, initial: ActionRunResponse): PrayerActionRunLike {
    let latest = initial;
    return {
      id: initial.runId,
      get snapshot() {
        return latest;
      },
      wait: async (opts?: RequestOptions & { pollMs?: number }): Promise<ActionRunResponse> => {
        const pollMs = opts?.pollMs ?? 250;
        while (latest.status === "running") {
          if (opts?.signal?.aborted) {
            const abortErr = new Error("Aborted while waiting for Prayer action run");
            abortErr.name = "AbortError";
            throw abortErr;
          }
          await abortableSleep(pollMs, opts?.signal);
          latest = await this.request<ActionRunResponse>(
            "GET",
            `/api/v1/bots/${encodeURIComponent(botId)}/action-runs/${encodeURIComponent(initial.runId)}`,
            undefined,
            opts,
          );
        }
        return latest;
      },
      cancel: async (reason?: string, opts?: RequestOptions): Promise<ActionRunResponse> => {
        latest = await this.request<ActionRunResponse>(
          "POST",
          `/api/v1/bots/${encodeURIComponent(botId)}/action-runs/${encodeURIComponent(initial.runId)}/cancel`,
          reason ? { reason } : {},
          opts,
        );
        return latest;
      },
    };
  }

  private async request<T>(
    method: string,
    path: string,
    body?: unknown,
    options?: RequestOptions,
  ): Promise<T> {
    const url = `${this.baseUrl}${path}`;
    const headers: Record<string, string> = { Accept: "application/json" };
    if (this.token) headers["Authorization"] = `Bearer ${this.token}`;
    if (body !== undefined) headers["Content-Type"] = "application/json";

    const res = await this.fetchImpl(url, {
      method,
      headers,
      ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
      ...(options?.signal ? { signal: options.signal } : {}),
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
      const obj = (parsed && typeof parsed === "object" ? parsed : {}) as {
        code?: string;
        error?: string;
        message?: string;
      };
      throw new HttpPrayerError(
        obj.message ?? `Prayer HTTP ${res.status} ${res.statusText}`,
        res.status,
        obj.code ?? obj.error,
      );
    }

    return parsed as T;
  }
}
