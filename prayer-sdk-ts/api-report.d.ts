// jobs.d.ts
import type { PrayerApi } from "./generated/api.js";
import type { ActionRunResponse, QueueResponse } from "./generated/types.js";
/** Describe the queue without claiming it or interpreting plugin policy. */
export declare function queueFacts(queue: QueueResponse): {
    occupied: boolean;
    confirmedIdle: boolean;
    idle: boolean;
};
type ReceiptReader = Pick<PrayerApi, "getActionRun">;
/** Scope a read to an existing handle. A matching handle alone says nothing about success. */
export declare function readActionRun(api: ReceiptReader, bot: string, id: string, signal?: AbortSignal): Promise<ActionRunResponse>;
/** Read consecutive pages, stopping at the caller's proof boundary.
 * Returns undefined on a gap, rejected page or exhausted bound. Never returns a partial prefix. */
export declare function readHistory<T>(read: (page: number) => Promise<{
    entries: readonly T[];
    has_more?: boolean;
}>, options: {
    maxPages: number;
    signal?: AbortSignal;
    complete: (rows: readonly T[], more: boolean | undefined) => boolean;
    accept?: (page: readonly T[], previous: readonly T[]) => boolean;
}): Promise<T[] | undefined>;
/** Validate contiguous history for a closed time interval. The newest page is first.
 * Require an older boundary or explicit exhaustion. Equal timestamps may cross pages. */
export declare function historyBetween<T extends {
    id: number;
    created_at: string;
}>(read: (page: number) => Promise<{
    entries: readonly T[];
    has_more?: boolean;
}>, from: number, until: number, maxPages: number, signal?: AbortSignal): Promise<T[] | undefined>;
/** Check terminal identity and disposition before interpreting a failure.
 * Legacy records can lack progress. This predicate is never authority to retry. */
export declare function stoppedFailure(r: {
    runId: string;
    botId: string;
    status: string;
    outcome?: {
        status?: string;
    } | null;
    progress?: ActionRunResponse["progress"];
}, bot: string, id: string): boolean;
export {};

// actions.d.ts
import type { Action } from "./generated/types.js";
export declare const undock: () => Action;
export declare const dock: () => Action;
export declare const wait: (ticks: number) => Action;
export declare const travel: (poi: string) => Action;
export declare const jump: (system: string) => Action;
/** Launch or redirect a drift. Observe location.transit_* for progress. */
export declare const pathfinder: (degrees: number) => Action;
export declare const jumpWormhole: (poi: string) => Action;
type ActionType = Action["type"];
type RequestFor<T extends ActionType> = Action extends infer A ? A extends {
    type: infer K;
    request: infer R;
} ? T extends K ? R : never : never : never;
type RequestActionType = {
    [T in ActionType]: [RequestFor<T>] extends [never] ? never : T;
}[ActionType];
type UnitActionType = Exclude<ActionType, RequestActionType>;
export declare const mine: (resource?: string) => Action;
/** Build any canonical prayer-actions operation with its exact request type. */
export declare function action<T extends RequestActionType>(type: T, request: RequestFor<T>): Action;
export declare function action<T extends UnitActionType>(type: T): Action;
/** Complete helper catalog for the canonical prayer-actions wire shape. */
export declare const actions: {
    readonly undock: () => Action;
    readonly dock: () => Action;
    readonly wait: (ticks: number) => Action;
    readonly mine: (resource?: string) => Action;
    readonly travel: (poi: string) => Action;
    readonly jump: (system: string) => Action;
    readonly jumpWormhole: (poi: string) => Action;
    readonly pathfinder: (degrees: number) => Action;
    readonly interactPoi: () => Action;
    readonly payBounty: (request: {
        empire_id: string;
    }) => Action;
    readonly halt: () => Action;
    readonly transfer: (request: import("./generated/types.js").TransferRequest) => Action;
    readonly setHome: () => Action;
    readonly survey: () => Action;
    readonly attack: (request: {
        target_id: string;
    }) => Action;
    readonly scan: (request?: Partial<{
        target?: string | null;
    }>) => Action;
    readonly cloak: (request: {
        enabled: boolean;
    }) => Action;
    readonly hunt: (request: {
        target: string;
    }) => Action;
    readonly prepayTax: (request: {
        quantity: number;
    }) => Action;
    readonly acceptMission: (request: {
        mission_id: string;
    }) => Action;
    readonly abandonMission: (request: {
        mission_id: string;
    }) => Action;
    readonly declineMission: (request: {
        template_id: string;
    }) => Action;
    readonly completeMission: (request: {
        mission_id: string;
    }) => Action;
    readonly loadPassenger: (request: {
        destination: string;
    }) => Action;
    readonly unloadPassenger: (request: {
        name: string;
        target?: string | null;
    }) => Action;
    readonly buy: (request: import("./generated/types.js").BuyRequest) => Action;
    readonly sell: (request: import("./generated/types.js").SellRequest) => Action;
    readonly cancelBuy: (request: {
        item: string;
    }) => Action;
    readonly cancelSell: (request: {
        item: string;
    }) => Action;
    readonly factionCreate: (request: {
        name: string;
        tag: string;
    }) => Action;
    readonly factionInvite: (request: {
        player: string;
    }) => Action;
    readonly factionAcceptInvite: (request: {
        faction: string;
    }) => Action;
    readonly factionKick: (request: {
        player: string;
    }) => Action;
    readonly factionSetRole: (request: {
        player: string;
        role: string;
    }) => Action;
    readonly foundStation: (request: {
        name: string;
        public_access: boolean;
    }) => Action;
    readonly facilityBuild: (request: {
        facility_type: string;
    }) => Action;
    readonly factionFacilityBuild: (request: {
        facility_type: string;
    }) => Action;
    readonly facilityUpgrade: (request: import("./generated/types.js").FacilityUpgradeRequest) => Action;
    readonly factionFacilityUpgrade: (request: import("./generated/types.js").FacilityUpgradeRequest) => Action;
    readonly facilityDismantle: (request: {
        facility_id: string;
    }) => Action;
    readonly factionFacilityDismantle: (request: {
        facility_id: string;
    }) => Action;
    readonly facilityRepair: (request: {
        facility_id: string;
    }) => Action;
    readonly acceptShipment: (request: import("./generated/types.js").ShipmentAcceptance) => Action;
    readonly deliverShipment: (request: import("./generated/types.js").ShipmentDelivery) => Action;
    readonly facilityJobAdd: (request: import("./generated/types.js").FacilityJobAddRequest) => Action;
    readonly facilitySetAccess: (request: import("./generated/types.js").FacilityAccessRequest) => Action;
    readonly facilitySetOutputPrice: (request: import("./generated/types.js").FacilityOutputPriceRequest) => Action;
    readonly facilitySetName: (request: import("./generated/types.js").FacilityNameRequest) => Action;
    readonly useItem: (request: {
        item: string;
        quantity: number;
    }) => Action;
    readonly repair: (request?: Partial<import("./generated/types.js").ServiceTransferRequest>) => Action;
    readonly recycle: (request: import("./generated/types.js").RecycleRequest) => Action;
    readonly refuel: (request?: Partial<import("./generated/types.js").ServiceTransferRequest>) => Action;
    readonly selfDestruct: () => Action;
    readonly switchShip: (request: {
        ship: string;
    }) => Action;
    readonly renameShip: (request: {
        name: string;
    }) => Action;
    readonly installMod: (request: {
        module: string;
    }) => Action;
    readonly uninstallMod: (request: {
        module: string;
    }) => Action;
    readonly buyShip: (request: {
        listing: string;
    }) => Action;
    readonly buyListedShip: (request: {
        listing: string;
    }) => Action;
    readonly commissionShip: (request: import("./generated/types.js").CommissionShipRequest) => Action;
    readonly sellShip: (request: {
        ship: string;
    }) => Action;
    readonly scrapShip: (request: {
        ship: string;
    }) => Action;
    readonly listShipForSale: (request: {
        price: number;
        ship: string;
    }) => Action;
    readonly refitShip: () => Action;
    readonly cancelCommission: (request: {
        commission_id: string;
    }) => Action;
    readonly supplyCommission: (request: {
        commission_id: string;
        item: string;
        quantity: number;
    }) => Action;
    readonly cancelShipListing: (request: {
        listing_id: string;
    }) => Action;
    readonly placeShipBuyOrder: (request: {
        price: number;
        ship_class: string;
    }) => Action;
    readonly cancelShipBuyOrder: (request: {
        order_id: string;
    }) => Action;
    readonly sellShipToOrder: (request: {
        order_id: string;
        ship_id: string;
    }) => Action;
    readonly cancelOrder: (request: {
        order_id: string;
    }) => Action;
    readonly modifyOrder: (request: {
        order_id: string;
        price_each: number;
    }) => Action;
    readonly craft: (request: import("./generated/types.js").CraftRequest) => Action;
    readonly cancelCraftJob: (request: {
        job_id: string;
    }) => Action;
    readonly salvageWreck: (request: {
        wreck_id: string;
    }) => Action;
    readonly towWreck: (request: {
        wreck_id: string;
    }) => Action;
    readonly scrapWreck: () => Action;
    readonly sellWreck: () => Action;
    readonly releaseWreck: () => Action;
    readonly insureShip: (request?: RequestFor<"insure_ship">) => Action;
    readonly citizenshipApply: (request: {
        empire_id: string;
    }) => Action;
    readonly citizenshipWithdraw: (request: {
        empire_id: string;
    }) => Action;
    readonly citizenshipRenounce: (request: {
        empire_id: string;
    }) => Action;
    readonly tradeOffer: (request: import("./generated/types.js").TradeOfferRequest) => Action;
    readonly tradeAccept: (request: {
        trade_id: string;
    }) => Action;
    readonly factionLeave: () => Action;
    readonly factionWithdrawInvite: (request: {
        player: string;
    }) => Action;
    readonly factionPrepayTax: (request: {
        quantity: number;
    }) => Action;
    readonly factionCancelMission: (request: {
        mission_id: string;
    }) => Action;
    readonly espionage: () => Action;
    readonly scanPoi: (request: {
        poi_id: string;
    }) => Action;
    readonly distressSignal: (request?: Partial<{
        distress_type?: string | null;
    }>) => Action;
    readonly say: (request: import("./generated/types.js").SayRequest) => Action;
};
export {};

// client.d.ts
import type { FleetFuelReadings, FuelQuoteList, Action, ActionRunResponse, BotSummary, FleetEntry, QueueLane, QueueResponse, RouteQuery, RouteSelection as CachedRouteSelection } from "./generated/types.js";
import type { StateSnapshot } from "./conveniences.js";
import { type RequestOptions, type TransportOptions } from "./transport.js";
import { PrayerApi } from "./generated/api.js";
export type SubmitOptions = RequestOptions;
export interface ExecuteOptions extends SubmitOptions {
    pollMs?: number;
}
export interface WaitOptions<T> extends RequestOptions {
    pollMs?: number;
    onStatus?: (status: T) => void | Promise<void>;
}
export type ActionInput = Action | readonly Action[];
export interface PrayerAdvanced {
    readonly api: PrayerApi;
}
export interface RouteOptions {
    safe?: boolean;
    wormholes?: boolean;
}
export type RouteRequest = RouteQuery;
export type AuthoritativeRoute = CachedRouteSelection;
export interface Readiness {
    ready: boolean;
    revision: {
        name: string;
        generation: number;
        owner: string;
        schema: number;
    };
    failed: boolean;
}
export declare class Prayer {
    private readonly transport;
    readonly advanced: PrayerAdvanced;
    private get api();
    private stateCache;
    /** Galaxy freight is paginated, not pushed. Follow the newest page every
     * ten seconds and periodically reconcile removals across older pages. */
    watchFreight(botId: string, options?: RequestOptions): AsyncGenerator<{
        shipments: import("./generated/types.js").ShippingListing[];
        added: import("./generated/types.js").ShippingListing[];
        total: number;
        full: boolean;
    }, void, unknown>;
    passengerBoard(botId: string, stationId: string, options?: RequestOptions): Promise<import("./generated/types.js").StationPassengersResponse>;
    private constructor();
    /** Follow public books on this bot's existing socket. Replace each returned
     * book in full and discard previous books when the epoch changes. */
    watchMarkets(botId: string, stations: readonly string[], options?: RequestOptions): AsyncGenerator<import("./generated/types.js").MarketFeed, void, unknown>;
    static connect(options: TransportOptions): Promise<Prayer>;
    readiness(options?: RequestOptions): Promise<Readiness>;
    waitForBot(id: string, options?: RequestOptions): Promise<Bot>;
    bots(options?: RequestOptions): Promise<BotSummary[]>;
    route(from: string, to: string, options?: RouteOptions, requestOptions?: RequestOptions): Promise<AuthoritativeRoute | null>;
    routes(routes: readonly RouteRequest[], options?: RouteOptions, requestOptions?: RequestOptions): Promise<Array<AuthoritativeRoute | null>>;
    fleetFuel(options?: RequestOptions): Promise<FleetFuelReadings>;
    quoteFuelRoutes(pilot: string, lanes: readonly RouteRequest[], options?: RequestOptions & {
        wormholes?: boolean;
    }): Promise<FuelQuoteList>;
    private stateTail;
    state(options?: RequestOptions): Promise<StateSnapshot>;
    private loadState;
    bot(selector: string, options?: RequestOptions): Promise<Bot>;
}
export declare class Bot {
    private readonly api;
    readonly summary: BotSummary;
    private readonly readState;
    constructor(api: PrayerApi, summary: BotSummary, readState: (options?: RequestOptions) => Promise<StateSnapshot>);
    get id(): string;
    state(options?: RequestOptions): Promise<FleetEntry>;
    queue(options?: RequestOptions): Promise<QueueResponse>;
    normalQueue(options?: RequestOptions): Promise<QueueLane>;
    halt(reason?: string, options?: RequestOptions): Promise<void>;
    startActions(actions: ActionInput, options?: SubmitOptions): Promise<ActionRun>;
    /** @deprecated Prefer the explicit `startActions` name. */
    start(actions: ActionInput, options?: SubmitOptions): Promise<ActionRun>;
    actionRun(runId: string, options?: RequestOptions): Promise<ActionRun>;
    execute(actions: ActionInput, options?: ExecuteOptions): Promise<ActionRunResponse>;
}
declare abstract class Run<T extends ActionRunResponse> {
    protected readonly api: PrayerApi;
    protected current: T;
    constructor(api: PrayerApi, current: T);
    get id(): string;
    get snapshot(): T;
    get isTerminal(): boolean;
    get succeeded(): boolean;
    get cancellationKind(): "cancelled" | "halted" | undefined;
    abstract get errorMessage(): string | undefined;
    abstract status(options?: RequestOptions): Promise<T>;
    get progress(): import("./generated/types.js").RunProgress | null | undefined;
    wait(options?: WaitOptions<T>): Promise<T>;
    abstract cancel(reason?: string, options?: RequestOptions): Promise<T>;
}
export declare class ActionRun extends Run<ActionRunResponse> {
    constructor(api: PrayerApi, snapshot: ActionRunResponse);
    get errorMessage(): string | undefined;
    status(options?: RequestOptions): Promise<ActionRunResponse>;
    cancel(reason?: string, options?: RequestOptions): Promise<ActionRunResponse>;
}
export {};

// conveniences.d.ts
import type { ChatMessageData, FleetSnapshot, GalaxyCatalog, StationMarketData, StateVersions, StationMarketDelta, V1ChatMessagesDelta, WorldState } from "./generated/types.js";
type StationMarkets = Record<string, StationMarketData>;
type ChatMessagesBySession = Record<string, Array<ChatMessageData>>;
/** A fully resolved state response after conditional updates have been merged. */
export interface StateSnapshot {
    versions: StateVersions;
    fleet: FleetSnapshot;
    world: WorldState;
    catalog: GalaxyCatalog;
}
/** The conditional world payload accepted by the SDK cache merger. */
export type WorldStateUpdate = Partial<WorldState> & {
    stationMarkets?: StationMarkets | null;
    stationMarketDelta?: StationMarketDelta | null;
    chatMessagesBySession?: ChatMessagesBySession | null;
    chatMessagesDelta?: V1ChatMessagesDelta | null;
};
export {};

// errors.d.ts
import type { ErrorEnvelope } from "./generated/types.js";
export declare class PrayerApiError extends Error {
    readonly status: number;
    readonly code: string;
    readonly retryable: boolean;
    readonly details?: unknown | undefined;
    readonly requestId?: string | undefined;
    disposition?: ErrorEnvelope["error"]["disposition"];
    readonly retryAfterMs?: number;
    constructor(status: number, code: string, message: string, retryable: boolean, details?: unknown | undefined, requestId?: string | undefined, options?: ErrorOptions);
    static from(status: number, body: ErrorEnvelope): PrayerApiError;
    private static classify;
}
export declare class LaneBusyError extends PrayerApiError {
    constructor(status: number, body: ErrorEnvelope);
}
export declare class PrayerValidationError extends PrayerApiError {
    constructor(status: number, body: ErrorEnvelope);
}
export declare class PrayerAuthenticationError extends PrayerApiError {
    constructor(status: number, body: ErrorEnvelope);
}
export declare class PrayerNotFoundError extends PrayerApiError {
    constructor(status: number, body: ErrorEnvelope);
}
export declare class PrayerConnectionError extends Error {
    readonly cause?: unknown | undefined;
    constructor(message: string, cause?: unknown | undefined);
}
export declare class PrayerTimeoutError extends PrayerConnectionError {
    readonly timeoutMs: number;
    constructor(timeoutMs: number, cause?: unknown);
}
export declare class PrayerAbortError extends Error {
    readonly cause?: unknown | undefined;
    constructor(cause?: unknown | undefined);
}
export declare class PrayerCompatibilityError extends Error {
    constructor(message: string);
}
export declare const isLaneBusyError: (error: unknown) => error is LaneBusyError;
export declare const isNotFoundError: (error: unknown) => error is PrayerNotFoundError;
export declare const isValidationError: (error: unknown) => error is PrayerValidationError;
export declare const isAuthenticationError: (error: unknown) => error is PrayerAuthenticationError;
export declare const isRetryableError: (error: unknown) => error is PrayerApiError | PrayerConnectionError;

// transport.d.ts
export interface RequestOptions {
    waitForChange?: boolean;
    followRecovery?: boolean;
    signal?: AbortSignal;
    timeoutMs?: number;
}
export interface TransportOptions {
    startupTimeoutMs?: number;
    baseUrl: string;
    token?: string;
    fetch?: typeof globalThis.fetch;
    timeoutMs?: number;
    signal?: AbortSignal;
    headers?: Record<string, string>;
}
export declare class Transport {
    private readonly options;
    private readonly fetcher;
    constructor(options: TransportOptions);
    request<T>(path: string, init?: RequestInit, options?: RequestOptions): Promise<T>;
}

// index.d.ts
export * from "./actions.js";
export * from "./client.js";
export type * from "./conveniences.js";
export * from "./errors.js";
export type * from "./transport.js";
export * from "./jobs.js";

// api.d.ts
/** Advanced, generated HTTP client. Prefer the high-level root package API. */
export { PrayerApi } from "./generated/api.js";
export { Transport } from "./transport.js";

// types.d.ts
/** Generated HTTP wire contracts for advanced integrations. */
export type * from "./generated/types.js";

// generated/api.d.ts sha256:daca3a83155b294da392e7baf31818016a7d70ebd869bb6ec2ed41d964cf450f

// generated/types.d.ts sha256:5eb9627142b02816f78c980ee23a0de090a116eb2fdc5c07b805985be0681219
