/**
 * Declarative goal option types and runtime validators for Setpoint on Prayer.
 * Mirrors cahaseler/setpoint's @setpoint/protocol goals.ts plus Prayer-native
 * operations (passengers, shipments, facilities, crafting, atomic action batch).
 */

import type { PrayerAction } from "../prayer/types.js";
import { type RouteHop, validateRoute } from "./routes.js";

export interface TargetOrderSpec {
  itemId: string;
  side: "buy" | "sell";
  quantity: number;
  price: number;
  deliverTo?: string;
}

export interface SequenceStepSpec {
  type: Exclude<GoalType, "sequence">;
  options?: Record<string, unknown>;
}

export interface GoalOptionsMap {
  // --- Navigation & Docking Primitives ---
  "navigate-to-system": { targetSystemId: string; fuelReserve?: number; safe?: boolean };
  "navigate-to-identifier": { target: string };
  "navigate-via-route": {
    route: RouteHop[];
    fuelReserve?: number;
    targetPoiId?: string;
    dock?: boolean;
    roundTrip?: boolean;
    direct?: boolean;
  };
  "go-to-poi": { targetPoiId: string };
  "dock-at": { targetBaseId: string; targetPoiId?: string };
  "ensure-docked": Record<string, never>;
  "ensure-undocked": Record<string, never>;

  // --- Ship Service & Fitting Primitives ---
  "ensure-fueled": { targetFuel?: number; deltaFuel?: number; requireFull?: boolean };
  "pump-fuel-to-ship": { target: string; quantity?: number; item?: string };
  "ensure-repaired": Record<string, never>;
  "set-home": Record<string, never>;
  "install-mod": { moduleId: string; allowDuplicate?: boolean };
  "uninstall-mod": { moduleId: string };
  "use-item": { itemId: string; quantity?: number };

  // --- Cargo & Storage Primitives ---
  "sell-or-deposit-cargo": { depositTarget?: "personal" | "faction"; skipMarket?: boolean };
  "ensure-empty-cargo": { depositTarget?: "personal" | "faction" };
  "jettison-cargo": { itemId: string; quantity: number };
  "load-from-storage": { itemId: string; maxQuantity?: number };
  "deposit-to-storage": { itemId: string; quantity: number };
  "deposit-to-faction-storage": { itemId: string; quantity: number };
  "withdraw-from-faction-storage": { itemId: string; quantity?: number };
  "load-from-faction-storage": { itemId: string; maxQuantity?: number };
  "transfer-storage": {
    source: "self" | "faction";
    target: "self" | "faction";
    itemId: string;
    quantity?: number;
  };
  "transfer-ship": {
    shipId: string;
    source: "self" | "faction";
    target: "self" | "faction";
  };
  "ensure-credits-from-faction": { minCredits?: number };
  "withdraw-credits-from-faction": { quantity: number };
  "deposit-credits-to-faction": { quantity: number };
  "gift-to-player": {
    targetName: string;
    itemId?: string;
    quantity: number;
    credits?: boolean;
    from?: "cargo" | "storage";
    message?: string;
  };

  // --- Market Primitives ---
  "buy-items": {
    items: Array<{ itemId: string; maxPrice: number; maxQuantity?: number; deliverTo?: string }>;
  };
  "sell-items": {
    items: Array<{ itemId: string; quantity?: number; minPrice?: number }>;
  };
  "list-cargo-for-sale": {
    items: Array<{ itemId: string; minPrice: number }>;
  };
  "create-buy-order": { itemId: string; quantity: number; price: number; deliverTo?: string };
  "create-sell-order": { itemId: string; quantity: number; price: number };
  "cancel-orders": { orderIds: string[] };

  // --- Operations, Missions, Salvage, Passengers, Facilities ---
  scan: { target?: string };
  survey: Record<string, never>;
  "accept-mission": { missionId: string };
  "complete-mission": { missionId: string };
  "abandon-mission": { missionId: string };
  "salvage-wreck": { wreckId: string };
  "loot-wreck": { wreckId: string; itemId: string; quantity?: number };
  "tow-wreck": { wreckId: string };
  "dispose-towed-wreck": { disposition: "scrap" | "sell" | "release" };
  "load-passenger": { destination: string };
  "unload-passenger": { name: string; target?: string };
  "accept-shipment": {
    contractId?: string;
    shipmentId?: string;
    packageId?: string;
    originBaseId?: string;
    destinationBaseId?: string;
    baseReward?: number;
    failureDebt?: number;
    requiresHazmat?: boolean;
    shipperId?: string;
    shipperKind?: string;
    minimumDeadlineTicks?: number;
  };
  "deliver-shipment": {
    contractId?: string;
    shipmentId?: string;
    packageId?: string;
    destination?: string;
  };
  "facility-build": { facilityType: string; faction?: boolean };
  "facility-upgrade": { facilityId: string; facilityType: string; faction?: boolean };
  "facility-job-add": {
    facilityId: string;
    recipeId: string;
    source?: string;
    deliverTo?: string;
  };
  "commission-ship": {
    shipClass: string;
    provideMaterials?: boolean;
  };
  craft: {
    recipeId: string;
    quantity: number;
    facilityId?: string;
    source?: string;
    destination?: string;
    preset?: string;
  };
  /** Prayer-native atomic action batch escape hatch for plugins. */
  "execute-actions": {
    actions: PrayerAction[];
    mutating?: boolean;
    description?: string;
  };

  // --- Compounds ---
  "mine-until-full": { resource?: string; fullThreshold?: number; maxAttempts?: number };
  "mine-with-jettison": {
    resource?: string;
    junkItemIds: string[];
    fullThreshold?: number;
    maxAttempts?: number;
    maxJettisonRounds?: number;
  };
  "prepare-at-station": {
    systemId: string;
    poiId: string;
    baseId: string;
    refuel?: boolean;
    requireFullFuel?: boolean;
    repair?: boolean;
    cashSource?: "faction";
    minCredits?: number;
    route?: RouteHop[];
    fuelReserve?: number;
  };
  "sell-at-station": {
    systemId: string;
    stationPoiId: string;
    baseId: string;
    refuel?: boolean;
    repair?: boolean;
    depositTarget?: "personal" | "faction";
    skipMarket?: boolean;
    cashSource?: "faction";
    minCredits?: number;
  };
  "mining-run": {
    systemId: string;
    beltPoiId: string;
    resource?: string;
    fullThreshold?: number;
    maxAttempts?: number;
  };
  "enhanced-mining-run": {
    systemId: string;
    beltPoiId: string;
    resource?: string;
    junkItemIds: string[];
    fullThreshold?: number;
    maxAttempts?: number;
    maxJettisonRounds?: number;
  };
  "buy-at-station": {
    systemId: string;
    poiId: string;
    baseId: string;
    items: Array<{ itemId: string; maxPrice: number; maxQuantity?: number; deliverTo?: string }>;
    refuel?: boolean;
  };
  "sell-at-station-priced": {
    systemId: string;
    stationPoiId: string;
    baseId: string;
    items: Array<{ itemId: string; minPrice: number }>;
    refuel?: boolean;
  };
  "load-at-station": {
    systemId: string;
    poiId: string;
    baseId: string;
    sourceType: "personal-storage" | "faction-storage" | "market";
    items: Array<{ itemId: string; quantity?: number; maxPrice?: number }>;
    refuel?: boolean;
  };
  "unload-at-station": {
    systemId: string;
    poiId: string;
    baseId: string;
    destType: "personal-storage" | "faction-storage" | "gift" | "market";
    targetPlayer?: string;
    items?: Array<{ itemId: string; minPrice?: number }>;
    refuel?: boolean;
  };
  "transfer-storage-to-faction": { excludeCredits?: boolean };
  "fuel-rescue": {
    systemId: string;
    poiId: string;
    targetUsername: string;
    itemId?: string;
    quantity?: number;
  };
  "process-towed-wreck": {
    yardSystemId: string;
    yardPoiId: string;
    yardBaseId: string;
    disposition?: "scrap" | "sell";
    storageTarget?: "personal" | "faction";
  };

  // --- Reconciling Ensure-* Compounds ---
  "ensure-cargo": {
    systemId: string;
    poiId: string;
    baseId: string;
    items: Array<{ itemId: string; quantity: number }>;
    source?: "faction" | "personal";
    surplusTo?: "faction" | "personal" | "keep";
    unlisted?: "deposit" | "keep";
  };
  "ensure-hull": {
    systemId: string;
    poiId: string;
    baseId: string;
    shipId?: string;
    shipClass?: string;
    source?: "personal" | "garage";
  };
  "ensure-loadout": {
    systemId: string;
    poiId: string;
    baseId: string;
    modules: string[];
    uninstalledStorage?: "personal" | "faction" | "cargo";
    phase?: "strip" | "fit" | "both";
  };
  "ensure-marketbook": {
    targetOrders: TargetOrderSpec[];
    priceTolerance?: number;
    toleranceMode?: "absolute" | "ratio";
    cancelUnmatched?: boolean;
  };

  // --- Atomic Multi-Step Pipeline ---
  sequence: {
    steps: SequenceStepSpec[];
    name?: string;
  };
}

export type GoalType = keyof GoalOptionsMap;

export const GOAL_TYPES: readonly GoalType[] = [
  "navigate-to-system",
  "navigate-to-identifier",
  "navigate-via-route",
  "go-to-poi",
  "dock-at",
  "ensure-docked",
  "ensure-undocked",
  "ensure-fueled",
  "pump-fuel-to-ship",
  "ensure-repaired",
  "set-home",
  "install-mod",
  "uninstall-mod",
  "use-item",
  "sell-or-deposit-cargo",
  "ensure-empty-cargo",
  "jettison-cargo",
  "load-from-storage",
  "deposit-to-storage",
  "deposit-to-faction-storage",
  "withdraw-from-faction-storage",
  "load-from-faction-storage",
  "transfer-storage",
  "transfer-ship",
  "ensure-credits-from-faction",
  "withdraw-credits-from-faction",
  "deposit-credits-to-faction",
  "gift-to-player",
  "buy-items",
  "sell-items",
  "list-cargo-for-sale",
  "create-buy-order",
  "create-sell-order",
  "cancel-orders",
  "scan",
  "survey",
  "accept-mission",
  "complete-mission",
  "abandon-mission",
  "salvage-wreck",
  "loot-wreck",
  "tow-wreck",
  "dispose-towed-wreck",
  "load-passenger",
  "unload-passenger",
  "accept-shipment",
  "deliver-shipment",
  "facility-build",
  "facility-upgrade",
  "facility-job-add",
  "commission-ship",
  "craft",
  "execute-actions",
  "mine-until-full",
  "mine-with-jettison",
  "prepare-at-station",
  "sell-at-station",
  "mining-run",
  "enhanced-mining-run",
  "buy-at-station",
  "sell-at-station-priced",
  "load-at-station",
  "unload-at-station",
  "transfer-storage-to-faction",
  "fuel-rescue",
  "process-towed-wreck",
  "ensure-cargo",
  "ensure-hull",
  "ensure-loadout",
  "ensure-marketbook",
  "sequence",
] as const;

export const DEPRECATED_GOAL_TYPES = [
  "craft-batch",
  "craft-from-faction",
  "crafting",
] as const;

export function deprecatedGoalMessage(type: string): string | undefined {
  if ((DEPRECATED_GOAL_TYPES as readonly string[]).includes(type)) {
    return `DEPRECATED: '${type}' was replaced by the Prayer-backed 'craft' goal or atomic 'execute-actions'.`;
  }
  return undefined;
}

export class GoalValidationError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "GoalValidationError";
  }
}

function asRecord(value: unknown, label: string): Record<string, unknown> {
  if (value === undefined) return {};
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new GoalValidationError(`${label} must be an object`);
  }
  return value as Record<string, unknown>;
}

function reqString(obj: Record<string, unknown>, key: string): string {
  const v = obj[key];
  if (typeof v !== "string" || v.trim().length === 0) {
    throw new GoalValidationError(`'${key}' must be a non-empty string`);
  }
  return v;
}

function optString(obj: Record<string, unknown>, key: string): string | undefined {
  const v = obj[key];
  if (v === undefined) return undefined;
  if (typeof v !== "string") throw new GoalValidationError(`'${key}' must be a string`);
  return v;
}

function reqNumber(obj: Record<string, unknown>, key: string, min?: number): number {
  const v = obj[key];
  if (typeof v !== "number" || !Number.isFinite(v)) {
    throw new GoalValidationError(`'${key}' must be a finite number`);
  }
  if (min !== undefined && v < min) {
    throw new GoalValidationError(`'${key}' must be >= ${min}`);
  }
  return v;
}

function optNumber(obj: Record<string, unknown>, key: string, min?: number): number | undefined {
  const v = obj[key];
  if (v === undefined) return undefined;
  if (typeof v !== "number" || !Number.isFinite(v)) {
    throw new GoalValidationError(`'${key}' must be a finite number`);
  }
  if (min !== undefined && v < min) {
    throw new GoalValidationError(`'${key}' must be >= ${min}`);
  }
  return v;
}

function optBool(obj: Record<string, unknown>, key: string): boolean | undefined {
  const v = obj[key];
  if (v === undefined) return undefined;
  if (typeof v !== "boolean") throw new GoalValidationError(`'${key}' must be a boolean`);
  return v;
}

function optEnum<const T extends readonly string[]>(
  obj: Record<string, unknown>,
  key: string,
  allowed: T,
): T[number] | undefined {
  const v = obj[key];
  if (v === undefined) return undefined;
  if (typeof v !== "string" || !allowed.includes(v)) {
    throw new GoalValidationError(`'${key}' must be one of: ${allowed.join(", ")}`);
  }
  return v as T[number];
}

function reqEnum<const T extends readonly string[]>(
  obj: Record<string, unknown>,
  key: string,
  allowed: T,
): T[number] {
  const v = optEnum(obj, key, allowed);
  if (v === undefined) {
    throw new GoalValidationError(`'${key}' is required and must be one of: ${allowed.join(", ")}`);
  }
  return v;
}

function reqStringArray(obj: Record<string, unknown>, key: string, nonEmpty = false): string[] {
  const v = obj[key];
  if (!Array.isArray(v) || v.some((x) => typeof x !== "string")) {
    throw new GoalValidationError(`'${key}' must be an array of strings`);
  }
  if (nonEmpty && v.length === 0) {
    throw new GoalValidationError(`'${key}' must not be empty`);
  }
  return v as string[];
}

export function isGoalType(type: string): type is GoalType {
  return (GOAL_TYPES as readonly string[]).includes(type);
}

/** Validate and normalize options for a given goal type. Throws GoalValidationError on invalid input. */
export function validateGoalOptions<T extends GoalType>(
  type: T,
  raw: unknown,
): GoalOptionsMap[T] {
  const o = asRecord(raw, `${type} options`);

  switch (type) {
    case "navigate-to-system":
      return {
        targetSystemId: reqString(o, "targetSystemId"),
        ...(optNumber(o, "fuelReserve", 0) !== undefined
          ? { fuelReserve: optNumber(o, "fuelReserve", 0) }
          : {}),
        ...(optBool(o, "safe") !== undefined ? { safe: optBool(o, "safe") } : {}),
      } as GoalOptionsMap[T];

    case "navigate-via-route":
      try {
        return {
          route: validateRoute(o["route"], "route"),
          ...(optNumber(o, "fuelReserve", 0) !== undefined
            ? { fuelReserve: optNumber(o, "fuelReserve", 0) }
            : {}),
          ...(optString(o, "targetPoiId") !== undefined ? { targetPoiId: optString(o, "targetPoiId") } : {}),
          ...(optBool(o, "dock") !== undefined ? { dock: optBool(o, "dock") } : {}),
          ...(optBool(o, "roundTrip") !== undefined ? { roundTrip: optBool(o, "roundTrip") } : {}),
          ...(optBool(o, "direct") !== undefined ? { direct: optBool(o, "direct") } : {}),
        } as GoalOptionsMap[T];
      } catch (err) {
        throw new GoalValidationError(err instanceof Error ? err.message : String(err));
      }

    case "go-to-poi":
      return { targetPoiId: reqString(o, "targetPoiId") } as GoalOptionsMap[T];

    case "navigate-to-identifier":
      return { target: reqString(o, "target") } as GoalOptionsMap[T];

    case "dock-at":
      return {
        targetBaseId: reqString(o, "targetBaseId"),
        ...(optString(o, "targetPoiId") !== undefined ? { targetPoiId: optString(o, "targetPoiId") } : {}),
      } as GoalOptionsMap[T];

    case "ensure-docked":
    case "ensure-undocked":
    case "ensure-repaired":
    case "set-home":
    case "survey":
      return {} as GoalOptionsMap[T];

    case "ensure-fueled":
      return {
        ...(optNumber(o, "targetFuel", 0) !== undefined ? { targetFuel: optNumber(o, "targetFuel", 0) } : {}),
        ...(optNumber(o, "deltaFuel", 1) !== undefined ? { deltaFuel: optNumber(o, "deltaFuel", 1) } : {}),
        ...(optBool(o, "requireFull") !== undefined ? { requireFull: optBool(o, "requireFull") } : {}),
      } as GoalOptionsMap[T];

    case "pump-fuel-to-ship":
      return {
        target: reqString(o, "target"),
        ...(optNumber(o, "quantity", 1) !== undefined ? { quantity: optNumber(o, "quantity", 1) } : {}),
        ...(optString(o, "item") !== undefined ? { item: optString(o, "item") } : {}),
      } as GoalOptionsMap[T];

    case "install-mod":
      return {
        moduleId: reqString(o, "moduleId"),
        ...(optBool(o, "allowDuplicate") !== undefined ? { allowDuplicate: optBool(o, "allowDuplicate") } : {}),
      } as GoalOptionsMap[T];

    case "uninstall-mod":
      return { moduleId: reqString(o, "moduleId") } as GoalOptionsMap[T];

    case "use-item":
      return {
        itemId: reqString(o, "itemId"),
        ...(optNumber(o, "quantity", 1) !== undefined ? { quantity: optNumber(o, "quantity", 1) } : {}),
      } as GoalOptionsMap[T];

    case "sell-or-deposit-cargo":
      return {
        ...(optEnum(o, "depositTarget", ["personal", "faction"]) !== undefined
          ? { depositTarget: optEnum(o, "depositTarget", ["personal", "faction"]) }
          : {}),
        ...(optBool(o, "skipMarket") !== undefined ? { skipMarket: optBool(o, "skipMarket") } : {}),
      } as GoalOptionsMap[T];

    case "ensure-empty-cargo":
      return {
        ...(optEnum(o, "depositTarget", ["personal", "faction"]) !== undefined
          ? { depositTarget: optEnum(o, "depositTarget", ["personal", "faction"]) }
          : {}),
      } as GoalOptionsMap[T];

    case "jettison-cargo":
    case "deposit-to-storage":
    case "deposit-to-faction-storage":
      return {
        itemId: reqString(o, "itemId"),
        quantity: reqNumber(o, "quantity", 1),
      } as GoalOptionsMap[T];

    case "load-from-storage":
    case "load-from-faction-storage":
      return {
        itemId: reqString(o, "itemId"),
        ...(optNumber(o, "maxQuantity", 1) !== undefined ? { maxQuantity: optNumber(o, "maxQuantity", 1) } : {}),
      } as GoalOptionsMap[T];

    case "withdraw-from-faction-storage":
      return {
        itemId: reqString(o, "itemId"),
        ...(optNumber(o, "quantity", 1) !== undefined ? { quantity: optNumber(o, "quantity", 1) } : {}),
      } as GoalOptionsMap[T];

    case "transfer-storage":
      return {
        source: reqEnum(o, "source", ["self", "faction"]),
        target: reqEnum(o, "target", ["self", "faction"]),
        itemId: reqString(o, "itemId"),
        ...(optNumber(o, "quantity", 1) !== undefined ? { quantity: optNumber(o, "quantity", 1) } : {}),
      } as GoalOptionsMap[T];

    case "transfer-ship":
      return {
        shipId: reqString(o, "shipId"),
        source: reqEnum(o, "source", ["self", "faction"]),
        target: reqEnum(o, "target", ["self", "faction"]),
      } as GoalOptionsMap[T];

    case "ensure-credits-from-faction":
      return {
        ...(optNumber(o, "minCredits", 0) !== undefined ? { minCredits: optNumber(o, "minCredits", 0) } : {}),
      } as GoalOptionsMap[T];

    case "withdraw-credits-from-faction":
    case "deposit-credits-to-faction":
      return { quantity: reqNumber(o, "quantity", 1) } as GoalOptionsMap[T];

    case "gift-to-player": {
      const credits = optBool(o, "credits");
      const itemId = optString(o, "itemId");
      if (!credits && !itemId) {
        throw new GoalValidationError("gift-to-player requires either 'itemId' or 'credits: true'");
      }
      return {
        targetName: reqString(o, "targetName"),
        quantity: reqNumber(o, "quantity", 1),
        ...(itemId !== undefined ? { itemId } : {}),
        ...(credits !== undefined ? { credits } : {}),
        ...(optEnum(o, "from", ["cargo", "storage"]) !== undefined ? { from: optEnum(o, "from", ["cargo", "storage"]) } : {}),
        ...(optString(o, "message") !== undefined ? { message: optString(o, "message") } : {}),
      } as GoalOptionsMap[T];
    }

    case "buy-items": {
      const rawItems = o["items"];
      if (!Array.isArray(rawItems) || rawItems.length === 0) {
        throw new GoalValidationError("'items' must be a non-empty array");
      }
      const items = rawItems.map((entry, idx) => {
        const rec = asRecord(entry, `items[${idx}]`);
        return {
          itemId: reqString(rec, "itemId"),
          maxPrice: reqNumber(rec, "maxPrice", 0),
          ...(optNumber(rec, "maxQuantity", 1) !== undefined
            ? { maxQuantity: optNumber(rec, "maxQuantity", 1) }
            : {}),
          ...(optString(rec, "deliverTo") !== undefined ? { deliverTo: optString(rec, "deliverTo") } : {}),
        };
      });
      return { items } as GoalOptionsMap[T];
    }

    case "sell-items": {
      const rawItems = o["items"];
      if (!Array.isArray(rawItems) || rawItems.length === 0) {
        throw new GoalValidationError("'items' must be a non-empty array");
      }
      const items = rawItems.map((entry, idx) => {
        const rec = asRecord(entry, `items[${idx}]`);
        return {
          itemId: reqString(rec, "itemId"),
          ...(optNumber(rec, "quantity", 1) !== undefined ? { quantity: optNumber(rec, "quantity", 1) } : {}),
          ...(optNumber(rec, "minPrice", 0) !== undefined ? { minPrice: optNumber(rec, "minPrice", 0) } : {}),
        };
      });
      return { items } as GoalOptionsMap[T];
    }

    case "list-cargo-for-sale": {
      const rawItems = o["items"];
      if (!Array.isArray(rawItems) || rawItems.length === 0) {
        throw new GoalValidationError("'items' must be a non-empty array");
      }
      const items = rawItems.map((entry, idx) => {
        const rec = asRecord(entry, `items[${idx}]`);
        return { itemId: reqString(rec, "itemId"), minPrice: reqNumber(rec, "minPrice", 0) };
      });
      return { items } as GoalOptionsMap[T];
    }

    case "create-buy-order":
      return {
        itemId: reqString(o, "itemId"),
        quantity: reqNumber(o, "quantity", 1),
        price: reqNumber(o, "price", 1),
        ...(optString(o, "deliverTo") !== undefined ? { deliverTo: optString(o, "deliverTo") } : {}),
      } as GoalOptionsMap[T];

    case "create-sell-order":
      return {
        itemId: reqString(o, "itemId"),
        quantity: reqNumber(o, "quantity", 1),
        price: reqNumber(o, "price", 1),
      } as GoalOptionsMap[T];

    case "cancel-orders":
      return { orderIds: reqStringArray(o, "orderIds") } as GoalOptionsMap[T];

    case "scan":
      return {
        ...(optString(o, "target") !== undefined ? { target: optString(o, "target") } : {}),
      } as GoalOptionsMap[T];

    case "accept-mission":
    case "complete-mission":
    case "abandon-mission":
      return { missionId: reqString(o, "missionId") } as GoalOptionsMap[T];

    case "salvage-wreck":
    case "tow-wreck":
      return { wreckId: reqString(o, "wreckId") } as GoalOptionsMap[T];

    case "loot-wreck":
      return {
        wreckId: reqString(o, "wreckId"),
        itemId: reqString(o, "itemId"),
        ...(optNumber(o, "quantity", 1) !== undefined ? { quantity: optNumber(o, "quantity", 1) } : {}),
      } as GoalOptionsMap[T];

    case "dispose-towed-wreck":
      return { disposition: reqEnum(o, "disposition", ["scrap", "sell", "release"]) } as GoalOptionsMap[T];

    case "load-passenger":
      return { destination: reqString(o, "destination") } as GoalOptionsMap[T];

    case "unload-passenger":
      return {
        name: reqString(o, "name"),
        ...(optString(o, "target") !== undefined ? { target: optString(o, "target") } : {}),
      } as GoalOptionsMap[T];

    case "accept-shipment": {
      const contractId = optString(o, "contractId");
      const shipmentId = optString(o, "shipmentId");
      if ((!contractId || !contractId.trim()) && (!shipmentId || !shipmentId.trim())) {
        throw new GoalValidationError("accept-shipment requires 'contractId' or 'shipmentId'");
      }
      return {
        ...(contractId ? { contractId } : {}),
        ...(shipmentId ? { shipmentId } : {}),
        ...(optString(o, "packageId") !== undefined ? { packageId: optString(o, "packageId") } : {}),
        ...(optString(o, "originBaseId") !== undefined ? { originBaseId: optString(o, "originBaseId") } : {}),
        ...(optString(o, "destinationBaseId") !== undefined ? { destinationBaseId: optString(o, "destinationBaseId") } : {}),
        ...(optNumber(o, "baseReward", 0) !== undefined ? { baseReward: optNumber(o, "baseReward", 0) } : {}),
        ...(optNumber(o, "failureDebt", 0) !== undefined ? { failureDebt: optNumber(o, "failureDebt", 0) } : {}),
        ...(optBool(o, "requiresHazmat") !== undefined ? { requiresHazmat: optBool(o, "requiresHazmat") } : {}),
        ...(optString(o, "shipperId") !== undefined ? { shipperId: optString(o, "shipperId") } : {}),
        ...(optString(o, "shipperKind") !== undefined ? { shipperKind: optString(o, "shipperKind") } : {}),
        ...(optNumber(o, "minimumDeadlineTicks", 0) !== undefined
          ? { minimumDeadlineTicks: optNumber(o, "minimumDeadlineTicks", 0) }
          : {}),
      } as GoalOptionsMap[T];
    }

    case "deliver-shipment": {
      const contractId = optString(o, "contractId");
      const shipmentId = optString(o, "shipmentId");
      const packageId = optString(o, "packageId");
      if (
        (!contractId || !contractId.trim()) &&
        (!shipmentId || !shipmentId.trim()) &&
        (!packageId || !packageId.trim())
      ) {
        throw new GoalValidationError("deliver-shipment requires 'contractId', 'shipmentId', or 'packageId'");
      }
      return {
        ...(contractId ? { contractId } : {}),
        ...(shipmentId ? { shipmentId } : {}),
        ...(packageId ? { packageId } : {}),
        ...(optString(o, "destination") !== undefined ? { destination: optString(o, "destination") } : {}),
      } as GoalOptionsMap[T];
    }

    case "facility-build":
      return {
        facilityType: reqString(o, "facilityType"),
        ...(optBool(o, "faction") !== undefined ? { faction: optBool(o, "faction") } : {}),
      } as GoalOptionsMap[T];

    case "facility-upgrade":
      return {
        facilityId: reqString(o, "facilityId"),
        facilityType: reqString(o, "facilityType"),
        ...(optBool(o, "faction") !== undefined ? { faction: optBool(o, "faction") } : {}),
      } as GoalOptionsMap[T];

    case "facility-job-add":
      return {
        facilityId: reqString(o, "facilityId"),
        recipeId: reqString(o, "recipeId"),
        ...(optString(o, "source") !== undefined ? { source: optString(o, "source") } : {}),
        ...(optString(o, "deliverTo") !== undefined ? { deliverTo: optString(o, "deliverTo") } : {}),
      } as GoalOptionsMap[T];

    case "commission-ship":
      return {
        shipClass: reqString(o, "shipClass"),
        ...(optBool(o, "provideMaterials") !== undefined ? { provideMaterials: optBool(o, "provideMaterials") } : {}),
      } as GoalOptionsMap[T];

    case "craft":
      return {
        recipeId: reqString(o, "recipeId"),
        quantity: reqNumber(o, "quantity", 1),
        ...(optString(o, "facilityId") !== undefined ? { facilityId: optString(o, "facilityId") } : {}),
        ...(optString(o, "source") !== undefined ? { source: optString(o, "source") } : {}),
        ...(optString(o, "destination") !== undefined ? { destination: optString(o, "destination") } : {}),
        ...(optString(o, "preset") !== undefined ? { preset: optString(o, "preset") } : {}),
      } as GoalOptionsMap[T];

    case "execute-actions": {
      const actions = o["actions"];
      if (!Array.isArray(actions) || actions.length === 0) {
        throw new GoalValidationError("'actions' must be a non-empty array of Prayer actions");
      }
      return {
        actions: actions as PrayerAction[],
        ...(optBool(o, "mutating") !== undefined ? { mutating: optBool(o, "mutating") } : {}),
        ...(optString(o, "description") !== undefined ? { description: optString(o, "description") } : {}),
      } as GoalOptionsMap[T];
    }

    case "mine-until-full":
      return {
        ...(optString(o, "resource") !== undefined ? { resource: optString(o, "resource") } : {}),
        ...(optNumber(o, "fullThreshold", 0) !== undefined
          ? { fullThreshold: optNumber(o, "fullThreshold", 0) }
          : {}),
        ...(optNumber(o, "maxAttempts", 1) !== undefined ? { maxAttempts: optNumber(o, "maxAttempts", 1) } : {}),
      } as GoalOptionsMap[T];

    case "mine-with-jettison":
      return {
        ...(optString(o, "resource") !== undefined ? { resource: optString(o, "resource") } : {}),
        junkItemIds: reqStringArray(o, "junkItemIds"),
        ...(optNumber(o, "fullThreshold", 0) !== undefined
          ? { fullThreshold: optNumber(o, "fullThreshold", 0) }
          : {}),
        ...(optNumber(o, "maxAttempts", 1) !== undefined ? { maxAttempts: optNumber(o, "maxAttempts", 1) } : {}),
        ...(optNumber(o, "maxJettisonRounds", 1) !== undefined
          ? { maxJettisonRounds: optNumber(o, "maxJettisonRounds", 1) }
          : {}),
      } as GoalOptionsMap[T];

    case "prepare-at-station":
      return {
        systemId: reqString(o, "systemId"),
        poiId: reqString(o, "poiId"),
        baseId: reqString(o, "baseId"),
        ...(optBool(o, "refuel") !== undefined ? { refuel: optBool(o, "refuel") } : {}),
        ...(optBool(o, "requireFullFuel") !== undefined
          ? { requireFullFuel: optBool(o, "requireFullFuel") }
          : {}),
        ...(optBool(o, "repair") !== undefined ? { repair: optBool(o, "repair") } : {}),
        ...(optEnum(o, "cashSource", ["faction"]) !== undefined
          ? { cashSource: optEnum(o, "cashSource", ["faction"]) }
          : {}),
        ...(optNumber(o, "minCredits", 0) !== undefined ? { minCredits: optNumber(o, "minCredits", 0) } : {}),
        ...(o["route"] !== undefined ? { route: validateRoute(o["route"], "route") } : {}),
        ...(optNumber(o, "fuelReserve", 0) !== undefined ? { fuelReserve: optNumber(o, "fuelReserve", 0) } : {}),
      } as GoalOptionsMap[T];

    case "sell-at-station":
      return {
        systemId: reqString(o, "systemId"),
        stationPoiId: reqString(o, "stationPoiId"),
        baseId: reqString(o, "baseId"),
        ...(optBool(o, "refuel") !== undefined ? { refuel: optBool(o, "refuel") } : {}),
        ...(optBool(o, "repair") !== undefined ? { repair: optBool(o, "repair") } : {}),
        ...(optEnum(o, "depositTarget", ["personal", "faction"]) !== undefined
          ? { depositTarget: optEnum(o, "depositTarget", ["personal", "faction"]) }
          : {}),
        ...(optBool(o, "skipMarket") !== undefined ? { skipMarket: optBool(o, "skipMarket") } : {}),
        ...(optEnum(o, "cashSource", ["faction"]) !== undefined
          ? { cashSource: optEnum(o, "cashSource", ["faction"]) }
          : {}),
        ...(optNumber(o, "minCredits", 0) !== undefined ? { minCredits: optNumber(o, "minCredits", 0) } : {}),
      } as GoalOptionsMap[T];

    case "mining-run":
      return {
        systemId: reqString(o, "systemId"),
        beltPoiId: reqString(o, "beltPoiId"),
        ...(optString(o, "resource") !== undefined ? { resource: optString(o, "resource") } : {}),
        ...(optNumber(o, "fullThreshold", 0) !== undefined
          ? { fullThreshold: optNumber(o, "fullThreshold", 0) }
          : {}),
        ...(optNumber(o, "maxAttempts", 1) !== undefined ? { maxAttempts: optNumber(o, "maxAttempts", 1) } : {}),
      } as GoalOptionsMap[T];

    case "enhanced-mining-run":
      return {
        systemId: reqString(o, "systemId"),
        beltPoiId: reqString(o, "beltPoiId"),
        ...(optString(o, "resource") !== undefined ? { resource: optString(o, "resource") } : {}),
        junkItemIds: reqStringArray(o, "junkItemIds"),
        ...(optNumber(o, "fullThreshold", 0) !== undefined
          ? { fullThreshold: optNumber(o, "fullThreshold", 0) }
          : {}),
        ...(optNumber(o, "maxAttempts", 1) !== undefined ? { maxAttempts: optNumber(o, "maxAttempts", 1) } : {}),
        ...(optNumber(o, "maxJettisonRounds", 1) !== undefined
          ? { maxJettisonRounds: optNumber(o, "maxJettisonRounds", 1) }
          : {}),
      } as GoalOptionsMap[T];

    case "buy-at-station": {
      const { items } = validateGoalOptions("buy-items", { items: o["items"] });
      return {
        systemId: reqString(o, "systemId"),
        poiId: reqString(o, "poiId"),
        baseId: reqString(o, "baseId"),
        items,
        ...(optBool(o, "refuel") !== undefined ? { refuel: optBool(o, "refuel") } : {}),
      } as GoalOptionsMap[T];
    }

    case "sell-at-station-priced": {
      const { items } = validateGoalOptions("list-cargo-for-sale", { items: o["items"] });
      return {
        systemId: reqString(o, "systemId"),
        stationPoiId: reqString(o, "stationPoiId"),
        baseId: reqString(o, "baseId"),
        items,
        ...(optBool(o, "refuel") !== undefined ? { refuel: optBool(o, "refuel") } : {}),
      } as GoalOptionsMap[T];
    }

    case "load-at-station": {
      const rawItems = o["items"];
      if (!Array.isArray(rawItems) || rawItems.length === 0) {
        throw new GoalValidationError("'items' must be a non-empty array");
      }
      const items = rawItems.map((entry, idx) => {
        const rec = asRecord(entry, `items[${idx}]`);
        return {
          itemId: reqString(rec, "itemId"),
          ...(optNumber(rec, "quantity", 1) !== undefined ? { quantity: optNumber(rec, "quantity", 1) } : {}),
          ...(optNumber(rec, "maxPrice", 0) !== undefined ? { maxPrice: optNumber(rec, "maxPrice", 0) } : {}),
        };
      });
      return {
        systemId: reqString(o, "systemId"),
        poiId: reqString(o, "poiId"),
        baseId: reqString(o, "baseId"),
        sourceType: reqEnum(o, "sourceType", ["personal-storage", "faction-storage", "market"]),
        items,
        ...(optBool(o, "refuel") !== undefined ? { refuel: optBool(o, "refuel") } : {}),
      } as GoalOptionsMap[T];
    }

    case "unload-at-station": {
      const destType = reqEnum(o, "destType", [
        "personal-storage",
        "faction-storage",
        "gift",
        "market",
      ]);
      const targetPlayer = optString(o, "targetPlayer");
      if (destType === "gift" && !targetPlayer) {
        throw new GoalValidationError("'targetPlayer' is required when destType is 'gift'");
      }
      const rawItems = o["items"];
      const items =
        rawItems === undefined
          ? undefined
          : Array.isArray(rawItems)
            ? rawItems.map((entry, idx) => {
                const rec = asRecord(entry, `items[${idx}]`);
                return {
                  itemId: reqString(rec, "itemId"),
                  ...(optNumber(rec, "minPrice", 0) !== undefined
                    ? { minPrice: optNumber(rec, "minPrice", 0) }
                    : {}),
                };
              })
            : (() => {
                throw new GoalValidationError("'items' must be an array");
              })();
      return {
        systemId: reqString(o, "systemId"),
        poiId: reqString(o, "poiId"),
        baseId: reqString(o, "baseId"),
        destType,
        ...(targetPlayer !== undefined ? { targetPlayer } : {}),
        ...(items !== undefined ? { items } : {}),
        ...(optBool(o, "refuel") !== undefined ? { refuel: optBool(o, "refuel") } : {}),
      } as GoalOptionsMap[T];
    }

    case "transfer-storage-to-faction":
      return {
        ...(optBool(o, "excludeCredits") !== undefined ? { excludeCredits: optBool(o, "excludeCredits") } : {}),
      } as GoalOptionsMap[T];

    case "fuel-rescue":
      return {
        systemId: reqString(o, "systemId"),
        poiId: reqString(o, "poiId"),
        targetUsername: reqString(o, "targetUsername"),
        ...(optString(o, "itemId") !== undefined ? { itemId: optString(o, "itemId") } : {}),
        ...(optNumber(o, "quantity", 1) !== undefined ? { quantity: optNumber(o, "quantity", 1) } : {}),
      } as GoalOptionsMap[T];

    case "process-towed-wreck":
      return {
        yardSystemId: reqString(o, "yardSystemId"),
        yardPoiId: reqString(o, "yardPoiId"),
        yardBaseId: reqString(o, "yardBaseId"),
        ...(optEnum(o, "disposition", ["scrap", "sell"]) !== undefined
          ? { disposition: optEnum(o, "disposition", ["scrap", "sell"]) }
          : {}),
        ...(optEnum(o, "storageTarget", ["personal", "faction"]) !== undefined
          ? { storageTarget: optEnum(o, "storageTarget", ["personal", "faction"]) }
          : {}),
      } as GoalOptionsMap[T];

    case "ensure-cargo": {
      const rawItems = o["items"];
      if (!Array.isArray(rawItems)) throw new GoalValidationError("'items' must be an array");
      const items = rawItems.map((entry, idx) => {
        const rec = asRecord(entry, `items[${idx}]`);
        return { itemId: reqString(rec, "itemId"), quantity: reqNumber(rec, "quantity", 0) };
      });
      return {
        systemId: reqString(o, "systemId"),
        poiId: reqString(o, "poiId"),
        baseId: reqString(o, "baseId"),
        items,
        ...(optEnum(o, "source", ["faction", "personal"]) !== undefined
          ? { source: optEnum(o, "source", ["faction", "personal"]) }
          : {}),
        ...(optEnum(o, "surplusTo", ["faction", "personal", "keep"]) !== undefined
          ? { surplusTo: optEnum(o, "surplusTo", ["faction", "personal", "keep"]) }
          : {}),
        ...(optEnum(o, "unlisted", ["deposit", "keep"]) !== undefined
          ? { unlisted: optEnum(o, "unlisted", ["deposit", "keep"]) }
          : {}),
      } as GoalOptionsMap[T];
    }

    case "ensure-hull": {
      const shipId = optString(o, "shipId");
      const shipClass = optString(o, "shipClass");
      if (!shipId && !shipClass) {
        throw new GoalValidationError("'ensure-hull' requires at least one of 'shipId' or 'shipClass'");
      }
      return {
        systemId: reqString(o, "systemId"),
        poiId: reqString(o, "poiId"),
        baseId: reqString(o, "baseId"),
        ...(shipId !== undefined ? { shipId } : {}),
        ...(shipClass !== undefined ? { shipClass } : {}),
        ...(optEnum(o, "source", ["personal", "garage"]) !== undefined
          ? { source: optEnum(o, "source", ["personal", "garage"]) }
          : {}),
      } as GoalOptionsMap[T];
    }

    case "ensure-loadout": {
      if ("ammo" in o && o["ammo"] !== undefined) {
        throw new GoalValidationError(
          "'ammo' was removed from ensure-loadout — manage ammunition separately via ensure-cargo",
        );
      }
      return {
        systemId: reqString(o, "systemId"),
        poiId: reqString(o, "poiId"),
        baseId: reqString(o, "baseId"),
        modules: reqStringArray(o, "modules"),
        ...(optEnum(o, "uninstalledStorage", ["personal", "faction", "cargo"]) !== undefined
          ? { uninstalledStorage: optEnum(o, "uninstalledStorage", ["personal", "faction", "cargo"]) }
          : {}),
        ...(optEnum(o, "phase", ["strip", "fit", "both"]) !== undefined
          ? { phase: optEnum(o, "phase", ["strip", "fit", "both"]) }
          : {}),
      } as GoalOptionsMap[T];
    }

    case "ensure-marketbook": {
      const rawTargets = o["targetOrders"];
      if (!Array.isArray(rawTargets) || rawTargets.length === 0) {
        throw new GoalValidationError("'targetOrders' must be a non-empty array");
      }
      const targetOrders: TargetOrderSpec[] = rawTargets.map((entry, idx) => {
        const rec = asRecord(entry, `targetOrders[${idx}]`);
        return {
          itemId: reqString(rec, "itemId"),
          side: reqEnum(rec, "side", ["buy", "sell"]),
          quantity: reqNumber(rec, "quantity", 1),
          price: reqNumber(rec, "price", 1),
          ...(optString(rec, "deliverTo") !== undefined ? { deliverTo: optString(rec, "deliverTo") } : {}),
        };
      });
      const toleranceMode = optEnum(o, "toleranceMode", ["absolute", "ratio"]);
      const priceTolerance = optNumber(o, "priceTolerance", 0);
      if (toleranceMode === "ratio" && priceTolerance !== undefined && priceTolerance > 1) {
        throw new GoalValidationError("'priceTolerance' must be between 0 and 1 when toleranceMode is 'ratio'");
      }
      return {
        targetOrders,
        ...(priceTolerance !== undefined ? { priceTolerance } : {}),
        ...(toleranceMode !== undefined ? { toleranceMode } : {}),
        ...(optBool(o, "cancelUnmatched") !== undefined
          ? { cancelUnmatched: optBool(o, "cancelUnmatched") }
          : {}),
      } as GoalOptionsMap[T];
    }

    case "sequence": {
      const rawSteps = o["steps"];
      if (!Array.isArray(rawSteps) || rawSteps.length === 0) {
        throw new GoalValidationError("'steps' must be a non-empty array of goal steps");
      }
      if (rawSteps.length > 64) {
        throw new GoalValidationError("'steps' cannot exceed 64 steps");
      }
      const steps: SequenceStepSpec[] = rawSteps.map((entry, idx) => {
        const rec = asRecord(entry, `steps[${idx}]`);
        const stepType = reqString(rec, "type");
        if (stepType === "sequence") {
          throw new GoalValidationError(`steps[${idx}]: nested 'sequence' goals are not supported`);
        }
        const deprecated = deprecatedGoalMessage(stepType);
        if (deprecated) {
          throw new GoalValidationError(`steps[${idx}]: ${deprecated}`);
        }
        if (!isGoalType(stepType)) {
          throw new GoalValidationError(`steps[${idx}]: unknown goal type '${stepType}'`);
        }
        const validated = validateGoalOptions(stepType, rec["options"] ?? {});
        return {
          type: stepType as Exclude<GoalType, "sequence">,
          options: validated as Record<string, unknown>,
        };
      });
      const seqName = optString(o, "name");
      return {
        steps,
        ...(seqName !== undefined ? { name: seqName } : {}),
      } as GoalOptionsMap[T];
    }

    default:
      throw new GoalValidationError(`Unknown goal type: ${String(type)}`);
  }
}
