import assert from "node:assert/strict";
import { createServer } from "node:http";
import test from "node:test";
import { Prayer } from "../dist/src/index.js";

test("Node client reads bounded bot resources", async () => {
  const entry = { id: "bot-1", username: "Test Bot", version: 7, observed_at: null, connection: "Connected", state: { location: { system_id: "sol", poi_id: "sol" } } };
  const summary = { botId: entry.id, name: entry.username, connection: "connected", stateVersion: entry.version, observedAt: entry.observed_at };
  const server = createServer((req, res) => {
    res.setHeader("content-type", "application/json");
    if (req.url === "/api/v1/meta") res.end(JSON.stringify({ apiVersion: "1.0", serverVersion: "test", actionSchemaVersion: 5, capabilities: ["conditional_state"] }));
    else if (req.url === "/api/v1/bots") res.end(JSON.stringify([summary]));
    else if (req.url === `/api/v1/bots/${entry.id}`) res.end(JSON.stringify(summary));
    else if (req.url?.startsWith("/api/v1/state")) res.end(JSON.stringify({
      versions: { fleet: entry.version, world: 1, map: 1, resources: 1, wildlife: 1, markets: 1, storage: 1, facilities: 1, observations: 1, communications: 1, factions: 1, catalog: "test" },
      fleet: { bots: { [entry.id]: entry } },
      world: { map: { systems: [], knownPois: [] }, resources: { systemsByResource: {}, poisByResource: {} }, wildlife: { systems: [], pois: [] }, stationMarkets: {}, storageByPlayer: {}, factionStorageByFactionPoi: {}, facilitiesByPoi: {}, ownedFacilitiesByPlayer: {}, ownedFacilitiesByFaction: {}, stationPassengers: {}, salvageByPoi: {}, agentSightings: {}, chatMessagesBySession: {}, factionBySession: {}, updatedAtUtc: "2026-01-01T00:00:00Z" },
      catalog: { itemsById: {}, shipsById: {}, recipesById: {}, facilitiesById: {}, skillsById: {} },
    }));
    else { res.statusCode = 404; res.end(JSON.stringify({ error: { code: "not_found", message: "missing", retryable: false }, requestId: "test" })); }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const address = server.address(); assert.equal(typeof address, "object");
    const prayer = await Prayer.connect({ baseUrl: `http://127.0.0.1:${address.port}` });
    assert.equal((await (await prayer.bot((await prayer.bots())[0].botId)).state()).id, entry.id);
  } finally {
    await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  }
});
