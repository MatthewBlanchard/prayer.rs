import type { GalaxyMap, MapDelta, StateResponse, FleetFuelReadings, FuelQuoteList, Action, ActionRunResponse, BotSummary, FleetEntry, QueueLane, QueueResponse, RouteQuery, RouteSelection as CachedRouteSelection, ScriptRunResponse, WorldState } from "./generated/types.js";
import type { StateSnapshot, WorldStateUpdate } from "./conveniences.js";
import { PrayerTimeoutError, PrayerAbortError, PrayerCompatibilityError, PrayerConnectionError, PrayerApiError } from "./errors.js";
import { Transport, type RequestOptions, type TransportOptions } from "./transport.js";
import { PrayerApi } from "./generated/api.js";

export interface SubmitOptions extends RequestOptions { idempotencyKey?: string }
export interface ExecuteOptions extends SubmitOptions { pollMs?: number }
export interface OverrideOptions extends RequestOptions { returnToOrigin?: boolean }
export interface WaitOptions<T> extends RequestOptions { pollMs?: number; onStatus?: (status: T) => void | Promise<void> }
export type ActionInput = Action | readonly Action[];
export interface PrayerAdvanced { readonly api: PrayerApi }
export interface RouteOptions { safe?: boolean }
export type RouteRequest = RouteQuery;
export type AuthoritativeRoute = CachedRouteSelection;

export interface Readiness { ready: boolean; revision: { name: string; generation: number; owner: string; schema: number }; failed: boolean }

// The caller captures one immutable request. Never wrap registration, overrides,
// cancellation, or an upstream command in this recovery policy.
async function recover<T>(read: () => Promise<T>, options?: RequestOptions): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    try { return await read(); }
    catch (error) {
      const transient = error instanceof PrayerConnectionError || (error instanceof PrayerApiError && error.retryable);
      if (!transient || (attempt >= 5 && !options?.followRecovery)) throw error;
      const hint = error instanceof PrayerApiError ? error.retryAfterMs : undefined;
      await delay(Math.max(hint ?? 0, Math.min(2000, 100 * 2 ** attempt)), options?.signal);
    }
  }
}

export class Prayer {
  private readonly transport: Transport;
  readonly advanced: PrayerAdvanced;
  private get api(): PrayerApi { return this.advanced.api; }
  private stateCache: StateSnapshot | undefined;
  private constructor(options: TransportOptions) { this.transport = new Transport(options); this.advanced = Object.freeze({ api: new PrayerApi(this.transport) }); }
  static async connect(options: TransportOptions): Promise<Prayer> {
    const prayer = new Prayer(options);
    const deadline = AbortSignal.timeout(options.startupTimeoutMs ?? 120_000);
    const signal = options.signal ? AbortSignal.any([deadline, options.signal]) : deadline;
    const meta = await recover(() => prayer.api.getMeta({ signal }), { signal, followRecovery: true }).catch((error: unknown) => {
      if (options.signal?.aborted) throw new PrayerAbortError(options.signal.reason);
      if (deadline.aborted) throw new PrayerTimeoutError(options.startupTimeoutMs ?? 120_000, error);
      throw error;
    });
    if (meta.apiVersion.split(".")[0] !== "1") throw new PrayerCompatibilityError(`Unsupported Prayer API ${meta.apiVersion}`);
    return prayer;
  }
  async lookupRun(botId: string, kind: "actions" | "script", key: string, payload: ActionInput | string, options?: RequestOptions): Promise<string | null> {
    if ((kind === "script") !== (typeof payload === "string")) throw new Error("receipt kind changed");
    const body = JSON.stringify(typeof payload === "string" ? { script: payload } : { actions: Array.isArray(payload) ? payload : [payload] });
    const path = `api/v1/bots/${encodeURIComponent(botId)}/${kind === "actions" ? "action" : "script"}-run-receipt`;
    const receipt = await recover(() => this.transport.request<{ botId: string; runId: string | null; intentVerified: boolean }>(
      path, { method: "QUERY", redirect: "error", headers: { "Idempotency-Key": key }, body }, options), options);
    if (receipt.botId !== botId) throw new Error("receipt identity changed");
    if (receipt.runId === null) return null;
    if (receipt.intentVerified !== true || !receipt.runId) throw new Error("unverified receipt intent");
    return receipt.runId;
  }
  async readiness(options?: RequestOptions): Promise<Readiness> {
    return this.transport.request<Readiness>("ready", {}, options);
  }
  async waitForBot(id: string, options?: RequestOptions): Promise<Bot> {
    for (let attempt = 0; ; attempt++) {
      const summary = await recover(() => this.api.getBot(id, options), options);
      if (summary.connection === "connected") return new Bot(this.api, summary, (o) => this.state(o));
      await delay(Math.min(5000, 250 * 2 ** attempt), options?.signal);
    }
  }
  async bots(options?: RequestOptions): Promise<BotSummary[]> { return recover(() => this.api.listBots(options), options); }
  async route(from: string, to: string, options: RouteOptions = {}, requestOptions?: RequestOptions): Promise<AuthoritativeRoute | null> {
    return (await this.routes([{ from, to }], options, requestOptions))[0] ?? null;
  }
  async routes(routes: readonly RouteRequest[], options: RouteOptions = {}, requestOptions?: RequestOptions): Promise<Array<AuthoritativeRoute | null>> {
    return (await this.api.selectRoutes({ routes: [...routes], safe: options.safe ?? true }, requestOptions)).routes;
  }
  fleetFuel(options?: RequestOptions): Promise<FleetFuelReadings> {
    return this.api.getFleetFuel(options);
  }
  quoteFuelRoutes(pilot: string, lanes: readonly RouteRequest[], options?: RequestOptions): Promise<FuelQuoteList> {
    return this.api.quoteFuelRoutes({ pilot, lanes: [...lanes] }, options);
  }
  private stateTail: Promise<void> = Promise.resolve();
  async state(options?: RequestOptions): Promise<StateSnapshot> {
    const next = this.stateTail.then(() => this.loadState(options));
    this.stateTail = next.then(() => undefined, () => undefined);
    return next;
  }
  private async loadState(options?: RequestOptions): Promise<StateSnapshot> {
    const cached = this.stateCache;
    const versions = cached?.versions;
    const response = await this.api.getState(versions ? {
      keyedDeltas: true, fleetVersion: versions.fleet, worldVersion: versions.world, mapVersion: versions.map,
      resourcesVersion: versions.resources,
      wildlifeVersion: versions.wildlife, marketsVersion: versions.markets,
      storageVersion: versions.storage, facilitiesVersion: versions.facilities,
      observationsVersion: versions.observations, communicationsVersion: versions.communications,
      factionsVersion: versions.factions, catalogVersion: versions.catalog,
    } : { keyedDeltas: true }, options);
    try {
      this.stateCache = deepFreeze(mergeState(cached, response));
    } catch (error) {
      // A delta that does not match the cache means our base is unusable: start over.
      if (!(error instanceof PrayerCompatibilityError) || !cached) throw error;
      this.stateCache = deepFreeze(mergeState(undefined, await this.api.getState({ keyedDeltas: true }, options)));
    }
    return this.stateCache;
  }
  async bot(selector: string, options?: RequestOptions): Promise<Bot> {
    const summary = await recover(()=>this.api.getBot(selector, options), options); return new Bot(this.api, summary, (stateOptions) => this.state(stateOptions));
  }
}

interface KeyedDelta<T> { baseVersion: number; upsert: Record<string, T>; remove: string[] }

function mergeState(cached: StateSnapshot | undefined, response: StateResponse): StateSnapshot {
  const fleet = response.fleet
    ?? (response.fleetDelta ? { bots: applyKeyed(cached?.fleet.bots, cached?.versions.fleet, response.fleetDelta, "fleet") } : cached?.fleet);
  const world = response.world ? applyWorldUpdate(cached?.world, cached?.versions, response.world) : cached?.world;
  const catalog = response.catalog ?? cached?.catalog;
  if (!fleet || !world || !catalog) throw new PrayerCompatibilityError("Prayer API returned an incomplete initial state snapshot");
  return { versions: response.versions, fleet, world, catalog };
}

function applyKeyed<T>(previous: Readonly<Record<string, T>> | null | undefined, previousVersion: number | undefined, delta: KeyedDelta<T>, domain: string): Record<string, T> {
  if (!previous || delta.baseVersion !== previousVersion) {
    throw new PrayerCompatibilityError(`Prayer API ${domain} delta base ${delta.baseVersion} does not match cached ${domain} ${previousVersion}`);
  }
  const next = { ...previous, ...delta.upsert };
  for (const key of delta.remove) delete next[key];
  return next;
}

function mergeById<T extends { id: string }>(items: readonly T[], upsert: readonly T[], remove: readonly string[]): T[] {
  const replaced = new Map(upsert.map((item) => [item.id, item]));
  const gone = new Set(remove);
  const merged = items.filter((item) => !gone.has(item.id)).map((item) => {
    const next = replaced.get(item.id);
    if (!next) return item;
    replaced.delete(item.id);
    return next;
  });
  return [...merged, ...replaced.values()];
}

function applyMapDelta(previous: GalaxyMap | null | undefined, previousVersion: number | undefined, delta: MapDelta): GalaxyMap {
  if (!previous || delta.baseVersion !== previousVersion) {
    throw new PrayerCompatibilityError(`Prayer API map delta base ${delta.baseVersion} does not match cached map ${previousVersion}`);
  }
  return {
    ...previous,
    systems: mergeById(previous.systems, delta.systems, delta.removeSystems),
    knownPois: mergeById(previous.knownPois, delta.knownPois, delta.removeKnownPois),
  };
}

function applyWorldUpdate(previous: WorldState | undefined, versions: StateSnapshot["versions"] | undefined, update: WorldStateUpdate): WorldState {
  const { stationMarketDelta, mapDelta, facilitiesByPoiDelta, chatMessagesBySessionDelta, factionBySessionDelta, ...world } = update;
  const merged: Partial<WorldState> = { ...previous, ...world };
  if (stationMarketDelta) merged.stationMarkets = applyKeyed(previous?.stationMarkets, versions?.markets, stationMarketDelta, "market");
  if (mapDelta) merged.map = applyMapDelta(previous?.map, versions?.map, mapDelta);
  if (facilitiesByPoiDelta) merged.facilitiesByPoi = applyKeyed(previous?.facilitiesByPoi, versions?.facilities, facilitiesByPoiDelta, "facilities");
  if (chatMessagesBySessionDelta) merged.chatMessagesBySession = applyKeyed(previous?.chatMessagesBySession, versions?.communications, chatMessagesBySessionDelta, "communications");
  if (factionBySessionDelta) merged.factionBySession = applyKeyed(previous?.factionBySession, versions?.factions, factionBySessionDelta, "factions");
  if (!merged.map || !merged.resources || !merged.wildlife || !merged.stationMarkets || !merged.storageByPlayer || !merged.factionStorageByFactionPoi || !merged.facilitiesByPoi || !merged.ownedFacilitiesByPlayer || !merged.ownedFacilitiesByFaction || !merged.stationPassengers || !merged.salvageByPoi || !merged.agentSightings || !merged.chatMessagesBySession || !merged.factionBySession || !merged.updatedAtUtc) {
    throw new PrayerCompatibilityError("Prayer API returned an incomplete initial world snapshot");
  }
  return merged as WorldState;
}

function deepFreeze<T>(value: T): T {
  if (value === null || typeof value !== "object" || Object.isFrozen(value)) return value;
  for (const child of Object.values(value)) deepFreeze(child);
  return Object.freeze(value);
}

export class Bot {
  constructor(private readonly api: PrayerApi, public readonly summary: BotSummary, private readonly readState: (options?: RequestOptions) => Promise<StateSnapshot>) {}
  get id(): string { return this.summary.botId; }
  async state(options?: RequestOptions): Promise<FleetEntry> {
    const fleet = (await this.readState(options)).fleet;
    const entry = fleet.bots[this.id] ?? Object.values(fleet.bots).find((candidate) => candidate.id === this.id);
    if (!entry) throw new PrayerCompatibilityError(`Bot ${this.id} is missing from the aggregate state snapshot`);
    return entry;
  }
  async queue(options?: RequestOptions): Promise<QueueResponse> { return this.api.getBotQueue(this.id, options); }
  async normalQueue(options?: RequestOptions): Promise<QueueLane> { return this.api.getBotNormalQueue(this.id, options); }
  async overrideQueue(options?: RequestOptions): Promise<QueueLane> { return this.api.getBotOverrideQueue(this.id, options); }
  async halt(reason?: string, options?: RequestOptions): Promise<void> { await this.api.haltBot(this.id, reason ? { reason } : undefined, options); }
  async startActions(actions: ActionInput, options: SubmitOptions = {}): Promise<ActionRun> {
    const idempotencyKey = effectiveIdempotencyKey(options.idempotencyKey);
    const body = structuredClone({ actions: Array.isArray(actions) ? [...actions] : [actions as Action] });
    const response = await recover(() => this.api.startActionRun(this.id, body, idempotencyKey, options), options);
    return new ActionRun(this.api, response, idempotencyKey);
  }
  async reattachActions(key: string, actions: ActionInput, options?: RequestOptions): Promise<ActionRun> {
    return this.startActions(actions, { ...options, idempotencyKey: key });
  }
  async reattachScript(key: string, script: string, options?: RequestOptions): Promise<ScriptRun> {
    return this.startScript(script, { ...options, idempotencyKey: key });
  }
  /** @deprecated Prefer the explicit `startActions` name. */
  async start(actions: ActionInput, options: SubmitOptions = {}): Promise<ActionRun> { return this.startActions(actions, options); }
  async actionRun(runId: string, options?: RequestOptions): Promise<ActionRun> {
    return new ActionRun(this.api, await recover(()=>this.api.getActionRun(this.id, runId, options),options));
  }
  async execute(actions: ActionInput, options: ExecuteOptions = {}): Promise<ActionRunResponse> {
    return (await this.startActions(actions, options)).wait(options);
  }
  async executeActionOverride(actions: ActionInput, options: OverrideOptions = {}): Promise<void> {
    await this.api.executeActionOverride(this.id, {
      actions: Array.isArray(actions) ? [...actions] : [actions as Action],
      returnToOrigin: options.returnToOrigin ?? false,
    }, options);
  }
  async executeScriptOverride(script: string, options: OverrideOptions = {}): Promise<void> {
    await this.api.executeScriptOverride(this.id, {
      script,
      returnToOrigin: options.returnToOrigin ?? false,
    }, options);
  }
  async startScript(script: string, options: SubmitOptions = {}): Promise<ScriptRun> {
    const idempotencyKey = effectiveIdempotencyKey(options.idempotencyKey);
    const response = await recover(() => this.api.startScriptRun(this.id, { script }, idempotencyKey, options), options);
    return new ScriptRun(this.api, response, idempotencyKey);
  }
  async scriptRun(runId: string, options?: RequestOptions): Promise<ScriptRun> {
    return new ScriptRun(this.api, await recover(()=>this.api.getScriptRun(this.id, runId, options),options));
  }
}

abstract class Run<T extends ActionRunResponse | ScriptRunResponse> {
  constructor(protected readonly api: PrayerApi, protected current: T, private readonly kind: "action-runs" | "script-runs", public readonly idempotencyKey?: string) {}
  get id(): string { return this.current.runId; } get prayerlang(): string { return this.current.prayerlang; }
  get snapshot(): T { return this.current; }
  get isTerminal(): boolean { return this.current.status !== "running"; }
  get succeeded(): boolean { return this.current.status === "succeeded"; }
  get cancellationKind(): "cancelled" | "halted" | undefined {
    return this.current.status === "cancelled" || this.current.status === "halted" ? this.current.status : undefined;
  }
  abstract get errorMessage(): string | undefined;
  abstract status(options?: RequestOptions): Promise<T>;
  get progress() { return this.current.progress; }
  async wait(options: WaitOptions<T> = {}): Promise<T> {
    let previous: string | undefined;
    let checks=0;
    while (this.current.status === "running" || (this.progress?.disposition === "reconcile" && (checks < 4 || (options.followRecovery && !!this.progress.transfer)))) {
      const interval = this.progress?.disposition === "reconcile" ? Math.min(15_000, 250 * 2 ** checks++) : options.pollMs ?? 250;
      await delay(interval, options.signal);
      await recover(() => this.status(options), options);
      const revision = JSON.stringify([this.current.status, this.current.runVersion, this.progress]);
      if (revision !== previous) await options.onStatus?.(this.current);
      previous = revision;
    }
    return this.current;
  }
  abstract cancel(reason?: string, options?: RequestOptions): Promise<T>;
}
export class ActionRun extends Run<ActionRunResponse> {
  constructor(api: PrayerApi, snapshot: ActionRunResponse, idempotencyKey?: string) { super(api, snapshot, "action-runs", idempotencyKey); }
  get errorMessage(): string | undefined {
    if (this.current.status === "running" || this.current.status === "succeeded") return undefined;
    return "message" in this.current.outcome ? this.current.outcome.message : "reason" in this.current.outcome ? this.current.outcome.reason : undefined;
  }
  async status(options?: RequestOptions): Promise<ActionRunResponse> { return this.current = await this.api.getActionRun(this.current.botId, this.id, options); }
  async cancel(reason?: string, options?: RequestOptions): Promise<ActionRunResponse> { return this.current = await this.api.cancelActionRun(this.current.botId, this.id, reason ? { reason } : undefined, options); }
}
export class ScriptRun extends Run<ScriptRunResponse> {
  constructor(api: PrayerApi, snapshot: ScriptRunResponse, idempotencyKey?: string) { super(api, snapshot, "script-runs", idempotencyKey); }
  get errorMessage(): string | undefined {
    if (this.current.status === "running" || this.current.status === "succeeded") return undefined;
    return this.current.outcome.status === "error" ? this.current.outcome.message : this.current.outcome.message ?? undefined;
  }
  async status(options?: RequestOptions): Promise<ScriptRunResponse> { return this.current = await this.api.getScriptRun(this.current.botId, this.id, options); }
  async cancel(reason?: string, options?: RequestOptions): Promise<ScriptRunResponse> { return this.current = await this.api.cancelScriptRun(this.current.botId, this.id, reason ? { reason } : undefined, options); }
}
function effectiveIdempotencyKey(value?: string): string {
  if (value === undefined) return crypto.randomUUID();
  const key = value.trim();
  if (!key) throw new TypeError("idempotencyKey must not be blank");
  if (key.length > 255) throw new TypeError("idempotencyKey must be at most 255 characters");
  return key;
}
function delay(ms: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) return Promise.reject(signal.reason);
  return new Promise((resolve, reject) => {
    const onAbort = () => {
      clearTimeout(timer);
      reject(signal?.reason);
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}
