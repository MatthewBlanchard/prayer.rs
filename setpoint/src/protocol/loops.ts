/**
 * Declarative loop option types and runtime validators for Setpoint on Prayer.
 */

import { GoalValidationError } from "./goals.js";
import { type RouteHop, validateRoutesMap } from "./routes.js";

export interface BaseLoopOptions {
  maxIterations?: number;
  maxConsecutiveFailures?: number;
  retryDelayMs?: number;
  routes?: Record<string, RouteHop[]>;
}

export interface LoopOptionsMap {
  mining: BaseLoopOptions & {
    miningSystemId: string;
    beltPoiId: string;
    sellSystemId: string;
    sellStationPoiId: string;
    sellBaseId: string;
    resource?: string;
    fullThreshold?: number;
    maxAttempts?: number;
    repair?: boolean;
    depositTarget?: "personal" | "faction";
    skipMarket?: boolean;
    cashSource?: "faction";
    minCredits?: number;
  };
  "enhanced-mining": BaseLoopOptions & {
    miningSystemId: string;
    beltPoiId: string;
    sellSystemId: string;
    sellStationPoiId: string;
    sellBaseId: string;
    resource?: string;
    junkItemIds: string[];
    fullThreshold?: number;
    maxAttempts?: number;
    maxJettisonRounds?: number;
    repair?: boolean;
    depositTarget?: "personal" | "faction";
    skipMarket?: boolean;
    cashSource?: "faction";
    minCredits?: number;
  };
  salvage: BaseLoopOptions & {
    salvageSystemId: string;
    salvagePoiId: string;
    sellSystemId: string;
    sellStationPoiId: string;
    sellBaseId: string;
    repair?: boolean;
    depositTarget?: "personal" | "faction";
    skipMarket?: boolean;
    cashSource?: "faction";
    minCredits?: number;
  };
  "tow-salvage": BaseLoopOptions & {
    yardSystemId: string;
    yardPoiId: string;
    yardBaseId: string;
    wreckSystemId: string;
    wreckPoiId: string;
    disposition?: "scrap" | "sell";
    storageTarget?: "personal" | "faction";
  };
  trading: BaseLoopOptions & {
    buyStation: { systemId: string; poiId: string; baseId: string };
    sellStation: { systemId: string; stationPoiId: string; baseId: string };
    items: Array<{
      itemId: string;
      maxBuyPrice: number;
      minSellPrice: number;
      maxQuantity?: number;
    }>;
    refuel?: boolean;
  };
  hauling: BaseLoopOptions & {
    source: {
      systemId: string;
      poiId: string;
      baseId: string;
      type: "personal-storage" | "faction-storage" | "market";
      items: Array<{ itemId: string; quantity?: number; maxPrice?: number }>;
    };
    destination: {
      systemId: string;
      poiId: string;
      baseId: string;
      type: "personal-storage" | "faction-storage" | "gift" | "market";
      targetPlayer?: string;
      items?: Array<{ itemId: string; minPrice?: number }>;
    };
    refuel?: boolean;
  };
  "storage-transfer": BaseLoopOptions & {
    systemId: string;
    stationPoiId: string;
    baseId: string;
    refuel?: boolean;
    excludeCredits?: boolean;
  };
  exploration: BaseLoopOptions & {
    systemId: string;
    stationPoiId: string;
    baseId: string;
    targetSystems?: string[];
    minFuelReserve?: number;
    repairThreshold?: number;
    survey?: boolean;
  };
  guard: BaseLoopOptions & {
    homeSystemId: string;
    homeStationPoiId: string;
    homeBaseId: string;
    guardSystemId: string;
    guardPoiId: string;
    cashSource?: "faction";
    minCredits?: number;
    repairThreshold?: number;
  };
}

export type LoopType = keyof LoopOptionsMap;

export const LOOP_TYPES: readonly LoopType[] = [
  "mining",
  "enhanced-mining",
  "salvage",
  "tow-salvage",
  "trading",
  "hauling",
  "storage-transfer",
  "exploration",
  "guard",
] as const;

export function isLoopType(type: string): type is LoopType {
  return (LOOP_TYPES as readonly string[]).includes(type);
}

function asObj(v: unknown, label: string): Record<string, unknown> {
  if (!v || typeof v !== "object" || Array.isArray(v)) {
    throw new GoalValidationError(`${label} must be an object`);
  }
  return v as Record<string, unknown>;
}

function reqStr(o: Record<string, unknown>, key: string): string {
  const v = o[key];
  if (typeof v !== "string" || !v.trim()) {
    throw new GoalValidationError(`'${key}' must be a non-empty string`);
  }
  return v;
}

function parseBase(o: Record<string, unknown>): BaseLoopOptions {
  const out: BaseLoopOptions = {};
  if (o["maxIterations"] !== undefined) {
    if (typeof o["maxIterations"] !== "number" || o["maxIterations"] < 1) {
      throw new GoalValidationError("'maxIterations' must be a positive number");
    }
    out.maxIterations = o["maxIterations"];
  }
  if (o["maxConsecutiveFailures"] !== undefined) {
    if (typeof o["maxConsecutiveFailures"] !== "number" || o["maxConsecutiveFailures"] < 1) {
      throw new GoalValidationError("'maxConsecutiveFailures' must be a positive number");
    }
    out.maxConsecutiveFailures = o["maxConsecutiveFailures"];
  }
  if (o["retryDelayMs"] !== undefined) {
    if (typeof o["retryDelayMs"] !== "number" || o["retryDelayMs"] < 0) {
      throw new GoalValidationError("'retryDelayMs' must be >= 0");
    }
    out.retryDelayMs = o["retryDelayMs"];
  }
  if (o["routes"] !== undefined) {
    try {
      out.routes = validateRoutesMap(o["routes"]);
    } catch (err) {
      throw new GoalValidationError(err instanceof Error ? err.message : String(err));
    }
  }
  return out;
}

export function validateLoopOptions<T extends LoopType>(type: T, raw: unknown): LoopOptionsMap[T] {
  const o = asObj(raw, `${type} loop options`);
  const base = parseBase(o);

  switch (type) {
    case "mining":
      return {
        ...o,
        ...base,
        miningSystemId: reqStr(o, "miningSystemId"),
        beltPoiId: reqStr(o, "beltPoiId"),
        sellSystemId: reqStr(o, "sellSystemId"),
        sellStationPoiId: reqStr(o, "sellStationPoiId"),
        sellBaseId: reqStr(o, "sellBaseId"),
      } as LoopOptionsMap[T];

    case "enhanced-mining":
      if (!Array.isArray(o["junkItemIds"]) || o["junkItemIds"].some((x) => typeof x !== "string")) {
        throw new GoalValidationError("'junkItemIds' must be an array of strings");
      }
      return {
        ...o,
        ...base,
        miningSystemId: reqStr(o, "miningSystemId"),
        beltPoiId: reqStr(o, "beltPoiId"),
        sellSystemId: reqStr(o, "sellSystemId"),
        sellStationPoiId: reqStr(o, "sellStationPoiId"),
        sellBaseId: reqStr(o, "sellBaseId"),
        junkItemIds: o["junkItemIds"] as string[],
      } as LoopOptionsMap[T];

    case "salvage":
      return {
        ...o,
        ...base,
        salvageSystemId: reqStr(o, "salvageSystemId"),
        salvagePoiId: reqStr(o, "salvagePoiId"),
        sellSystemId: reqStr(o, "sellSystemId"),
        sellStationPoiId: reqStr(o, "sellStationPoiId"),
        sellBaseId: reqStr(o, "sellBaseId"),
      } as LoopOptionsMap[T];

    case "tow-salvage":
      return {
        ...o,
        ...base,
        yardSystemId: reqStr(o, "yardSystemId"),
        yardPoiId: reqStr(o, "yardPoiId"),
        yardBaseId: reqStr(o, "yardBaseId"),
        wreckSystemId: reqStr(o, "wreckSystemId"),
        wreckPoiId: reqStr(o, "wreckPoiId"),
      } as LoopOptionsMap[T];

    case "trading": {
      const buyStation = asObj(o["buyStation"], "buyStation");
      const sellStation = asObj(o["sellStation"], "sellStation");
      reqStr(buyStation, "systemId");
      reqStr(buyStation, "poiId");
      reqStr(buyStation, "baseId");
      reqStr(sellStation, "systemId");
      reqStr(sellStation, "stationPoiId");
      reqStr(sellStation, "baseId");
      if (!Array.isArray(o["items"]) || o["items"].length === 0) {
        throw new GoalValidationError("'items' must be a non-empty array");
      }
      return { ...o, ...base } as LoopOptionsMap[T];
    }

    case "hauling": {
      const source = asObj(o["source"], "source");
      const destination = asObj(o["destination"], "destination");
      reqStr(source, "systemId");
      reqStr(source, "poiId");
      reqStr(source, "baseId");
      reqStr(destination, "systemId");
      reqStr(destination, "poiId");
      reqStr(destination, "baseId");
      if (!Array.isArray(source["items"]) || source["items"].length === 0) {
        throw new GoalValidationError("'source.items' must be a non-empty array");
      }
      if (destination["type"] === "gift" && typeof destination["targetPlayer"] !== "string") {
        throw new GoalValidationError(
          "destination.targetPlayer is required when destination.type is 'gift'",
        );
      }
      return { ...o, ...base } as LoopOptionsMap[T];
    }

    case "storage-transfer":
    case "exploration":
      return {
        ...o,
        ...base,
        systemId: reqStr(o, "systemId"),
        stationPoiId: reqStr(o, "stationPoiId"),
        baseId: reqStr(o, "baseId"),
      } as LoopOptionsMap[T];

    case "guard":
      return {
        ...o,
        ...base,
        homeSystemId: reqStr(o, "homeSystemId"),
        homeStationPoiId: reqStr(o, "homeStationPoiId"),
        homeBaseId: reqStr(o, "homeBaseId"),
        guardSystemId: reqStr(o, "guardSystemId"),
        guardPoiId: reqStr(o, "guardPoiId"),
      } as LoopOptionsMap[T];

    default:
      throw new GoalValidationError(`Unknown loop type: ${String(type)}`);
  }
}

export function validateLoopPatch<T extends LoopType>(
  type: T,
  current: LoopOptionsMap[T],
  patch: unknown,
): LoopOptionsMap[T] {
  const partial = asObj(patch, `${type} loop patch`);
  const merged = { ...(current as unknown as Record<string, unknown>), ...partial };
  return validateLoopOptions(type, merged);
}
