/**
 * Live state and roster projection over stateless Prayer (@prayer/sdk).
 *
 * Replaces cahaseler/setpoint's @spacemolt/lib WebSocket manager and SQLite
 * mirror. Prayer owns the live game sessions and world knowledge cache;
 * Setpoint projects every bot, storage, market, facility, and route query
 * directly from live `prayer.state()` / `prayer.bots()`.
 */

import type {
  BotSummary,
  FleetEntry,
  FuelQuote,
  KnownPoi,
  PrayerBotLike,
  PrayerClientLike,
  QueueLane,
  RequestOptions,
  RouteSelection,
  StateSnapshot,
  StationMarketData,
  SystemNode,
} from "./types.js";

export interface ResolvedBot {
  botId: string;
  username: string;
  connection: string;
  connected: boolean;
  entry: FleetEntry | null;
}

export class AccountNotFoundError extends Error {
  constructor(selector: string) {
    super(`Account not found in Prayer roster: ${selector}`);
    this.name = "AccountNotFoundError";
  }
}

export class PrayerAccountManager {
  private lastSnapshot: StateSnapshot | null = null;
  private lastBots: BotSummary[] = [];

  private readonly prayer: PrayerClientLike;

  constructor(prayer: PrayerClientLike) {
    this.prayer = prayer;
  }

  get client(): PrayerClientLike {
    return this.prayer;
  }

  /** Fetch a fresh full state snapshot from Prayer. */
  async refreshState(options?: RequestOptions): Promise<StateSnapshot> {
    const snap = await this.prayer.state(options);
    this.lastSnapshot = snap;
    return snap;
  }

  /** Return the most recently fetched snapshot, fetching live if none cached yet. */
  async getSnapshot(options?: RequestOptions & { force?: boolean }): Promise<StateSnapshot> {
    if (options?.force || !this.lastSnapshot) {
      return this.refreshState(options);
    }
    return this.lastSnapshot;
  }

  /** List bots from Prayer's live roster. */
  async listBots(options?: RequestOptions): Promise<BotSummary[]> {
    const bots = await this.prayer.bots(options);
    this.lastBots = bots;
    return bots;
  }

  /**
   * Resolve a bot by botId or username (case-insensitive) against live Prayer
   * state and roster.
   */
  async resolveBot(
    selector: string,
    options?: RequestOptions & { force?: boolean },
  ): Promise<ResolvedBot> {
    const trimmed = selector.trim();
    const lower = trimmed.toLowerCase();
    const snap = await this.getSnapshot({ ...options, force: options?.force ?? true });
    const bots = snap.fleet.bots;

    const direct = bots[trimmed];
    if (direct) {
      return this.toResolvedBot(trimmed, direct);
    }

    for (const [id, entry] of Object.entries(bots)) {
      const uname = (entry.username ?? entry.state.player.username ?? "").toLowerCase();
      if (id.toLowerCase() === lower || (uname && uname === lower)) {
        return this.toResolvedBot(id, entry);
      }
    }

    // Fallback to roster list (bot may exist before first state observation).
    const roster = await this.listBots(options);
    const match = roster.find(
      (b) => b.botId.toLowerCase() === lower || (b.name ?? "").toLowerCase() === lower,
    );
    if (match) {
      const entry = bots[match.botId] ?? null;
      return {
        botId: match.botId,
        username: match.name ?? entry?.username ?? match.botId,
        connection: match.connection,
        connected: isConnectedStatus(match.connection),
        entry,
      };
    }

    throw new AccountNotFoundError(selector);
  }

  async getBotHandle(botId: string, options?: RequestOptions): Promise<PrayerBotLike> {
    return this.prayer.bot(botId, options);
  }

  async getNormalQueue(botId: string, options?: RequestOptions): Promise<QueueLane | null> {
    const api = this.prayer.advanced?.api;
    if (typeof api?.getBotNormalQueue === "function") {
      return api.getBotNormalQueue(botId, options);
    }
    try {
      const handle = await this.prayer.bot(botId, options);
      if (typeof handle.normalQueue === "function") {
        return handle.normalQueue(options);
      }
    } catch {
      return null;
    }
    return null;
  }

  async isLaneIdle(botId: string, options?: RequestOptions): Promise<boolean> {
    const lane = await this.getNormalQueue(botId, options);
    if (!lane) return true;
    return !lane.active && lane.pendingActions === 0;
  }

  async route(
    from: string,
    to: string,
    opts?: { safe?: boolean },
    reqOpts?: RequestOptions,
  ): Promise<RouteSelection | null> {
    if (typeof this.prayer.route === "function") {
      return this.prayer.route(from, to, opts, reqOpts);
    }
    if (typeof this.prayer.routes === "function") {
      const [first] = await this.prayer.routes([{ from, to }], opts, reqOpts);
      return first ?? null;
    }
    return null;
  }

  async routes(
    pairs: readonly { from: string; to: string }[],
    opts?: { safe?: boolean },
    reqOpts?: RequestOptions,
  ): Promise<Array<RouteSelection | null>> {
    if (pairs.length === 0) return [];
    if (typeof this.prayer.routes === "function") {
      return this.prayer.routes(pairs, opts, reqOpts);
    }
    return Promise.all(pairs.map((p) => this.route(p.from, p.to, opts, reqOpts)));
  }

  hasFuelRouteQuoter(): boolean {
    return (
      typeof this.prayer.quoteFuelRoutes === "function" ||
      typeof this.prayer.advanced?.api?.quoteFuelRoutes === "function"
    );
  }

  async quoteFuelRoutes(
    pilot: string,
    lanes: readonly { from: string; to: string }[],
    reqOpts?: RequestOptions,
  ): Promise<Array<FuelQuote | null>> {
    if (lanes.length === 0) return [];
    if (typeof this.prayer.quoteFuelRoutes === "function") {
      return this.prayer.quoteFuelRoutes(pilot, lanes, reqOpts);
    }
    if (typeof this.prayer.advanced?.api?.quoteFuelRoutes === "function") {
      return this.prayer.advanced.api.quoteFuelRoutes({ pilot, lanes }, reqOpts);
    }
    return lanes.map(() => null);
  }

  /**
   * Look up the cached personal storage map for a bot at a station/POI/base.
   * Returns `null` when Prayer's snapshot has no storage observation for this
   * bot/location (distinct from `{}` when explicitly observed as empty).
   * Checks `botId`, `player.id`, and `username` keys for compatibility with
   * Prayer's `storageByPlayer` indexing.
   */
  getPersonalStorageSnapshot(
    snap: StateSnapshot,
    botId: string,
    locationKey: string,
  ): Record<string, number> | null {
    const entry = snap.fleet.bots[botId];
    const keys: string[] = [botId];
    const playerId = entry?.state.player.id;
    if (playerId && !keys.includes(playerId)) keys.push(playerId);
    const username = entry?.username ?? entry?.state.player.username;
    if (username && !keys.includes(username)) keys.push(username);

    const poi = this.findPoiForLocation(snap, locationKey);
    for (const k of keys) {
      const byLoc = snap.world.storageByPlayer[k];
      if (!byLoc) continue;
      if (byLoc[locationKey]) return byLoc[locationKey];
      if (poi?.id && byLoc[poi.id]) return byLoc[poi.id]!;
      if (poi?.baseId && byLoc[poi.baseId]) return byLoc[poi.baseId]!;
    }
    return null;
  }

  /** Project personal storage map (itemId -> qty) for a bot at a station/POI/base. */
  getPersonalStorage(snap: StateSnapshot, botId: string, locationKey: string): Record<string, number> {
    return this.getPersonalStorageSnapshot(snap, botId, locationKey) ?? {};
  }

  /**
   * Look up the cached faction storage map for a bot's faction at a station/POI/base.
   * Returns `null` when Prayer's snapshot has no storage observation for this location.
   */
  getFactionStorageSnapshot(
    snap: StateSnapshot,
    botId: string,
    locationKey: string,
  ): Record<string, number> | null {
    const entry = snap.fleet.bots[botId];
    const factionId = entry?.state.player.faction_id ?? snap.world.factionBySession[botId]?.id;
    if (!factionId) return null;
    const byLoc = snap.world.factionStorageByFactionPoi[factionId];
    if (!byLoc) return null;
    if (byLoc[locationKey]) return byLoc[locationKey];
    const poi = this.findPoiForLocation(snap, locationKey);
    if (poi?.id && byLoc[poi.id]) return byLoc[poi.id]!;
    if (poi?.baseId && byLoc[poi.baseId]) return byLoc[poi.baseId]!;
    return null;
  }

  /** Project faction storage map (itemId -> qty) for a bot's faction at a station/POI/base. */
  getFactionStorage(snap: StateSnapshot, botId: string, locationKey: string): Record<string, number> {
    return this.getFactionStorageSnapshot(snap, botId, locationKey) ?? {};
  }

  /** Project faction treasury balance for a bot, if known. */
  getFactionTreasury(snap: StateSnapshot, botId: string): number | null {
    const direct = snap.world.factionBySession[botId]?.treasury;
    if (typeof direct === "number" && Number.isFinite(direct)) return direct;
    const factionId = snap.fleet.bots[botId]?.state.player.faction_id;
    if (!factionId) return null;
    for (const f of Object.values(snap.world.factionBySession)) {
      if (f.id === factionId && typeof f.treasury === "number" && Number.isFinite(f.treasury)) {
        return f.treasury;
      }
    }
    return null;
  }

  /** Project station market book by baseId or poiId. */
  getStationMarket(snap: StateSnapshot, baseOrPoiId: string): StationMarketData | null {
    if (snap.world.stationMarkets[baseOrPoiId]) {
      return snap.world.stationMarkets[baseOrPoiId];
    }
    const poi = this.findPoiForLocation(snap, baseOrPoiId);
    if (poi?.baseId) {
      const m = snap.world.stationMarkets[poi.baseId];
      if (m) return m;
    }
    if (poi?.id) {
      const m = snap.world.stationMarkets[poi.id];
      if (m) return m;
    }
    return null;
  }

  /** Find a known POI matching either poiId or baseId. */
  findPoiForLocation(snap: StateSnapshot, baseOrPoiId: string): KnownPoi | undefined {
    return snap.world.map?.knownPois.find(
      (p) => p.id === baseOrPoiId || p.baseId === baseOrPoiId,
    );
  }

  /** Project system node and POIs for a systemId. */
  getSystemView(
    snap: StateSnapshot,
    systemId: string,
  ): { system: SystemNode | null; pois: KnownPoi[] } {
    const map = snap.world.map;
    if (!map) return { system: null, pois: [] };
    const system = map.systems.find((s) => s.id === systemId) ?? null;
    const pois = map.knownPois.filter((p) => p.systemId === systemId);
    return { system, pois };
  }

  /** Snapshot of last known roster summaries. */
  getCachedRoster(): readonly BotSummary[] {
    return this.lastBots;
  }

  private toResolvedBot(botId: string, entry: FleetEntry): ResolvedBot {
    return {
      botId,
      username: entry.username ?? entry.state.player.username ?? botId,
      connection: entry.connection,
      connected: isConnectedStatus(entry.connection),
      entry,
    };
  }
}

export function isConnectedStatus(connection: string | undefined | null): boolean {
  if (!connection) return true;
  const norm = String(connection).toLowerCase();
  return norm === "connected" || norm === "ready" || norm === "online";
}
