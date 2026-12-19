import type { ChatMessageData, FleetSnapshot, GalaxyCatalog, StationMarketData, StateVersions, StationMarketDelta, V1ChatMessagesDelta, WorldState } from "./generated/types.js";

type StationMarkets = Record<string, StationMarketData>;
type ChatMessagesBySession = Record<string, Array<ChatMessageData>>;

/** A fully resolved state response after conditional updates have been merged. */
export interface StateSnapshot { versions: StateVersions; fleet: FleetSnapshot; world: WorldState; catalog: GalaxyCatalog }

/** The conditional world payload accepted by the SDK cache merger. */
export type WorldStateUpdate = Partial<WorldState> & {
  stationMarkets?: StationMarkets | null;
  stationMarketDelta?: StationMarketDelta | null;
  chatMessagesBySession?: ChatMessagesBySession | null;
  chatMessagesDelta?: V1ChatMessagesDelta | null;
};
