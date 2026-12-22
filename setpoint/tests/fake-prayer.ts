/**
 * Deterministic in-memory fake stateless Prayer client for Setpoint tests.
 * Simulates live BotState mutations, storage, markets, facilities, routes,
 * restarts (`404 run_not_found`), `disposition: "reconcile"`, `409 lane_busy`,
 * and aborts/halts.
 */

import type {
  ActionRunResponse,
  BotSummary,
  FleetEntry,
  KnownPoi,
  PrayerAction,
  PrayerActionRunLike,
  PrayerBotLike,
  PrayerClientLike,
  QueueLane,
  RequestOptions,
  RouteSelection,
  StateSnapshot,
  SystemNode,
} from "../src/prayer/types.js";

export type FaultMode =
  | { kind: "none" }
  | { kind: "run_not_found"; applyBeforeFail?: boolean }
  | { kind: "reconcile"; applyBeforeFail?: boolean; status?: "failed" | "succeeded" }
  | { kind: "lane_busy" }
  | { kind: "transient_start"; applyBeforeFail?: boolean }
  | { kind: "delay"; ms: number }
  | { kind: "fail"; message: string };

export interface DispatchedBatch {
  botId: string;
  actions: PrayerAction[];
  at: number;
}

export class FakePrayerClient implements PrayerClientLike {
  snapshot: StateSnapshot;
  dispatched: DispatchedBatch[] = [];
  halts: Array<{ botId: string; reason?: string }> = [];
  cancels: Array<{ botId: string; runId: string; reason?: string }> = [];
  routeTable = new Map<string, RouteSelection>();
  laneBusy = new Set<string>();
  nextFaults = new Map<string, FaultMode[]>();
  private runSeq = 0;

  readonly advanced = {
    api: {
      getBotNormalQueue: async (botId: string): Promise<QueueLane> => ({
        active: this.laneBusy.has(botId),
        pendingActions: this.laneBusy.has(botId) ? 1 : 0,
      }),
    },
  };

  constructor(initial?: Partial<StateSnapshot>) {
    const defaultSystems: SystemNode[] = [
      { id: "sol", name: "Sol", connections: ["alpha", "beta"] },
      { id: "alpha", name: "Alpha", connections: ["sol", "gamma"] },
      { id: "beta", name: "Beta", connections: ["sol", "gamma"] },
      { id: "gamma", name: "Gamma", connections: ["alpha", "beta"] },
    ];
    const defaultPois: KnownPoi[] = [
      { id: "sol_earth", systemId: "sol", name: "Earth Station", hasBase: true, baseId: "earth_base" },
      { id: "sol_belt", systemId: "sol", name: "Sol Belt", hasBase: false },
      { id: "alpha_hub", systemId: "alpha", name: "Alpha Hub", hasBase: true, baseId: "alpha_base" },
      { id: "alpha_wreck_poi", systemId: "alpha", name: "Alpha Debris", hasBase: false },
      { id: "beta_hub", systemId: "beta", name: "Beta Hub", hasBase: true, baseId: "beta_base" },
      { id: "gamma_outpost", systemId: "gamma", name: "Gamma Outpost", hasBase: true, baseId: "gamma_base" },
    ];

    this.snapshot = {
      fleet: { bots: initial?.fleet?.bots ?? {} },
      world: {
        map: initial?.world?.map ?? { systems: defaultSystems, knownPois: defaultPois },
        stationMarkets: initial?.world?.stationMarkets ?? {},
        storageByPlayer: initial?.world?.storageByPlayer ?? {},
        factionStorageByFactionPoi: initial?.world?.factionStorageByFactionPoi ?? {},
        facilitiesByPoi: initial?.world?.facilitiesByPoi ?? {},
        factionBySession: initial?.world?.factionBySession ?? {},
        salvageByPoi: initial?.world?.salvageByPoi ?? {},
      },
    };
  }

  addBot(overrides: {
    id: string;
    username?: string;
    connection?: string;
    systemId?: string;
    poiId?: string;
    dockedAt?: string | null;
    credits?: number;
    fuel?: number;
    maxFuel?: number;
    hull?: number;
    maxHull?: number;
    cargo?: Record<string, number>;
    cargoCapacity?: number;
    shipId?: string;
    shipClass?: string;
    installedModules?: string[];
    factionId?: string;
    towingWreckId?: string | null;
    ownBuyOrders?: FleetEntry["state"]["own_buy_orders"];
    ownSellOrders?: FleetEntry["state"]["own_sell_orders"];
    ownedShipDetails?: FleetEntry["state"]["owned_ship_details"];
  }): FleetEntry {
    const cargo = { ...(overrides.cargo ?? {}) };
    const cargoUsed = Object.values(cargo).reduce((s, n) => s + n, 0);
    const entry: FleetEntry = {
      id: overrides.id,
      username: overrides.username ?? overrides.id,
      connection: overrides.connection ?? "Connected",
      version: 1,
      state: {
        cargo,
        cargo_capacity: overrides.cargoCapacity ?? 100,
        cargo_used: cargoUsed,
        fuel: overrides.fuel ?? 100,
        max_fuel: overrides.maxFuel ?? 100,
        installed_modules: [...(overrides.installedModules ?? [])],
        location: {
          system_id: overrides.systemId ?? "sol",
          poi_id: overrides.poiId ?? "sol_earth",
          docked_at: overrides.dockedAt !== undefined ? overrides.dockedAt : "earth_base",
        },
        player: {
          id: overrides.id,
          username: overrides.username ?? overrides.id,
          credits: overrides.credits ?? 10_000,
          faction_id: overrides.factionId ?? "fac_1",
          home_base: null,
          towing_wreck_id: overrides.towingWreckId ?? null,
        },
        ship: {
          id: overrides.shipId ?? `ship_${overrides.id}`,
          class_id: overrides.shipClass ?? "hauler_mk1",
          hull: overrides.hull ?? 100,
          max_hull: overrides.maxHull ?? 100,
          fuel: overrides.fuel ?? 100,
          max_fuel: overrides.maxFuel ?? 100,
          cargo_capacity: overrides.cargoCapacity ?? 100,
          cargo_used: cargoUsed,
        },
        own_buy_orders: overrides.ownBuyOrders ? [...overrides.ownBuyOrders] : [],
        own_sell_orders: overrides.ownSellOrders ? [...overrides.ownSellOrders] : [],
        owned_ship_details: overrides.ownedShipDetails ? [...overrides.ownedShipDetails] : [],
      },
    };
    this.snapshot.fleet.bots[overrides.id] = entry;
    return entry;
  }

  enqueueFault(botId: string, fault: FaultMode): void {
    const list = this.nextFaults.get(botId) ?? [];
    list.push(fault);
    this.nextFaults.set(botId, list);
  }

  private popFault(botId: string): FaultMode {
    const list = this.nextFaults.get(botId);
    if (!list || list.length === 0) return { kind: "none" };
    return list.shift()!;
  }

  async bots(): Promise<BotSummary[]> {
    return Object.values(this.snapshot.fleet.bots).map((b) => ({
      botId: b.id,
      name: b.username ?? b.id,
      connection: b.connection,
      stateVersion: b.version,
    }));
  }

  async state(): Promise<StateSnapshot> {
    return structuredClone(this.snapshot);
  }

  async route(from: string, to: string, opts?: { safe?: boolean }): Promise<RouteSelection | null> {
    const direct = this.routeTable.get(`${from}->${to}`);
    if (direct) return direct;
    if (from === to) {
      return { from, to, hops: [from], cost: 0, totalJumps: 0, safe: opts?.safe ?? true };
    }
    // BFS over snapshot.world.map.systems
    const systems = this.snapshot.world.map?.systems ?? [];
    const byId = new Map(systems.map((s) => [s.id, s]));
    const queue: string[][] = [[from]];
    const visited = new Set<string>([from]);
    while (queue.length > 0) {
      const path = queue.shift()!;
      const last = path[path.length - 1]!;
      for (const next of byId.get(last)?.connections ?? []) {
        if (visited.has(next)) continue;
        const nextPath = [...path, next];
        if (next === to) {
          return {
            from,
            to,
            hops: nextPath,
            cost: nextPath.length - 1,
            totalJumps: nextPath.length - 1,
            safe: opts?.safe ?? true,
          };
        }
        visited.add(next);
        queue.push(nextPath);
      }
    }
    return null;
  }

  async routes(
    pairs: readonly { from: string; to: string }[],
    opts?: { safe?: boolean },
  ): Promise<Array<RouteSelection | null>> {
    return Promise.all(pairs.map((p) => this.route(p.from, p.to, opts)));
  }

  async bot(selector: string): Promise<PrayerBotLike> {
    const botId = selector;
    return {
      id: botId,
      startActions: async (
        actions: PrayerAction | readonly PrayerAction[],
        options?: RequestOptions,
      ): Promise<PrayerActionRunLike> => {
        const list = (Array.isArray(actions) ? [...actions] : [actions]) as PrayerAction[];
        this.dispatched.push({ botId, actions: list, at: Date.now() });

        const fault = this.popFault(botId);
        if (fault.kind === "lane_busy") {
          const err = Object.assign(new Error(`Bot ${botId} lane is busy`), {
            name: "LaneBusyError",
            status: 409,
            code: "lane_busy",
          });
          throw err;
        }
        if (fault.kind === "transient_start") {
          if (fault.applyBeforeFail) this.applyActions(botId, list);
          const err = Object.assign(new Error("fetch failed: ECONNRESET"), {
            name: "PrayerConnectionError",
            retryable: true,
          });
          throw err;
        }

        const runId = `run_${++this.runSeq}`;
        let cancelled = false;

        return {
          id: runId,
          wait: async (waitOpts?: RequestOptions & { pollMs?: number }): Promise<ActionRunResponse> => {
            const sig = waitOpts?.signal ?? options?.signal;
            if (fault.kind === "delay") {
              await new Promise<void>((resolve, reject) => {
                const timer = setTimeout(resolve, fault.ms);
                sig?.addEventListener(
                  "abort",
                  () => {
                    clearTimeout(timer);
                    const abortErr = new Error("Aborted");
                    abortErr.name = "AbortError";
                    reject(abortErr);
                  },
                  { once: true },
                );
              });
            }
            if (cancelled || sig?.aborted) {
              return {
                botId,
                runId,
                runVersion: 1,
                status: "cancelled",
                outcome: { status: "cancelled", reason: "cancelled" },
              };
            }
            if (fault.kind === "run_not_found") {
              if (fault.applyBeforeFail) this.applyActions(botId, list);
              const err = Object.assign(new Error("run_not_found"), {
                name: "PrayerNotFoundError",
                status: 404,
                code: "run_not_found",
              });
              throw err;
            }
            if (fault.kind === "reconcile") {
              if (fault.applyBeforeFail) this.applyActions(botId, list);
              return {
                botId,
                runId,
                runVersion: 2,
                status: fault.status ?? "failed",
                outcome: { status: "failed", action_index: 0, message: "upstream timeout; reconcile required" },
                progress: { disposition: "reconcile", reason: "upstream timeout" },
              };
            }
            if (fault.kind === "fail") {
              return {
                botId,
                runId,
                runVersion: 2,
                status: "failed",
                outcome: { status: "failed", action_index: 0, message: fault.message },
              };
            }

            const applyErr = this.applyActions(botId, list);
            if (applyErr) {
              return {
                botId,
                runId,
                runVersion: 2,
                status: "failed",
                outcome: { status: "failed", action_index: 0, message: applyErr },
              };
            }
            const delivered = list.some((a) => a.type === "deliver_shipment");
            return {
              botId,
              runId,
              runVersion: 2,
              status: "succeeded",
              outcome: { status: "succeeded" },
              ...(delivered
                ? { progress: { shipmentDetails: { contract: { carrier_payout: 750 } } } }
                : {}),
            };
          },
          cancel: async (reason?: string): Promise<ActionRunResponse> => {
            cancelled = true;
            this.cancels.push({ botId, runId, reason });
            return {
              botId,
              runId,
              runVersion: 2,
              status: "cancelled",
              outcome: { status: "cancelled", reason: reason ?? "cancelled" },
            };
          },
        };
      },
      halt: async (reason?: string): Promise<void> => {
        this.halts.push({ botId, reason });
        this.laneBusy.delete(botId);
      },
      normalQueue: () => this.advanced.api.getBotNormalQueue(botId),
    };
  }

  private recalcCargo(entry: FleetEntry): void {
    let used = 0;
    for (const [k, v] of Object.entries(entry.state.cargo)) {
      if (v <= 0) delete entry.state.cargo[k];
      else {
        const size = this.snapshot.catalog?.itemsById?.[k]?.size ?? 1;
        used += v * (typeof size === "number" && size > 0 ? size : 1);
      }
    }
    entry.state.cargo_used = used;
    entry.state.ship.cargo_used = used;
  }

  private applyActions(botId: string, list: PrayerAction[]): string | null {
    const entry = this.snapshot.fleet.bots[botId];
    if (!entry) return `Unknown bot ${botId}`;
    const locKey = () => entry.state.location.docked_at ?? entry.state.location.poi_id ?? "";
    const facId = entry.state.player.faction_id ?? "fac_1";

    for (const action of list) {
      entry.version += 1;
      switch (action.type) {
        case "undock":
          entry.state.location.docked_at = null;
          break;
        case "dock": {
          const poi = this.snapshot.world.map?.knownPois.find(
            (p) => p.id === entry.state.location.poi_id,
          );
          entry.state.location.docked_at = poi?.baseId ?? entry.state.location.poi_id ?? "base";
          break;
        }
        case "jump": {
          const targetSys = (action.request as { system: string }).system;
          if (entry.state.location.docked_at) return "Cannot jump while docked";
          entry.state.location.system_id = targetSys;
          const firstPoi = this.snapshot.world.map?.knownPois.find((p) => p.systemId === targetSys);
          entry.state.location.poi_id = firstPoi?.id ?? `${targetSys}_poi`;
          entry.state.fuel = Math.max(0, entry.state.fuel - 5);
          entry.state.ship.fuel = entry.state.fuel;
          break;
        }
        case "travel": {
          const targetPoi = (action.request as { poi: string }).poi;
          if (entry.state.location.docked_at) return "Cannot travel while docked";
          const poi = this.snapshot.world.map?.knownPois.find(
            (p) => p.id === targetPoi || p.baseId === targetPoi,
          );
          if (poi) {
            if (poi.systemId !== entry.state.location.system_id) {
              return `Cannot travel to ${targetPoi}: in system ${poi.systemId}, bot is in ${entry.state.location.system_id}`;
            }
            entry.state.location.poi_id = poi.id;
          } else {
            entry.state.location.poi_id = targetPoi;
          }
          break;
        }
        case "jump_wormhole": {
          const mouthPoi = (action.request as { poi: string }).poi;
          if (entry.state.location.docked_at) return "Cannot jump wormhole while docked";
          const poi = this.snapshot.world.map?.knownPois.find((p) => p.id === mouthPoi);
          const destSys = poi?.wormholeDestinationId;
          if (destSys) {
            entry.state.location.system_id = destSys;
            const firstPoi = this.snapshot.world.map?.knownPois.find((p) => p.systemId === destSys);
            entry.state.location.poi_id = firstPoi?.id ?? `${destSys}_poi`;
          }
          entry.state.fuel = Math.max(0, entry.state.fuel - 5);
          entry.state.ship.fuel = entry.state.fuel;
          break;
        }
        case "go":
        case "direct_go":
          return `Removed compound wire action ${action.type} must not be dispatched to Prayer`;
        case "refuel": {
          const req = action.request as { target?: string | null; quantity?: number | null };
          if (req.target) {
            const target = Object.values(this.snapshot.fleet.bots).find(
              (b) => b.id === req.target || b.username === req.target || b.state.player.username === req.target,
            );
            const amt = req.quantity ?? 10;
            entry.state.fuel = Math.max(0, entry.state.fuel - amt);
            entry.state.ship.fuel = entry.state.fuel;
            if (target) {
              target.state.fuel = Math.min(target.state.max_fuel, target.state.fuel + amt);
              target.state.ship.fuel = target.state.fuel;
            }
          } else {
            const add = req.quantity ?? entry.state.max_fuel - entry.state.fuel;
            entry.state.fuel = Math.min(entry.state.max_fuel, entry.state.fuel + add);
            entry.state.ship.fuel = entry.state.fuel;
          }
          break;
        }
        case "repair":
          entry.state.ship.hull = entry.state.ship.max_hull ?? 100;
          break;
        case "set_home":
          entry.state.player.home_base = entry.state.location.docked_at ?? null;
          break;
        case "mine": {
          const req = action.request as { resource?: string | null };
          const item = req.resource ?? "iron_ore";
          const free = Math.max(0, entry.state.cargo_capacity - entry.state.cargo_used);
          const gain = Math.min(free, 25);
          if (gain > 0) {
            entry.state.cargo[item] = (entry.state.cargo[item] ?? 0) + gain;
            this.recalcCargo(entry);
          }
          break;
        }
        case "install_mod": {
          const mod = (action.request as { module: string }).module;
          if ((entry.state.cargo[mod] ?? 0) > 0) {
            entry.state.cargo[mod] = (entry.state.cargo[mod] ?? 0) - 1;
            this.recalcCargo(entry);
          }
          entry.state.installed_modules.push(mod);
          break;
        }
        case "uninstall_mod": {
          const mod = (action.request as { module: string }).module;
          const idx = entry.state.installed_modules.indexOf(mod);
          if (idx >= 0) {
            entry.state.installed_modules.splice(idx, 1);
            entry.state.cargo[mod] = (entry.state.cargo[mod] ?? 0) + 1;
            this.recalcCargo(entry);
          }
          break;
        }
        case "switch_ship": {
          const shipId = (action.request as { ship: string }).ship;
          const owned = entry.state.owned_ship_details?.find((s) => s.ship_id === shipId);
          const garage = this.snapshot.world.factionGarageByFaction?.[facId]?.ships?.find((s) => s.ship?.ship_id === shipId);
          entry.state.ship.id = shipId;
          if (owned) entry.state.ship.class_id = owned.class_id;
          else if (garage?.ship?.class_id) entry.state.ship.class_id = garage.ship.class_id;
          break;
        }
        case "transfer": {
          const req = action.request as {
            from: { kind: string; id?: string };
            to: { kind: string; id?: string };
            subject: { kind: string; id?: string; quantity?: number | null };
          };
          const loc = locKey();
          const personal = ((this.snapshot.world.storageByPlayer[botId] ??= {})[loc] ??= {});
          const faction = ((this.snapshot.world.factionStorageByFactionPoi[facId] ??= {})[loc] ??= {});

          if (req.subject.kind === "credits") {
            const qty = req.subject.quantity ?? 0;
            if (req.from.kind === "faction") {
              const f = this.snapshot.world.factionBySession[botId];
              if (f && typeof f.treasury === "number") f.treasury -= qty;
              entry.state.player.credits = (entry.state.player.credits ?? 0) + qty;
            } else if (req.to.kind === "faction") {
              entry.state.player.credits = Math.max(0, (entry.state.player.credits ?? 0) - qty);
              const f = this.snapshot.world.factionBySession[botId];
              if (f && typeof f.treasury === "number") f.treasury += qty;
            } else if (req.to.kind === "player") {
              entry.state.player.credits = Math.max(0, (entry.state.player.credits ?? 0) - qty);
              const target = Object.values(this.snapshot.fleet.bots).find(
                (b) => b.id === req.to.id || b.username === req.to.id || b.state.player.username === req.to.id,
              );
              if (target) {
                target.state.player.credits = (target.state.player.credits ?? 0) + qty;
              }
            }
          } else if (req.subject.kind === "all_cargo") {
            const destMap = req.to.kind === "faction" ? faction : personal;
            for (const [itemId, qty] of Object.entries(entry.state.cargo)) {
              if (req.to.kind !== "space") destMap[itemId] = (destMap[itemId] ?? 0) + qty;
            }
            entry.state.cargo = {};
            this.recalcCargo(entry);
          } else if (req.subject.kind === "ship" && req.subject.id) {
            const shipId = req.subject.id;
            const garage = ((this.snapshot.world.factionGarageByFaction ??= {})[facId] ??= { ships: [] });
            garage.ships ??= [];
            if (req.from.kind === "storage" && req.to.kind === "faction") {
              const owned = entry.state.owned_ship_details?.find((s) => s.ship_id === shipId);
              entry.state.owned_ship_details = (entry.state.owned_ship_details ?? []).filter((s) => s.ship_id !== shipId);
              garage.ships.push({
                base_id: loc,
                ship: {
                  ship_id: shipId,
                  class_id: owned?.class_id ?? "shuttle",
                },
              });
            } else if (req.from.kind === "faction" && req.to.kind === "storage") {
              const g = garage.ships.find((s) => s.ship?.ship_id === shipId);
              garage.ships = garage.ships.filter((s) => s.ship?.ship_id !== shipId);
              (entry.state.owned_ship_details ??= []).push({
                ship_id: shipId,
                class_id: g?.ship?.class_id ?? "shuttle",
                location_base_id: loc,
                is_active: false,
              });
            }
          } else if (req.subject.kind === "item" && req.subject.id && req.from.kind === "space") {
            const itemId = req.subject.id;
            const qty = req.subject.quantity ?? 1;
            if (req.to.kind === "cargo") {
              entry.state.cargo[itemId] = (entry.state.cargo[itemId] ?? 0) + qty;
              this.recalcCargo(entry);
            }
          } else if (req.subject.kind === "item" && req.subject.id) {
            const itemId = req.subject.id;
            const srcMap =
              req.from.kind === "cargo"
                ? entry.state.cargo
                : req.from.kind === "faction"
                  ? faction
                  : personal;
            const avail = srcMap[itemId] ?? 0;
            const qty = Math.min(avail, req.subject.quantity ?? avail);
            srcMap[itemId] = avail - qty;
            if (srcMap[itemId]! <= 0) delete srcMap[itemId];

            if (req.to.kind === "cargo") {
              entry.state.cargo[itemId] = (entry.state.cargo[itemId] ?? 0) + qty;
            } else if (req.to.kind === "faction") {
              faction[itemId] = (faction[itemId] ?? 0) + qty;
            } else if (req.to.kind === "storage") {
              personal[itemId] = (personal[itemId] ?? 0) + qty;
            } else if (req.to.kind === "player") {
              const target = Object.values(this.snapshot.fleet.bots).find(
                (b) => b.id === req.to.id || b.username === req.to.id || b.state.player.username === req.to.id,
              );
              if (target) {
                target.state.cargo[itemId] = (target.state.cargo[itemId] ?? 0) + qty;
                this.recalcCargo(target);
              }
            }
            this.recalcCargo(entry);
          }
          break;
        }
        case "buy": {
          const req = action.request as {
            item: string;
            quantity: number;
            max_price?: number | null;
            place_order: boolean;
          };
          const unitPrice = req.max_price ?? 10;
          const cost = unitPrice * req.quantity;
          entry.state.player.credits = Math.max(0, (entry.state.player.credits ?? 0) - cost);
          if (req.place_order) {
            (entry.state.own_buy_orders ??= []).push({
              order_id: `buy_${++this.runSeq}`,
              item_id: req.item,
              side: "buy",
              price_each: unitPrice,
              quantity: req.quantity,
              remaining: req.quantity,
            });
          } else {
            entry.state.cargo[req.item] = (entry.state.cargo[req.item] ?? 0) + req.quantity;
            this.recalcCargo(entry);
          }
          break;
        }
        case "sell": {
          const req = action.request as {
            item?: string | null;
            quantity?: number | null;
            min_price?: number | null;
            place_order: boolean;
          };
          if (req.item) {
            const have = entry.state.cargo[req.item] ?? 0;
            const qty = Math.min(have, req.quantity ?? have);
            entry.state.cargo[req.item] = have - qty;
            this.recalcCargo(entry);
            const price = req.min_price ?? 10;
            if (req.place_order) {
              (entry.state.own_sell_orders ??= []).push({
                order_id: `sell_${++this.runSeq}`,
                item_id: req.item,
                side: "sell",
                price_each: price,
                quantity: qty,
                remaining: qty,
              });
            } else {
              entry.state.player.credits = (entry.state.player.credits ?? 0) + qty * price;
            }
          }
          break;
        }
        case "cancel_order": {
          const id = (action.request as { order_id: string }).order_id;
          entry.state.own_buy_orders = (entry.state.own_buy_orders ?? []).filter((o) => o.order_id !== id);
          entry.state.own_sell_orders = (entry.state.own_sell_orders ?? []).filter((o) => o.order_id !== id);
          break;
        }
        case "modify_order": {
          const req = action.request as { order_id: string; price_each: number };
          for (const o of [...(entry.state.own_buy_orders ?? []), ...(entry.state.own_sell_orders ?? [])]) {
            if (o.order_id === req.order_id) o.price_each = req.price_each;
          }
          break;
        }
        case "tow_wreck": {
          const id = (action.request as { wreck_id: string }).wreck_id;
          entry.state.player.towing_wreck_id = id;
          break;
        }
        case "scrap_wreck":
        case "sell_wreck":
        case "release_wreck":
          entry.state.player.towing_wreck_id = null;
          if (action.type === "scrap_wreck") {
            entry.state.cargo["scrap_metal"] = (entry.state.cargo["scrap_metal"] ?? 0) + 10;
            this.recalcCargo(entry);
          }
          break;
        case "salvage_wreck": {
          entry.state.cargo["salvage_parts"] = (entry.state.cargo["salvage_parts"] ?? 0) + 5;
          this.recalcCargo(entry);
          break;
        }
        default:
          break;
      }
    }
    return null;
  }
}
