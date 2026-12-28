import assert from "node:assert/strict";
import test from "node:test";
import { LaneBusyError, Prayer, PrayerCompatibilityError, PrayerConnectionError, PrayerAbortError, PrayerTimeoutError, action, actions, dock, jump, jumpWormhole, mine, travel, undock, wait } from "../dist/src/index.js";

const META = { apiVersion: "1.0", serverVersion: "test", actionSchemaVersion: 5, capabilities: [] };
const BOT = { botId: "bot", name: "miner", connection: "connected", stateVersion: 1, observedAt: null };
const CATALOG = { itemsById: {}, shipsById: {}, recipesById: {}, facilitiesById: {}, skillsById: {} };
const response = (body, status = 200) => new Response(body === undefined ? undefined : JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const stateVersions = (fleet, world, catalog) => ({ fleet, world, map: world, resources: world, exploration: world, wildlife: world, markets: world, storage: world, facilities: world, observations: world, communications: world, factions: world, catalog });
const makeWorld = (over = {}) => ({ map: { systems: [], knownPois: [] }, resources: { systemsByResource: {}, poisByResource: {} }, exploration: { exploredSystems: [], visitedPois: [], surveyedSystems: [], miningCheckedPoisByResource: {}, miningExploredSystemsByResource: {}, blacklists: {} }, wildlife: { systems: [], pois: [] }, stationMarkets: {}, storageByPlayer: {}, factionStorageByFactionPoi: {}, facilitiesByPoi: {}, ownedFacilitiesByPlayer: {}, ownedFacilitiesByFaction: {}, stationPassengers: {}, salvageByPoi: {}, agentSightings: {}, chatMessagesBySession: {}, factionBySession: {}, updatedAtUtc: "2026-01-01T00:00:00Z", ...over });
const connect = (handler, opts = {}) => Prayer.connect({
  baseUrl: "http://test/", ...opts,
  fetch: async (input, init = {}) => String(input).endsWith("api/v1/meta") ? response(META) : handler(String(input), init),
});
const connectBot = async (handler) => (await connect((url, init) => url.endsWith("api/v1/bots/miner") ? response(BOT) : handler(url, init))).bot("miner");

test("connect negotiates v1 and constructors emit exact wire actions", async () => {
  await connect(() => response({}));
  assert.deepEqual([undock(), travel("sol"), dock()], [{ type: "undock" }, { type: "travel", request: { poi: "sol" } }, { type: "dock" }]);
  assert.deepEqual(jump("alpha"), { type: "jump", request: { system: "alpha" } });
  assert.deepEqual(jumpWormhole("wh_1"), { type: "jump_wormhole", request: { poi: "wh_1" } });
  const job = { facility_id: "f", recipe_id: "r", deliver_to: "faction" };
  assert.deepEqual(actions.facilityJobAdd(job), { type: "facility_job_add", request: job });
  assert.deepEqual(actions.interactPoi(), { type: "interact_poi" });
  assert.deepEqual(actions.insureShip(), { type: "insure_ship", request: {} });
  assert.deepEqual(actions.payBounty({ empire_id: "example" }), { type: "pay_bounty", request: { empire_id: "example" } });
  assert.deepEqual(wait(3), { type: "wait", request: { ticks: 3 } });
  assert.deepEqual(mine(), { type: "mine", request: { resource: null } });
  assert.deepEqual(mine("iron"), { type: "mine", request: { resource: "iron" } });
  assert.deepEqual(actions.scan(), { type: "scan", request: { target: null } });
  assert.deepEqual(actions.scan({ target: "ship-1" }), { type: "scan", request: { target: "ship-1" } });
  assert.deepEqual(actions.repair(), { type: "repair", request: { target: null, quantity: null, item: null } });
  assert.deepEqual(actions.refuel(), { type: "refuel", request: { target: null, quantity: null, item: null } });
  assert.deepEqual(actions.refuel({ target: "ship-1" }), { type: "refuel", request: { target: "ship-1", quantity: null, item: null } });
  assert.deepEqual(actions.refuel({ target: undefined }), { type: "refuel", request: { target: null, quantity: null, item: null } });
  assert.deepEqual(actions.distressSignal(), { type: "distress_signal", request: { distress_type: null } });
});

test("route and routes use the authoritative bulk routing endpoint", async () => {
  const bodies = [];
  const prayer = await connect((_url, init) => {
    bodies.push(JSON.parse(init.body));
    return response({ routes: bodies.at(-1).routes.map(({ from, to }) => ({ from, fromSystem: "a", to, toSystem: "b", hops: ["b"], totalJumps: 1, cost: 2, safe: bodies.at(-1).safe })) });
  });
  assert.equal((await prayer.route("station-a", "station-b", { safe: true }))?.cost, 2);
  assert.equal((await prayer.routes([{ from: "a", to: "b" }, { from: "b", to: "a" }], { safe: false })).length, 2);
  assert.deepEqual(bodies, [{ routes: [{ from: "station-a", to: "station-b" }], safe: true }, { routes: [{ from: "a", to: "b" }, { from: "b", to: "a" }], safe: false }]);
});

test("state conditionally refreshes and retains unchanged cached domains", async () => {
  const urls = []; let stateCalls = 0;
  const fleet = { bots: { bot: { id: "bot", username: "miner", state: {}, version: 4, observed_at: null, connection: "Connected" } } };
  const prayer = await connect((url) => {
    urls.push(url);
    return response(++stateCalls === 1 ? { versions: stateVersions(4, 7, "1.2.3"), fleet, world: makeWorld(), catalog: CATALOG } : { versions: stateVersions(4, 7, "1.2.3"), fleet: null, world: null, catalog: null });
  });
  const first = await prayer.state(); const second = await prayer.state();
  assert.equal(second.fleet, first.fleet); assert.equal(second.world, first.world); assert.equal(second.catalog, first.catalog);
  for (const pat of [/fleet_version=4/, /world_version=7/, /markets_version=7/, /catalog_version=1.2.3/]) assert.match(urls.at(-1), pat);
});

test("state applies keyed market deltas with structural sharing", async () => {
  let stateCalls = 0;
  const marketA = { buy_orders: {}, sell_orders: {}, observed_at_unix: 1 };
  const marketB = { buy_orders: {}, sell_orders: {}, observed_at_unix: 2 };
  const prayer = await connect(() => response(++stateCalls === 1
    ? { versions: stateVersions(1, 1, "1"), fleet: { bots: {} }, world: makeWorld({ stationMarkets: { a: marketA, stable: marketA, removed: marketA } }), catalog: CATALOG }
    : { versions: stateVersions(1, 2, "1"), fleet: null, world: { stationMarkets: null, stationMarketDelta: { baseVersion: 1, upsert: { a: marketB, added: marketB }, remove: ["removed"] }, updatedAtUtc: "2026-01-01T00:00:01Z" }, catalog: null }));
  const first = await prayer.state(); const second = await prayer.state();
  assert.notEqual(second.world, first.world); assert.notEqual(second.world.stationMarkets, first.world.stationMarkets);
  assert.equal(second.world.stationMarkets.stable, first.world.stationMarkets.stable);
  assert.deepEqual(second.world.stationMarkets.a, marketB); assert.deepEqual(second.world.stationMarkets.added, marketB);
  assert.equal(second.world.stationMarkets.removed, undefined); assert.deepEqual(first.world.stationMarkets.removed, marketA);
});

test("state recovers from a mismatched market delta with a full snapshot", async () => {
  let stateCalls = 0;
  const world = makeWorld({ stationMarkets: { a: { buy_orders: {}, sell_orders: {}, observed_at_unix: 1 } } });
  const prayer = await connect(() => {
    stateCalls += 1;
    if (stateCalls === 1) return response({ versions: stateVersions(1, 1, "1"), fleet: { bots: {} }, world, catalog: CATALOG });
    if (stateCalls === 2) return response({ versions: stateVersions(1, 2, "1"), fleet: null, world: { stationMarkets: null, stationMarketDelta: { baseVersion: 99, upsert: {}, remove: [] } }, catalog: null });
    return response({ versions: stateVersions(1, 2, "1"), fleet: { bots: {} }, world: { ...world, updatedAtUtc: "2026-01-01T00:00:01Z" }, catalog: CATALOG });
  });
  await prayer.state(); const recovered = await prayer.state();
  assert.equal(stateCalls, 3); assert.equal(recovered.versions.world, 2);
});

test("state applies keyed fleet and chat deltas with structural sharing", async () => {
  const urls = []; let stateCalls = 0;
  const botA = { id: "a", username: "alpha", state: {}, version: 1, observed_at: null, connection: "Connected" };
  const botB = { id: "b", username: "beta", state: {}, version: 1, observed_at: null, connection: "Connected" };
  const botA2 = { ...botA, version: 2 };
  const chatA = [{ channel: "system", content: "hi" }];
  const chatB = [{ channel: "system", content: "updated" }];
  const prayer = await connect((url) => {
    urls.push(url);
    return response(++stateCalls === 1
      ? { versions: stateVersions(10, 1, "1"), fleet: { bots: { a: botA, b: botB, removed: botB } }, world: makeWorld({ chatMessagesBySession: { s1: chatA, s2: chatA } }), catalog: CATALOG }
      : { versions: stateVersions(11, 2, "1"), fleet: null, fleetDelta: { baseVersion: 10, upsert: { a: botA2, c: botB }, remove: ["removed"] }, world: { chatMessagesBySession: null, chatMessagesDelta: { baseVersion: 1, upsert: { s1: chatB }, remove: ["s2"] }, updatedAtUtc: "2026-01-01T00:00:01Z" }, catalog: null });
  });
  const first = await prayer.state(); const second = await prayer.state();
  assert.match(urls.at(-1), /fleet_delta=true/);
  assert.match(urls.at(-1), /chat_delta=true/);
  assert.equal(second.fleet.bots.b, first.fleet.bots.b);
  assert.deepEqual(second.fleet.bots.a, botA2);
  assert.deepEqual(second.fleet.bots.c, botB);
  assert.equal(second.fleet.bots.removed, undefined);
  assert.deepEqual(second.world.chatMessagesBySession.s1, chatB);
  assert.equal(second.world.chatMessagesBySession.s2, undefined);
});

test("state recovers from a mismatched fleet delta with a full snapshot", async () => {
  let stateCalls = 0;
  const botA = { id: "a", username: "alpha", state: {}, version: 1, observed_at: null, connection: "Connected" };
  const prayer = await connect(() => {
    stateCalls += 1;
    if (stateCalls === 1) return response({ versions: stateVersions(10, 1, "1"), fleet: { bots: { a: botA } }, world: makeWorld(), catalog: CATALOG });
    if (stateCalls === 2) return response({ versions: stateVersions(11, 1, "1"), fleet: null, fleetDelta: { baseVersion: 99, upsert: {}, remove: [] }, world: null, catalog: null });
    return response({ versions: stateVersions(11, 1, "1"), fleet: { bots: { a: { ...botA, version: 2 } } }, world: makeWorld(), catalog: CATALOG });
  });
  await prayer.state();
  const recovered = await prayer.state();
  assert.equal(stateCalls, 3);
  assert.equal(recovered.versions.fleet, 11);
  assert.equal(recovered.fleet.bots.a.version, 2);
});

test("consumer mutation cannot corrupt the internal state cache", async () => {
  let stateCalls = 0;
  const market = { buy_orders: {}, sell_orders: {}, observed_at_unix: 1 };
  const prayer = await connect(() => response(++stateCalls === 1
    ? { versions: stateVersions(1, 1, "1"), fleet: { bots: {} }, world: makeWorld({ stationMarkets: { station: market } }), catalog: CATALOG }
    : { versions: stateVersions(1, 1, "1"), fleet: null, world: null, catalog: null }));
  const first = await prayer.state();
  assert.throws(() => delete first.world.stationMarkets.station, TypeError);
  assert.throws(() => { first.versions.world = 999; }, TypeError);
  const second = await prayer.state();
  assert.deepEqual(second.world.stationMarkets.station, market); assert.equal(second.versions.world, 1);
});

test("complete action helper catalog emits canonical wire actions", () => {
  const expected = [
    "undock", "dock", "wait", "mine", "travel", "jump", "jumpWormhole", "pathfinder", "interactPoi", "payBounty", "halt", "transfer", "setHome", "survey", "attack", "scan", "cloak", "hunt", "prepayTax",
    "acceptMission", "abandonMission", "declineMission", "completeMission", "loadPassenger", "unloadPassenger", "buy", "sell", "cancelBuy", "cancelSell",
    "factionCreate", "factionInvite", "factionAcceptInvite", "factionKick", "factionSetRole", "foundStation", "facilityBuild", "factionFacilityBuild", "facilityUpgrade",
    "factionFacilityUpgrade", "facilityDismantle", "factionFacilityDismantle", "facilityRepair", "acceptShipment", "deliverShipment", "facilityJobAdd", "facilitySetAccess", "facilitySetOutputPrice", "facilitySetName", "useItem",
    "repair", "recycle", "refuel", "selfDestruct", "switchShip", "renameShip", "installMod", "uninstallMod", "buyShip", "buyListedShip",
    "commissionShip", "sellShip", "scrapShip", "listShipForSale", "refitShip", "cancelCommission", "supplyCommission", "cancelShipListing", "placeShipBuyOrder",
    "cancelShipBuyOrder", "sellShipToOrder", "cancelOrder", "modifyOrder", "craft", "cancelCraftJob", "salvageWreck", "towWreck", "scrapWreck", "sellWreck",
    "releaseWreck", "insureShip", "citizenshipApply", "citizenshipWithdraw", "citizenshipRenounce", "tradeOffer", "tradeAccept", "factionLeave",
    "factionWithdrawInvite", "factionPrepayTax", "factionCancelMission", "espionage", "scanPoi", "distressSignal", "say",
  ];
  assert.deepEqual(Object.keys(actions), expected);
  assert.deepEqual(actions.attack({ target_id: "pirate" }), { type: "attack", request: { target_id: "pirate" } });
  assert.deepEqual(actions.transfer({ subject: { kind: "all_cargo" }, from: { kind: "cargo" }, to: { kind: "storage" } }), { type: "transfer", request: { subject: { kind: "all_cargo" }, from: { kind: "cargo" }, to: { kind: "storage" } } });
  assert.deepEqual(actions.selfDestruct(), { type: "self_destruct" });
  assert.deepEqual(actions.foundStation({ name: "Freeport Alpha", public_access: false }), { type: "found_station", request: { name: "Freeport Alpha", public_access: false } });
  assert.deepEqual(action("scan_poi", { poi_id: "poi-1" }), { type: "scan_poi", request: { poi_id: "poi-1" } });
});

test("connect rejects an incompatible API major", async () => {
  await assert.rejects(() => Prayer.connect({ baseUrl: "http://test/", fetch: async () => response({ ...META, apiVersion: "2.0" }) }), PrayerCompatibilityError);
});

test("transport maps lane_busy into the specialized structured error", async () => {
  const prayer = await connect(() => response({ error: { code: "lane_busy", message: "busy", retryable: false, details: { runId: "other" } }, requestId: "req" }, 409));
  await assert.rejects(() => prayer.bot("miner"), (error) => {
    assert.ok(error instanceof LaneBusyError); assert.equal(error.status, 409); assert.equal(error.requestId, "req");
    assert.deepEqual(error.details, { runId: "other" }); return true;
  });
});

test("transport adds bearer authentication and caller headers", async () => {
  let observed;
  await Prayer.connect({ baseUrl: "http://test/", token: "secret", headers: { "x-client": "sdk-test" }, fetch: async (_i, init) => { observed = new Headers(init.headers); return response(META); } });
  assert.equal(observed.get("authorization"), "Bearer secret"); assert.equal(observed.get("x-client"), "sdk-test");
});

test("network failures become PrayerConnectionError", async () => {
  await assert.rejects(() => Prayer.connect({ baseUrl: "http://test/", fetch: async () => { throw new TypeError("offline"); }, startupTimeoutMs: 150 }), PrayerConnectionError);
});

test("default browser fetch is invoked with the global receiver", async () => {
  const originalFetch = globalThis.fetch; let receiver;
  globalThis.fetch = function () { receiver = this; return Promise.resolve(response(META)); };
  try { await Prayer.connect({ baseUrl: "http://test/" }); assert.equal(receiver, globalThis); }
  finally { globalThis.fetch = originalFetch; }
});

test("request timeout aborts an unresponsive fetch", async () => {
  const fetch = async (_i, init) => new Promise((_r, reject) => {
    const deadline = setTimeout(() => reject(new Error("request was never aborted")), 1000);
    init.signal.addEventListener("abort", () => { clearTimeout(deadline); reject(init.signal.reason); }, { once: true });
  });
  await assert.rejects(() => Prayer.connect({ baseUrl: "http://test/", fetch, timeoutMs: 5, startupTimeoutMs: 150 }), PrayerTimeoutError);
});

test("caller abort remains distinct from timeout and transport failure", async () => {
  const controller = new AbortController();
  const fetch = async (_i, init) => new Promise((_r, reject) => init.signal.addEventListener("abort", () => reject(init.signal.reason), { once: true }));
  const pending = Prayer.connect({ baseUrl: "http://test/", fetch, signal: controller.signal });
  controller.abort("caller stopped");
  await assert.rejects(() => pending, PrayerAbortError);
});

test("run wait polls without cancelling and explicit cancel is separate", async () => {
  const methods = []; const statuses = []; let statusCalls = 0;
  const bot = await connectBot((url, init) => {
    methods.push([url, init.method ?? "GET"]);
    if (url.endsWith("action-runs")) return response({ runId: "run", botId: "bot", status: "running", runVersion: 1 }, 202);
    if (url.endsWith("/cancel")) return response({ runId: "run", botId: "bot", status: "cancelled", runVersion: 2 });
    return response({ runId: "run", botId: "bot", status: ++statusCalls > 1 ? "succeeded" : "running", runVersion: statusCalls + 1 });
  });
  const run = await bot.start([{ type: "wait", ticks: 1 }]);
  assert.equal((await run.wait({ pollMs: 0, onStatus: (s) => statuses.push(s.status) })).status, "succeeded");
  assert.deepEqual(statuses, ["running", "succeeded"]);
  assert.equal(run.isTerminal, true); assert.equal(run.succeeded, true); assert.equal(run.cancellationKind, undefined);
  await run.cancel("done"); assert.equal(methods.filter(([u]) => u.endsWith("/cancel")).length, 1);
});

test("execute waits for the action run and returns its terminal response", async () => {
  let statusCalls = 0;
  const bot = await connectBot((url) => url.endsWith("action-runs")
    ? response({ runId: "run", botId: "bot", status: "running", runVersion: 1 }, 202)
    : (++statusCalls, response({ runId: "run", botId: "bot", status: "succeeded", runVersion: 2, outcome: { completed: 1 } })));
  const outcome = await bot.execute([wait(1)], { pollMs: 0 });
  assert.equal(outcome.status, "succeeded"); assert.deepEqual(outcome.outcome, { completed: 1 }); assert.equal(statusCalls, 1);
});

test("action submission sends exact action body", async () => {
  let submission;
  const bot = await connectBot((_url, init) => { submission = { body: JSON.parse(init.body) }; return response({ runId: "run", botId: "bot", status: "running", runVersion: 1 }, 202); });
  await bot.start([wait(1)]);
  assert.deepEqual(submission.body, { actions: [{ type: "wait", request: { ticks: 1 } }] });
});

test("existing action runs can be recovered as high-level handles", async () => {
  const paths = [];
  const bot = await connectBot((url) => { paths.push(new URL(url).pathname); return response({ runId: "action-1", botId: "bot", status: "succeeded", runVersion: 2, outcome: { recovered: true } }); });
  const actionRun = await bot.actionRun("action-1");
  assert.equal(actionRun.id, "action-1"); assert.deepEqual((await actionRun.status()).outcome, { recovered: true });
  assert.ok(paths.includes("/api/v1/bots/bot/action-runs/action-1"));
});

test("run polling removes abort listeners after each completed delay", async () => {
  let statusCalls = 0;
  const bot = await connectBot((url) => url.endsWith("action-runs")
    ? response({ runId: "run", botId: "bot", status: "running", runVersion: 1 }, 202)
    : response({ runId: "run", botId: "bot", status: ++statusCalls === 3 ? "succeeded" : "running", runVersion: statusCalls + 1 }));
  const controller = new AbortController();
  const add = controller.signal.addEventListener.bind(controller.signal);
  const remove = controller.signal.removeEventListener.bind(controller.signal);
  let added = 0; let removed = 0;
  controller.signal.addEventListener = (...a) => { added += 1; return add(...a); };
  controller.signal.removeEventListener = (...a) => { removed += 1; return remove(...a); };
  await (await bot.start([wait(1)])).wait({ signal: controller.signal, pollMs: 0 });
  assert.equal(added, 3); assert.equal(removed, 3);
});

test("aborting a local wait never sends server cancellation", async () => {
  const paths = [];
  const bot = await connectBot((url) => { const p = new URL(url).pathname; paths.push(p); return response({ runId: "run", botId: "bot", status: "running", runVersion: 1 }, p.endsWith("/action-runs") ? 202 : 200); });
  const run = await bot.start([wait(10)]);
  const controller = new AbortController(); controller.abort(new Error("local stop"));
  await assert.rejects(() => run.wait({ signal: controller.signal, pollMs: 0 }), /local stop/);
  assert.equal(paths.filter((p) => p.endsWith("/cancel")).length, 0);
});

test("deduplicates status and rechecks an uncertain receipt without another submission", async () => {
  const events = []; let reads = 0;
  const prayer = await connect((url, init) => {
    assert.equal(init.method ?? "GET", "GET");
    if (url.endsWith("/bots/a")) return response({ botId: "a" });
    assert.ok(url.endsWith("/action-runs/first"));
    const status = ["running", "running", "running", "failed", "succeeded"][reads++];
    return response({ botId: "a", runId: "first", status, runVersion: 1, progress: { disposition: status === "failed" ? "reconcile" : status === "running" ? "await_receipt" : "complete" } });
  }, { baseUrl: "http://example.invalid/" });
  const result = await (await (await prayer.bot("a")).actionRun("first")).wait({ pollMs: 0, onStatus: (s) => events.push(s.status) });
  assert.equal(result.status, "succeeded"); assert.deepEqual(events, ["running", "failed", "succeeded"]); assert.equal(reads, 5);
});

test("startup survives extended maintenance and cancels while backing off", async () => {
  let count = 0;
  const fetch = async () => { if (++count < 7) throw new TypeError("maintenance"); return response(META); };
  await Prayer.connect({ baseUrl: "http://test/", fetch, startupTimeoutMs: 10000 });
  assert.equal(count, 7);
  const controller = new AbortController(); count = 0;
  const connecting = Prayer.connect({ baseUrl: "http://test/", fetch, signal: controller.signal });
  setTimeout(() => controller.abort(), 20);
  await assert.rejects(connecting, PrayerAbortError);
  assert.equal(count, 1);
});

test("fuel reads preserve positional misses and use the current pilot", async () => {
  const client = await connect((url, init) => {
    const path = new URL(url).pathname;
    if (path.endsWith("/fleet/fuel")) return response([{ botId: "sample", connected: true, fuelPct: 90 }]);
    assert.equal(path, "/api/v1/routes/fuel");
    assert.deepEqual(JSON.parse(init.body), { pilot: "sample", lanes: [{ from: "a", to: "b" }] });
    return response([null]);
  });
  assert.equal((await client.fleetFuel())[0].fuelPct, 90);
  assert.deepEqual(await client.quoteFuelRoutes("sample", [{ from: "a", to: "b" }]), [null]);
});

test("Pathfinder bearings are explicit and bounded", () => {
  assert.deepEqual(actions.pathfinder(0), jump("bearing:0"));
  assert.deepEqual(actions.pathfinder(359), jump("bearing:359"));
  for (const value of [-1, 360, NaN, 1.5]) assert.throws(() => actions.pathfinder(value), RangeError);
});

test("watchMarkets follows the session cursor and reseeds after reconnect", async () => {
  const calls = [];
  const client = await connect((url, init) => {
    assert.ok(url.endsWith("/markets/feed"));
    calls.push(JSON.parse(init.body));
    return response({epoch: calls.length === 1 ? "first" : "second", cursor: calls.length, books: [], failed: {}, pending: 0});
  });
  const stream = client.watchMarkets("bot", ["a","b","a"]);
  for (let n=0; n<3; ++n) await stream.next();
  await stream.return();
  assert.deepEqual(calls.map(c => [c.epoch,c.cursor]), [["",0],["first",1],["second",2]]);
  assert.deepEqual(calls[0].baseIds, ["a","b"]);
});

test("watchFreight reads beyond the first page and deduplicates shifting rows", async () => {
  const client = await connect((url, init) => {
    assert.ok(url.endsWith("/freight/page"));
    const {page} = JSON.parse(init.body);
    return response({ page, total: 51, per_page: 50, shipments: [{contract:{id:"a"}},{contract:{id:String(page)}}] });
  });
  const stream = client.watchFreight("bot");
  const {value} = await stream.next();
  assert.deepEqual(value.shipments.map(x=>x.contract.id), ["a","1","2"]);
  await stream.return();
});

test("map patches preserve earlier snapshots and recover from missed revisions", async () => {
  let calls = 0;
  const full = (version, name) => response({ versions: stateVersions(1, version, "1"),
    fleet: { bots: {} }, world: makeWorld({ map: { systems: [{ id: "a", name }], knownPois: [{ id: "p" }] } }), catalog: CATALOG });
  const prayer = await connect(() => {
    if (++calls === 1) return full(1, "first");
    if (calls === 4) return full(3, "third");
    return response({ versions: stateVersions(1, calls, "1"), fleet: null, catalog: null,
      world: { mapDelta: { baseVersion: 1, systems: [{ id: "a", name: "second" }], knownPois: [] } } });
  });
  const first = await prayer.state(), second = await prayer.state();
  assert.equal(first.world.map.systems[0].name, "first");
  assert.equal(second.world.map.systems[0].name, "second");
  assert.equal(second.world.map.knownPois, first.world.map.knownPois);
  assert.equal(second.world.mapDelta, undefined);
  assert.equal((await prayer.state()).world.map.systems[0].name, "third");
  assert.equal(calls, 4);
});

test("only capable servers receive bounded action waits", async () => {
  for (const enabled of [true, false]) {
    const prayer = await Prayer.connect({ baseUrl: "http://test/", fetch: async (input, init) => {
      if (String(input).endsWith("/meta")) return response({ ...META, capabilities: enabled ? ["action_wait"] : [] });
      if (String(input).endsWith("/miner")) return response(BOT);
      if (init.method === "POST") return response({ runId: "r", botId: "bot", status: "running", runVersion: 1 }, 202);
      assert.equal(init.headers.get("prefer"), enabled ? "wait=2" : null);
      return response({ runId: "r", botId: "bot", status: "succeeded", runVersion: 2 });
    } });
    const run = await (await prayer.bot("miner")).start([wait(1)]);
    assert.equal((await run.wait({ pollMs: 1 })).status, "succeeded");
  }
});
