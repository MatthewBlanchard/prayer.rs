import type { BotView } from "./selectors.js";
import type { SessionLocation } from "../SessionsPanel.js";

export function projectSessionLocation(bot: BotView): SessionLocation {
  return {
    system: bot.systemId,
    poi: bot.poiId,
    inTransit: bot.inTransit,
    transitDestSystem: bot.transitDestSystem,
    transitDestPoi: bot.transitDestPoi,
    activeRouteDestSystem: bot.activeRoute?.targetSystem ?? null,
    activeRouteDestPoi: bot.activeRoute?.targetPoi ?? null,
    activeRouteHops: bot.activeRoute?.hops ?? [],
  };
}
