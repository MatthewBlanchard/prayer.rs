/**
 * Structural TypeScript interfaces matching stateless @prayer/sdk.
 *
 * Designed so Setpoint compiles and runs cleanly against BOTH:
 * - real `Prayer` instances from `@prayer/sdk`
 * - lightweight deterministic fake Prayer clients in unit tests
 */

export type GoTarget =
  | { kind: "identifier" | "system" | "poi"; value: string }
  | { kind: "coordinate"; value: { x: number; y: number } };

export type TransferEndpoint =
  | { kind: "cargo" }
  | { kind: "storage" }
  | { kind: "ship"; id: string }
  | { kind: "faction" }
  | { kind: "faction_tag"; id: string }
  | { kind: "player"; id: string }
  | { kind: "space"; id: string | null }
  | { kind: "commission"; id: string };

export type TransferSubject =
  | { kind: "all_cargo" }
  | { kind: "credits"; quantity: number }
  | { kind: "item"; id: string; quantity?: number | null }
  | { kind: "ship"; id?: string }
  | { kind: "module"; id?: string }
  | { kind: "items"; items: Array<{ id: string; quantity: number }> };

export interface TransferRequest {
  from: TransferEndpoint;
  to: TransferEndpoint;
  subject: TransferSubject;
}

export interface BuyRequest {
  item: string;
  quantity: number;
  max_price?: number | null;
  place_order: boolean;
  deliver_to?: string | null;
}

export interface SellRequest {
  item?: string | null;
  quantity?: number | null;
  min_price?: number | null;
  place_order: boolean;
}

export interface ServiceTransferRequest {
  item?: string | null;
  quantity?: number | null;
  target?: string | null;
}

export interface CraftRequest {
  recipe_id: string;
  quantity: number;
  facility_id?: string | null;
  source?: string | null;
  destination?: string | null;
  preset?: string | null;
}

export interface FacilityUpgradeRequest {
  facility_id: string;
  facility_type: string;
}

export interface FacilityJobAddRequest {
  facility_id: string;
  recipe_id: string;
  source?: string | null;
  deliver_to?: string | null;
}

export interface CommissionShipRequest {
  ship_class: string;
  provide_materials?: boolean;
}

export interface ShipmentAcceptance {
  contract_id?: string;
  shipment_id?: string;
  package_id?: string;
  origin_base_id?: string;
  destination_base_id?: string;
  base_reward?: number;
  failure_debt?: number;
  requires_hazmat?: boolean;
  shipper_id?: string;
  shipper_kind?: string;
  minimum_deadline_ticks?: number;
}

export interface ShipmentDelivery {
  contract_id?: string;
  shipment_id?: string;
  package_id?: string;
  destination?: string | null;
}

/**
 * Wire-compatible subset of `@prayer/sdk` Action union, plus legacy high-level
 * intent descriptors (`go`, `direct_go`, `mine_at`, `transfer_at`) that
 * Setpoint translates into native single-step Prayer actions (`undock`,
 * `travel`, `jump`, `jump_wormhole`, `dock`, `mine`, `transfer`).
 */
export type PrayerAction =
  | { type: "halt" }
  | { type: "wait"; request: { ticks: number } }
  | { type: "travel"; request: { poi: string } }
  | { type: "jump"; request: { system: string } }
  | { type: "jump_wormhole"; request: { poi: string } }
  | { type: "go"; request: { destination: GoTarget } }
  | {
      type: "direct_go";
      request: {
        dock: boolean;
        poi: string;
        reserve: number;
        round_trip: boolean;
        systems: string[];
      };
    }
  | { type: "dock" }
  | { type: "undock" }
  | { type: "mine"; request: { resource?: string | null } }
  | { type: "mine_at"; request: { poi: string; resource: string } }
  | { type: "transfer"; request: TransferRequest }
  | { type: "transfer_at"; request: { poi: string; transfer: TransferRequest } }
  | { type: "set_home" }
  | { type: "survey" }
  | { type: "scan"; request: { target?: string | null } }
  | { type: "refuel"; request: ServiceTransferRequest }
  | { type: "repair"; request: ServiceTransferRequest }
  | { type: "use_item"; request: { item: string; quantity: number } }
  | { type: "install_mod"; request: { module: string } }
  | { type: "uninstall_mod"; request: { module: string } }
  | { type: "switch_ship"; request: { ship: string } }
  | { type: "commission_ship"; request: CommissionShipRequest }
  | { type: "buy"; request: BuyRequest }
  | { type: "sell"; request: SellRequest }
  | { type: "cancel_order"; request: { order_id: string } }
  | { type: "modify_order"; request: { order_id: string; price_each: number } }
  | { type: "accept_mission"; request: { mission_id: string } }
  | { type: "complete_mission"; request: { mission_id: string } }
  | { type: "abandon_mission"; request: { mission_id: string } }
  | { type: "salvage_wreck"; request: { wreck_id: string } }
  | { type: "tow_wreck"; request: { wreck_id: string } }
  | { type: "scrap_wreck" }
  | { type: "sell_wreck" }
  | { type: "release_wreck" }
  | { type: "load_passenger"; request: { destination: string } }
  | { type: "unload_passenger"; request: { name: string; target?: string | null } }
  | { type: "accept_shipment"; request: ShipmentAcceptance }
  | { type: "deliver_shipment"; request: ShipmentDelivery }
  | { type: "facility_build"; request: { facility_type: string } }
  | { type: "faction_facility_build"; request: { facility_type: string } }
  | { type: "facility_upgrade"; request: FacilityUpgradeRequest }
  | { type: "faction_facility_upgrade"; request: FacilityUpgradeRequest }
  | { type: "facility_job_add"; request: FacilityJobAddRequest }
  | { type: "craft"; request: CraftRequest }
  | { type: string; request?: unknown };

/** Canonical `@prayer/sdk` single-step action constructors (plus Setpoint-translated descriptors). */
export const prayerActions = {
  undock: (): PrayerAction => ({ type: "undock" }),
  dock: (): PrayerAction => ({ type: "dock" }),
  halt: (): PrayerAction => ({ type: "halt" }),
  wait: (ticks: number): PrayerAction => ({ type: "wait", request: { ticks } }),
  travel: (poi: string): PrayerAction => ({ type: "travel", request: { poi } }),
  jump: (system: string): PrayerAction => ({ type: "jump", request: { system } }),
  jumpWormhole: (poi: string): PrayerAction => ({ type: "jump_wormhole", request: { poi } }),
  go: (target: { poi: string } | { system: string } | GoTarget): PrayerAction => {
    const destination: GoTarget =
      "poi" in target
        ? { kind: "poi", value: target.poi }
        : "system" in target
          ? { kind: "system", value: target.system }
          : target;
    return { type: "go", request: { destination } };
  },
  directGo: (request: {
    dock: boolean;
    poi: string;
    reserve: number;
    round_trip: boolean;
    systems: string[];
  }): PrayerAction => ({ type: "direct_go", request }),
  mine: (resource?: string): PrayerAction => ({
    type: "mine",
    request: { resource: resource ?? null },
  }),
  transfer: (request: TransferRequest): PrayerAction => ({ type: "transfer", request }),
  setHome: (): PrayerAction => ({ type: "set_home" }),
  survey: (): PrayerAction => ({ type: "survey" }),
  scan: (request: { target?: string | null } = {}): PrayerAction => ({
    type: "scan",
    request: { target: request.target ?? null },
  }),
  refuel: (request: Partial<ServiceTransferRequest> = {}): PrayerAction => ({
    type: "refuel",
    request: {
      target: request.target ?? null,
      quantity: request.quantity ?? null,
      item: request.item ?? null,
    },
  }),
  repair: (request: Partial<ServiceTransferRequest> = {}): PrayerAction => ({
    type: "repair",
    request: {
      target: request.target ?? null,
      quantity: request.quantity ?? null,
      item: request.item ?? null,
    },
  }),
  useItem: (request: { item: string; quantity: number }): PrayerAction => ({
    type: "use_item",
    request,
  }),
  installMod: (request: { module: string }): PrayerAction => ({
    type: "install_mod",
    request,
  }),
  uninstallMod: (request: { module: string }): PrayerAction => ({
    type: "uninstall_mod",
    request,
  }),
  switchShip: (request: { ship: string }): PrayerAction => ({
    type: "switch_ship",
    request,
  }),
  commissionShip: (request: CommissionShipRequest): PrayerAction => ({
    type: "commission_ship",
    request,
  }),
  buy: (request: BuyRequest): PrayerAction => ({ type: "buy", request }),
  sell: (request: SellRequest): PrayerAction => ({ type: "sell", request }),
  cancelOrder: (request: { order_id: string }): PrayerAction => ({
    type: "cancel_order",
    request,
  }),
  modifyOrder: (request: { order_id: string; price_each: number }): PrayerAction => ({
    type: "modify_order",
    request,
  }),
  acceptMission: (request: { mission_id: string }): PrayerAction => ({
    type: "accept_mission",
    request,
  }),
  completeMission: (request: { mission_id: string }): PrayerAction => ({
    type: "complete_mission",
    request,
  }),
  abandonMission: (request: { mission_id: string }): PrayerAction => ({
    type: "abandon_mission",
    request,
  }),
  salvageWreck: (request: { wreck_id: string }): PrayerAction => ({
    type: "salvage_wreck",
    request,
  }),
  towWreck: (request: { wreck_id: string }): PrayerAction => ({
    type: "tow_wreck",
    request,
  }),
  scrapWreck: (): PrayerAction => ({ type: "scrap_wreck" }),
  sellWreck: (): PrayerAction => ({ type: "sell_wreck" }),
  releaseWreck: (): PrayerAction => ({ type: "release_wreck" }),
  loadPassenger: (request: { destination: string }): PrayerAction => ({
    type: "load_passenger",
    request,
  }),
  unloadPassenger: (request: { name: string; target?: string | null }): PrayerAction => ({
    type: "unload_passenger",
    request,
  }),
  acceptShipment: (request: ShipmentAcceptance): PrayerAction => ({
    type: "accept_shipment",
    request,
  }),
  deliverShipment: (request: ShipmentDelivery): PrayerAction => ({
    type: "deliver_shipment",
    request,
  }),
  facilityBuild: (request: { facility_type: string }): PrayerAction => ({
    type: "facility_build",
    request,
  }),
  factionFacilityBuild: (request: { facility_type: string }): PrayerAction => ({
    type: "faction_facility_build",
    request,
  }),
  facilityUpgrade: (request: FacilityUpgradeRequest): PrayerAction => ({
    type: "facility_upgrade",
    request,
  }),
  factionFacilityUpgrade: (request: FacilityUpgradeRequest): PrayerAction => ({
    type: "faction_facility_upgrade",
    request,
  }),
  facilityJobAdd: (request: FacilityJobAddRequest): PrayerAction => ({
    type: "facility_job_add",
    request,
  }),
  craft: (request: CraftRequest): PrayerAction => ({ type: "craft", request }),
} as const;

export type Disposition =
  | "await_receipt"
  | "reconcile"
  | "complete"
  | "stop"
  | "retry_same_key"
  | "wait_for_owner";

export interface RunProgress {
  actionId?: string | null;
  actionIndex?: number | null;
  disposition: Disposition;
  nativeSuccess?: boolean | null;
  operation?: string | null;
  reason?: string;
  requestId?: string | null;
  tick?: number | null;
  upstreamCode?: string | null;
  shipmentDetails?: {
    contract?: {
      carrier_payout?: number;
      [key: string]: unknown;
    };
    [key: string]: unknown;
  } | null;
  [key: string]: unknown;
}

export type ActionRunOutcome =
  | { status: "succeeded" }
  | { status: "failed"; action_index: number; message: string }
  | { status: "cancelled"; reason: string }
  | { status: "halted"; reason: string }
  | { status: "queued"; receipt: unknown };

export interface ActionRunResponse {
  botId: string;
  runId: string;
  runVersion: number;
  status: "running" | "succeeded" | "failed" | "cancelled" | "halted";
  outcome?: ActionRunOutcome | null;
  progress?: RunProgress | null;
}

export interface BotSummary {
  botId: string;
  connection: string;
  name?: string | null;
  observedAt?: string | null;
  stateVersion?: number;
}

export interface OrderLevel {
  price_each: number;
  quantity: number;
}

export interface StationMarketData {
  buy_orders: Record<string, OrderLevel[]>;
  sell_orders: Record<string, OrderLevel[]>;
  current_tick?: number | null;
  observed_at_unix?: number | null;
}

export interface ExchangeOrder {
  order_id: string;
  item_id: string;
  item_name?: string | null;
  side: string;
  price_each: number;
  quantity: number;
  remaining: number;
  filled_quantity?: number;
  created_at?: string;
}

export interface OwnedShipDetail {
  ship_id: string;
  class_id: string;
  class_name?: string | null;
  custom_name?: string | null;
  is_active: boolean;
  location?: string | null;
  location_base_id?: string | null;
  module_type_ids?: string[];
}

export interface BotModuleItem {
  module_id?: string | null;
  type_id?: string | null;
  name?: string | null;
  type?: string | null;
  slot?: string | null;
  current_ammo?: number | null;
  magazine_size?: number | null;
  loaded_ammo_id?: string | null;
}

export interface BotCargoItem {
  item_id?: string | null;
  item_name?: string | null;
  quantity?: number | null;
  size?: number | null;
}

export interface BotLocation {
  system_id?: string | null;
  system_name?: string | null;
  poi_id?: string | null;
  poi_name?: string | null;
  poi_type?: string | null;
  docked_at?: string | null;
  in_transit?: boolean | null;
  connections?: string[];
  nearby_pirates?: Array<{ pirate_id?: string | null; name?: string | null }>;
  nearby_players?: Array<{ player_id?: string | null; username?: string | null }>;
  poi_hazard?: { type?: string; severity?: number } | null;
}

export interface BotPlayer {
  id?: string | null;
  username?: string | null;
  credits?: number | null;
  faction_id?: string | null;
  faction_rank?: string | null;
  home_base?: string | null;
  home_poi?: string | null;
  home_system?: string | null;
  towing_wreck_id?: string | null;
  towing_ship_id?: string | null;
}

export interface BotShip {
  id?: string | null;
  name?: string | null;
  class_id?: string | null;
  hull?: number | null;
  max_hull?: number | null;
  shield?: number | null;
  max_shield?: number | null;
  fuel?: number | null;
  max_fuel?: number | null;
  speed?: number | null;
  cargo_capacity?: number | null;
  cargo_used?: number | null;
  incapacitated?: boolean | null;
}

export interface BotState {
  cargo: Record<string, number>;
  cargo_capacity: number;
  cargo_used: number;
  cargo_pct?: number;
  cargo_items?: BotCargoItem[];
  fuel: number;
  max_fuel: number;
  fuel_pct?: number;
  in_battle?: boolean;
  installed_modules: string[];
  modules?: BotModuleItem[];
  location: BotLocation;
  player: BotPlayer;
  ship: BotShip;
  own_buy_orders?: ExchangeOrder[];
  own_sell_orders?: ExchangeOrder[];
  owned_ship_details?: OwnedShipDetail[];
  missions?: { active?: Array<{ mission_id?: string | null; title?: string | null }> };
  passengers?: { aboard_count?: number | null; aboard?: Array<{ name?: string; destination?: string }> };
}

export interface FleetEntry {
  id: string;
  username?: string | null;
  connection: string;
  in_transit?: boolean;
  observed_at?: string | null;
  version: number;
  state: BotState;
}

export interface KnownPoi {
  id: string;
  systemId: string;
  name?: string | null;
  type?: string | null;
  hasBase?: boolean;
  baseId?: string | null;
  wormholeDestinationId?: string | null;
}

export interface SystemNode {
  id: string;
  name?: string | null;
  empire?: string | null;
  isStronghold?: boolean;
  connections?: string[];
}

export interface FacilityEntry {
  facility_id: string;
  type: string;
  name: string;
  service?: string | null;
  faction_service?: string | null;
  damaged?: boolean | null;
  under_construction?: boolean | null;
  dismantling?: boolean | null;
}

export interface PoiFacilitiesSnapshot {
  current?: {
    station_facilities?: FacilityEntry[];
    faction_facilities?: FacilityEntry[];
    player_facilities?: FacilityEntry[];
  } | null;
}

export interface FactionSnapshotData {
  id: string;
  name?: string;
  tag?: string;
  treasury?: number | null;
  members?: Array<{ player_id: string; username: string; role: string; online?: boolean }>;
}

export interface FactionGarageEntry {
  base_id?: string | null;
  base_name?: string | null;
  system_name?: string | null;
  ship: {
    ship_id: string;
    class_id?: string | null;
    [key: string]: unknown;
  };
}

export interface FactionGarageData {
  used?: number | null;
  capacity?: number | null;
  ships?: FactionGarageEntry[];
}

export interface WorldState {
  map: { knownPois: KnownPoi[]; systems: SystemNode[] } | null;
  stationMarkets: Record<string, StationMarketData>;
  storageByPlayer: Record<string, Record<string, Record<string, number>>>;
  factionStorageByFactionPoi: Record<string, Record<string, Record<string, number>>>;
  factionGarageByFaction?: Record<string, FactionGarageData>;
  facilitiesByPoi: Record<string, PoiFacilitiesSnapshot>;
  factionBySession: Record<string, FactionSnapshotData>;
  salvageByPoi?: Record<string, { wrecks?: Array<{ id: string; poi_id?: string; towed_by_player_id?: string | null }> }>;
  updatedAtUtc?: string;
}

export interface StateSnapshot {
  versions?: Record<string, unknown>;
  fleet: { bots: Record<string, FleetEntry> };
  world: WorldState;
  catalog?: {
    itemsById?: Record<string, { size?: number | null; [key: string]: unknown }>;
    shipsById?: Record<string, { scale?: number | null; [key: string]: unknown }>;
    [key: string]: unknown;
  };
}

export interface RouteSelection {
  from: string;
  to: string;
  fromSystem?: string;
  toSystem?: string;
  hops: string[];
  cost: number;
  totalJumps: number;
  safe: boolean;
}

export interface FuelLeg {
  arrivalFuel: number;
  jumps: number;
  stops: string[];
}

export interface FuelQuote {
  approach: FuelLeg;
  loaded: FuelLeg;
}

export interface QueueLane {
  active: boolean;
  pendingActions: number;
}

export interface RequestOptions {
  signal?: AbortSignal;
  timeoutMs?: number;
}

export interface PrayerActionRunLike {
  readonly id: string;
  readonly snapshot?: ActionRunResponse;
  readonly errorMessage?: string;
  wait(options?: RequestOptions & { pollMs?: number }): Promise<ActionRunResponse>;
  cancel(reason?: string, options?: RequestOptions): Promise<ActionRunResponse>;
}

export interface PrayerBotLike {
  readonly id: string;
  readonly summary?: BotSummary;
  startActions(
    actions: PrayerAction | readonly PrayerAction[],
    options?: RequestOptions,
  ): Promise<PrayerActionRunLike>;
  halt(reason?: string, options?: RequestOptions): Promise<void>;
  normalQueue?(options?: RequestOptions): Promise<QueueLane>;
}

export interface PrayerClientLike {
  bots(options?: RequestOptions): Promise<BotSummary[]>;
  state(options?: RequestOptions): Promise<StateSnapshot>;
  bot(selector: string, options?: RequestOptions): Promise<PrayerBotLike>;
  route?(
    from: string,
    to: string,
    options?: { safe?: boolean },
    requestOptions?: RequestOptions,
  ): Promise<RouteSelection | null>;
  routes?(
    routes: readonly { from: string; to: string }[],
    options?: { safe?: boolean },
    requestOptions?: RequestOptions,
  ): Promise<Array<RouteSelection | null>>;
  quoteFuelRoutes?(
    pilot: string,
    lanes: readonly { from: string; to: string }[],
    options?: RequestOptions,
  ): Promise<Array<FuelQuote | null>>;
  advanced?: {
    api?: {
      getBotNormalQueue?(botId: string, options?: RequestOptions): Promise<QueueLane>;
      getFreshState?(botId: string, options?: RequestOptions): Promise<{ botId: string; stateVersion: number }>;
      quoteFuelRoutes?(
        body: { pilot: string; lanes: readonly { from: string; to: string }[] },
        options?: RequestOptions,
      ): Promise<Array<FuelQuote | null>>;
    };
  };
}
