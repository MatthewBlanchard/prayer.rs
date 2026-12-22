/**
 * Route hop helpers and validators matching @setpoint/protocol routes.
 */

export type RouteHop = string | { systemId: string; refuel?: boolean };

export function hopSystemId(hop: RouteHop): string {
  return typeof hop === "string" ? hop : hop.systemId;
}

export function hopRefuel(hop: RouteHop): boolean {
  return typeof hop !== "string" && hop.refuel === true;
}

export function validateRoute(value: unknown, label = "route"): RouteHop[] {
  if (!Array.isArray(value) || value.length === 0) {
    throw new TypeError(`${label} must be a non-empty array of route hops`);
  }
  return value.map((item, idx) => {
    if (typeof item === "string" && item.trim().length > 0) {
      return item;
    }
    if (item && typeof item === "object") {
      const obj = item as Record<string, unknown>;
      if (typeof obj["systemId"] === "string" && obj["systemId"].trim().length > 0) {
        if (obj["refuel"] !== undefined && typeof obj["refuel"] !== "boolean") {
          throw new TypeError(`${label}[${idx}].refuel must be a boolean`);
        }
        return obj["refuel"] !== undefined
          ? { systemId: obj["systemId"], refuel: obj["refuel"] }
          : { systemId: obj["systemId"] };
      }
    }
    throw new TypeError(`${label}[${idx}] must be a systemId string or { systemId, refuel? }`);
  });
}

export function validateRoutesMap(value: unknown, label = "routes"): Record<string, RouteHop[]> {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new TypeError(`${label} must be an object mapping systemId -> RouteHop[]`);
  }
  const out: Record<string, RouteHop[]> = {};
  for (const [key, val] of Object.entries(value as Record<string, unknown>)) {
    out[key] = validateRoute(val, `${label}.${key}`);
  }
  return out;
}
