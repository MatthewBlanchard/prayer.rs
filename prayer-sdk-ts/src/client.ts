import type { FleetFuelReadings, FuelQuoteList, Action, ActionRunResponse, BotSummary, FleetEntry, FleetSnapshot, QueueLane, QueueResponse, RouteQuery, RouteSelection as CachedRouteSelection, StateVersions, V1FleetDelta, WorldState } from "./generated/types.js";
import type { StateSnapshot, WorldStateUpdate } from "./conveniences.js";
import { PrayerTimeoutError, PrayerAbortError, PrayerCompatibilityError, PrayerConnectionError, PrayerApiError } from "./errors.js";
import { Transport, type RequestOptions, type TransportOptions } from "./transport.js";
import { PrayerApi } from "./generated/api.js";

const waitCapable = new WeakSet<PrayerApi>();
export type SubmitOptions = RequestOptions;
export interface ExecuteOptions extends SubmitOptions { pollMs?: number }
export interface WaitOptions<T> extends RequestOptions { pollMs?: number; onStatus?: (status: T) => void | Promise<void> }
export type ActionInput = Action | readonly Action[];
export interface PrayerAdvanced { readonly api: PrayerApi }
export interface RouteOptions { safe?: boolean; wormholes?: boolean }
export type RouteRequest = RouteQuery;
export type AuthoritativeRoute = CachedRouteSelection;
export interface Readiness { ready: boolean; revision: { name: string; generation: number; owner: string; schema: number }; failed: boolean }

// The caller captures one immutable request. Never wrap registration, cancellation, or an upstream command in this recovery policy.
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
  /** Galaxy freight is paginated, not pushed. Follow the newest page every
   * ten seconds and periodically reconcile removals across older pages. */
  async *watchFreight(botId: string, options: RequestOptions = {}) {
    let last = 1, reconcileAt = 0;
    const listings = new Map<string, import("./generated/types.js").ShippingListing>();
    for (;;) {
      const started = Date.now(), full = started >= reconcileAt;
      let page = full ? 1 : last;
      const visited = new Set<number>();
      const rows = new Map<string, import("./generated/types.js").ShippingListing>();
      let total = 0;
      for (;;) {
        if (visited.has(page)) break;
        visited.add(page);
        const batch = await recover(() => this.api.freightPage({ botId, page }, options), options);
        if (batch.page !== page || batch.per_page !== 50 || batch.total < 0)
          throw new PrayerCompatibilityError("Unexpected freight pagination");
        total = batch.total;
        last = Math.max(1, Math.ceil(total / 50));
        for (const row of batch.shipments) rows.set(row.contract.id, row);
        if (page === last || (full && page > last)) break;
        if (page > last) page = last;
        else page++;
        // A moving board can shift across a page boundary during a read.
        if (!full && Date.now() - started > 5000) break;
      }
      const added = [...rows.values()].filter(row => !listings.has(row.contract.id));
      if (full || !total) {
        listings.clear();
        reconcileAt = started + 90_000;
      }
      for (const [id, row] of rows) listings.set(id, row);
      yield { shipments: [...listings.values()], added, total, full };
      await delay(Math.max(1000, started + 10_000 - Date.now()), options.signal);
    }
  }
  passengerBoard(botId: string, stationId: string, options?: RequestOptions) {
    return this.api.passengerBoard({ botId, stationId }, options);
  }
  private constructor(options: TransportOptions) { this.transport = new Transport(options); this.advanced = Object.freeze({ api: new PrayerApi(this.transport) }); }
  /** Follow public books on this bot's existing socket. Replace each returned
   * book in full and discard previous books when the epoch changes. */
  async *watchMarkets(botId: string, stations: readonly string[], options: RequestOptions = {}) {
    const baseIds = [...new Set(stations)];
    let epoch = "", cursor = 0;
    for (;;) {
      const request = { botId, baseIds, epoch, cursor, waitMs: 5000 };
      let feed: import("./generated/types.js").MarketFeed;
      try {
        feed = await recover(() => this.api.marketFeed(request, options), options);
      } catch (error) {
        if (!options.followRecovery || !(error instanceof PrayerApiError) ||
          !["market_owner_unavailable", "upstream_unavailable"].includes(error.code)) throw error;
        await delay(Math.max(error.retryAfterMs ?? 0, 2000), options.signal);
        continue;
      }
      epoch = feed.epoch;
      cursor = feed.cursor;
      yield feed;
      if (feed.pending) await delay(510, options.signal);
    }
  }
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
    if (meta.capabilities?.includes("action_wait")) waitCapable.add(prayer.api);
    return prayer;
  }
  async readiness(options?: RequestOptions): Promise<Readiness> { return this.transport.request<Readiness>("ready", {}, options); }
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
    return (await this.api.selectRoutes({ routes: [...routes], safe: options.safe ?? true, ...(options.wormholes ? { wormholes: true } : {}) }, requestOptions)).routes;
  }
  fleetFuel(options?: RequestOptions): Promise<FleetFuelReadings> { return this.api.getFleetFuel(options); }
  quoteFuelRoutes(pilot: string, lanes: readonly RouteRequest[], options?: RequestOptions & { wormholes?: boolean }): Promise<FuelQuoteList> {
    return this.api.quoteFuelRoutes({ pilot, lanes: [...lanes], ...(options?.wormholes ? { wormholes: true } : {}) }, options);
  }
  private stateTail: Promise<void> = Promise.resolve();
  async state(options?: RequestOptions): Promise<StateSnapshot> {
    const next = this.stateTail.then(() => this.loadState(options));
    this.stateTail = next.then(() => undefined, () => undefined);
    return next;
  }
  private async loadState(options?: RequestOptions): Promise<StateSnapshot> {
    const v = this.stateCache?.versions;
    const response = await this.api.getState(v && {
      fleetVersion: v.fleet, worldVersion: v.world, mapVersion: v.map, resourcesVersion: v.resources,
      wildlifeVersion: v.wildlife, marketsVersion: v.markets, storageVersion: v.storage, facilitiesVersion: v.facilities,
      observationsVersion: v.observations, communicationsVersion: v.communications, factionsVersion: v.factions, catalogVersion: v.catalog,
      fleetDelta: true, chatDelta: true, mapDelta: true,
    }, options);
    let fleet: FleetSnapshot | undefined;
    let world: WorldState | undefined;
    try {
      fleet = applyFleetUpdate(this.stateCache?.fleet, v?.fleet, response.fleet, response.fleetDelta);
      world = response.world ? applyWorldUpdate(this.stateCache?.world, v, response.world) : this.stateCache?.world;
    } catch (error) {
      const hasDelta = Boolean(response.world?.mapDelta || response.fleetDelta || response.world?.stationMarketDelta || response.world?.chatMessagesDelta);
      if (!(error instanceof PrayerCompatibilityError) || !hasDelta) throw error;
      const r = await this.api.getState({}, options);
      if (!r.fleet || !r.world || !r.catalog) throw error;
      return this.stateCache = freezeSnapshot({ versions: r.versions, fleet: r.fleet, world: applyWorldUpdate(undefined, undefined, r.world), catalog: r.catalog });
    }
    const catalog = response.catalog ?? this.stateCache?.catalog;
    if (!fleet || !world || !catalog) throw new PrayerCompatibilityError("Prayer API returned an incomplete initial state snapshot");
    return this.stateCache = freezeSnapshot({ versions: response.versions, fleet, world, catalog });
  }
  async bot(selector: string, options?: RequestOptions): Promise<Bot> {
    return new Bot(this.api, await recover(() => this.api.getBot(selector, options), options), (o) => this.state(o));
  }
}

const WORLD_REQUIRED = [
  "map", "resources", "wildlife", "stationMarkets", "storageByPlayer", "factionStorageByFactionPoi",
  "facilitiesByPoi", "ownedFacilitiesByPlayer", "ownedFacilitiesByFaction", "stationPassengers",
  "salvageByPoi", "agentSightings", "chatMessagesBySession", "factionBySession", "updatedAtUtc",
] as const;

function applyFleetUpdate(
  previous: FleetSnapshot | undefined,
  previousFleetVersion: number | undefined,
  fleet: FleetSnapshot | null | undefined,
  delta: V1FleetDelta | null | undefined,
): FleetSnapshot | undefined {
  if (fleet) return fleet;
  if (delta) {
    if (!previous) throw new PrayerCompatibilityError("Prayer API returned a fleet delta without a cached base snapshot");
    if (delta.baseVersion !== previousFleetVersion) {
      throw new PrayerCompatibilityError(`Prayer API fleet delta base ${delta.baseVersion} does not match cached fleet ${previousFleetVersion}`);
    }
    const bots = { ...previous.bots, ...delta.upsert };
    for (const botId of delta.remove) delete bots[botId];
    return { bots };
  }
  return previous;
}

function replaceMapRows<T extends { id: string }>(base: T[], changed: T[]): T[] {
  if (!changed.length) return base;
  const changes = new Map(changed.map(row => [row.id, row]));
  if (changes.size !== changed.length) throw new PrayerCompatibilityError("Duplicate map update");
  let count = 0;
  const next = base.map(row => {
    const replacement = changes.get(row.id);
    if (replacement) count++;
    return replacement ?? row;
  });
  if (count !== changed.length) throw new PrayerCompatibilityError("Unknown map update");
  return next;
}

function applyWorldUpdate(previous: WorldState | undefined, previousVersions: StateVersions | undefined, update: WorldStateUpdate): WorldState {
  let stationMarkets = update.stationMarkets ?? undefined;
  if (!stationMarkets) {
    if (update.stationMarketDelta) {
      const { baseVersion, upsert, remove } = update.stationMarketDelta;
      if (!previous) throw new PrayerCompatibilityError("Prayer API returned a market delta without a cached base snapshot");
      if (baseVersion !== previousVersions?.markets) throw new PrayerCompatibilityError(`Prayer API market delta base ${baseVersion} does not match cached markets ${previousVersions?.markets}`);
      stationMarkets = { ...previous.stationMarkets, ...upsert };
      for (const stationId of remove) delete stationMarkets[stationId];
    } else stationMarkets = previous?.stationMarkets ?? undefined;
  }
  let chatMessagesBySession = update.chatMessagesBySession ?? undefined;
  if (!chatMessagesBySession) {
    if (update.chatMessagesDelta) {
      const { baseVersion, upsert, remove } = update.chatMessagesDelta;
      if (!previous) throw new PrayerCompatibilityError("Prayer API returned a chat delta without a cached base snapshot");
      if (baseVersion !== previousVersions?.communications) throw new PrayerCompatibilityError(`Prayer API chat delta base ${baseVersion} does not match cached communications ${previousVersions?.communications}`);
      chatMessagesBySession = { ...previous.chatMessagesBySession, ...upsert };
      for (const sessionId of remove) delete chatMessagesBySession[sessionId];
    } else chatMessagesBySession = previous?.chatMessagesBySession ?? undefined;
  }
  const { mapDelta, stationMarketDelta: _mDelta, chatMessagesDelta: _cDelta, ...world } = update;
  if (mapDelta) {
    if (!previous?.map || mapDelta.baseVersion !== previousVersions?.map || world.map)
      throw new PrayerCompatibilityError("Map update base mismatch");
    world.map = {
      systems: replaceMapRows(previous.map.systems, mapDelta.systems),
      knownPois: replaceMapRows(previous.map.knownPois, mapDelta.knownPois),
    };
  }
  const merged = { ...previous, ...world, stationMarkets, chatMessagesBySession };
  if (WORLD_REQUIRED.some((key) => !merged[key])) throw new PrayerCompatibilityError("Prayer API returned an incomplete initial world snapshot");
  return merged as WorldState;
}

function freezeIfObject(value: unknown): void {
  if (value !== null && typeof value === "object" && !Object.isFrozen(value)) Object.freeze(value);
}

function freezeSnapshot(snapshot: StateSnapshot): StateSnapshot {
  freezeIfObject(snapshot.versions);
  freezeIfObject(snapshot.fleet);
  freezeIfObject(snapshot.fleet.bots);
  freezeIfObject(snapshot.world);
  freezeIfObject(snapshot.world.map);
  freezeIfObject(snapshot.world.resources);
  freezeIfObject(snapshot.world.wildlife);
  freezeIfObject(snapshot.world.stationMarkets);
  freezeIfObject(snapshot.world.storageByPlayer);
  freezeIfObject(snapshot.world.factionStorageByFactionPoi);
  freezeIfObject(snapshot.world.facilitiesByPoi);
  freezeIfObject(snapshot.world.ownedFacilitiesByPlayer);
  freezeIfObject(snapshot.world.ownedFacilitiesByFaction);
  freezeIfObject(snapshot.world.stationPassengers);
  freezeIfObject(snapshot.world.salvageByPoi);
  freezeIfObject(snapshot.world.agentSightings);
  freezeIfObject(snapshot.world.chatMessagesBySession);
  freezeIfObject(snapshot.world.factionBySession);
  freezeIfObject(snapshot.catalog);
  return Object.freeze(snapshot);
}

export class Bot {
  constructor(private readonly api: PrayerApi, public readonly summary: BotSummary, private readonly readState: (options?: RequestOptions) => Promise<StateSnapshot>) {}
  get id(): string { return this.summary.botId; }
  async state(options?: RequestOptions): Promise<FleetEntry> {
    const bots = (await this.readState(options)).fleet.bots;
    const entry = bots[this.id] ?? Object.values(bots).find((candidate) => candidate.id === this.id);
    if (!entry) throw new PrayerCompatibilityError(`Bot ${this.id} is missing from the aggregate state snapshot`);
    return entry;
  }
  async queue(options?: RequestOptions): Promise<QueueResponse> { return this.api.getBotQueue(this.id, options); }
  async normalQueue(options?: RequestOptions): Promise<QueueLane> { return this.api.getBotNormalQueue(this.id, options); }
  async halt(reason?: string, options?: RequestOptions): Promise<void> { await this.api.haltBot(this.id, reason ? { reason } : undefined, options); }
  async startActions(actions: ActionInput, options: SubmitOptions = {}): Promise<ActionRun> {
    const body = structuredClone({ actions: Array.isArray(actions) ? [...actions] : [actions as Action] });
    return new ActionRun(this.api, await recover(() => this.api.startActionRun(this.id, body, options), options));
  }
  /** @deprecated Prefer the explicit `startActions` name. */
  async start(actions: ActionInput, options: SubmitOptions = {}): Promise<ActionRun> { return this.startActions(actions, options); }
  async actionRun(runId: string, options?: RequestOptions): Promise<ActionRun> {
    return new ActionRun(this.api, await recover(() => this.api.getActionRun(this.id, runId, options), options));
  }
  async execute(actions: ActionInput, options: ExecuteOptions = {}): Promise<ActionRunResponse> {
    return (await this.startActions(actions, options)).wait(options);
  }
}

abstract class Run<T extends ActionRunResponse> {
  constructor(protected readonly api: PrayerApi, protected current: T) {}
  get id(): string { return this.current.runId; }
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
    let checks = 0;
    while (this.current.status === "running" || (this.progress?.disposition === "reconcile" && (checks < 4 || (options.followRecovery && !!this.progress.transfer)))) {
      await delay(this.progress?.disposition === "reconcile" ? Math.min(15_000, 250 * 2 ** checks++) : options.pollMs ?? 250, options.signal);
      // Keep explicit progress observers, short deadlines and reconciliation
      // on their original cadence. Older servers use ordinary status reads.
      const wait = waitCapable.has(this.api) && !options.onStatus && options.pollMs !== 0 &&
        this.progress?.disposition !== "reconcile" && this.current.status === "running";
      await recover(() => this.status(wait ? { ...options, waitForChange: true } : options), options);
      const revision = JSON.stringify([this.current.status, this.current.runVersion, this.progress]);
      if (revision !== previous) await options.onStatus?.(this.current);
      previous = revision;
    }
    return this.current;
  }
  abstract cancel(reason?: string, options?: RequestOptions): Promise<T>;
}

export class ActionRun extends Run<ActionRunResponse> {
  constructor(api: PrayerApi, snapshot: ActionRunResponse) { super(api, snapshot); }
  get errorMessage(): string | undefined {
    if (this.current.status === "running" || this.current.status === "succeeded") return undefined;
    return "message" in this.current.outcome ? this.current.outcome.message : "reason" in this.current.outcome ? this.current.outcome.reason : undefined;
  }
  async status(options?: RequestOptions): Promise<ActionRunResponse> { return this.current = await this.api.getActionRun(this.current.botId, this.id, options); }
  async cancel(reason?: string, options?: RequestOptions): Promise<ActionRunResponse> { return this.current = await this.api.cancelActionRun(this.current.botId, this.id, reason ? { reason } : undefined, options); }
}

function delay(ms: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) return Promise.reject(signal.reason);
  return new Promise((resolve, reject) => {
    const onAbort = () => { clearTimeout(timer); reject(signal?.reason); };
    const timer = setTimeout(() => { signal?.removeEventListener("abort", onAbort); resolve(); }, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}
