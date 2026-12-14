// Invoked by the Rust integration test with an ephemeral loopback listener.
/* global Headers, URL, performance, fetch, structuredClone, console, setTimeout, clearTimeout */
import assert from "node:assert/strict";
import { Prayer } from "@prayer/sdk";
import { JobRunStore } from "../dist/server/server/job-runner/store.js";
import { JobSupervisor } from "../dist/server/server/job-runner/supervisor.js";

const [, , baseUrl, file] = process.argv;
assert.match(baseUrl, /^http:\/\/127\.0\.0\.1:\d+\/$/);
const attempts = [];
const polls = new Map();
const prayer = await Prayer.connect({
  baseUrl,
  token: "sample",
  startupTimeoutMs: 30000,
  fetch: async (url, init) => {
    if (init?.method === "QUERY") {
      assert.equal(new Headers(init.headers).get("authorization"), "Bearer sample");
      assert.equal(new URL(url).search, "");
    }
    if (init?.method !== "POST") {
      if (new URL(url).pathname.includes("/action-runs/")) {
        const name = attempts.at(-1);
        const times = polls.get(name) ?? [];
        times.push(performance.now());
        polls.set(name, times);
      }
      return fetch(url, init);
    }
    attempts.push(new Headers(init.headers).get("idempotency-key"));
    if (attempts.length === 1) throw new Error("before admission");
    const response = await fetch(url, init);
    if (attempts.length === 2) {
      assert.equal(response.status, 202);
      await response.arrayBuffer();
      throw new Error("after admission");
    }
    if (attempts.at(-1) === "patient") await supervisor.selectProfile(2, "standard");
    return response;
  },
});
const defaults = [
  { type: "buy", request: { item: "ore", quantity: 2, place_order: false } },
  { type: "commission_ship", request: { ship_class: "sample" } },
  { type: "craft", request: { recipe_id: "sample", quantity: 2, source: null } },
];
assert.equal(await prayer.lookupRun("bot-1", "actions", "defaults", defaults), "defaults");
assert.equal(await prayer.lookupRun("bot-1", "script", "script", "wait 1;"), "script");
assert.equal(await prayer.lookupRun("bot-1", "script", "missing", "wait 1;"), null);
const conflict = (error) => error.status === 409;
await assert.rejects(prayer.lookupRun("bot-1", "script", "script", "wait 2;"), conflict);
for (const [index, key, value] of [
  [0, "max_price", 1],
  [1, "provide_materials", true],
  [2, "source", "storage"],
]) {
  const changed = structuredClone(defaults);
  changed[index].request[key] = value;
  await assert.rejects(prayer.lookupRun("bot-1", "actions", "defaults", changed), conflict);
}
const store = new JobRunStore(file);
const now = new Date().toISOString();
const action = { type: "transfer", request: { subject: { kind: "credits", quantity: 7 }, from: { kind: "cargo" }, to: { kind: "faction" } } };
await store.claim();
await store.put({
  id: "job",
  squadId: "s",
  squadName: "group",
  pluginId: "sample",
  kind: "sample",
  config: { kind: "sample", botIds: ["bot-1"] },
  status: "running",
  phase: "executing",
  createdAt: now,
  updatedAt: now,
  revision: 4,
  summary: {},
  events: [],
  botStates: {
    "bot-1": {
      botId: "bot-1",
      status: "running",
      updatedAt: now,
      child: { kind: "actions", botId: "bot-1", key: "original", payload: action, status: "reserved" },
    },
  },
});
const cold = new JobRunStore(file);
await store.close();
await cold.claim();
let finish;
const done = new Promise((resolve) => {
  finish = resolve;
});
const supervisor = new JobSupervisor(
  prayer,
  cold,
  (run) => {
    if (run.status === "failed" || run.status === "succeeded") finish(run);
  },
  {
    owner: () => "sample",
    job: () => ({
      execute: async ({ run, execute }) => {
        const original = run.botStates["bot-1"].child;
        assert.equal(original.status, "confirmed");
        assert.equal(original.progress.tick, 42);
        assert.equal(original.progress.reason, "confirmed");
        assert.equal(await prayer.lookupRun("bot-1", "actions", "original", action), original.runId);
        await assert.rejects(prayer.lookupRun("bot-1", "actions", "original", { type: "dock" }), conflict);
        await supervisor.selectProfile(1, "patient");
        for (const [name, interval] of [
          ["patient", 2000],
          ["standard", 500],
        ]) {
          const wait = { type: "wait", request: { ticks: 1 } };
          const start = performance.now();
          const outcome = await execute("bot-1", wait, { idempotencyKey: name });
          const elapsed = performance.now() - start;
          const child = run.botStates["bot-1"].child;
          assert.equal(child.servingRevision, name);
          assert.equal(child.pollMs, interval);
          assert.equal(outcome.status, "succeeded");
          assert.equal((await execute("bot-1", wait, { idempotencyKey: name })).runId, outcome.runId);
          const times = polls.get(name);
          assert.ok(times.length >= 2);
          const median = times
            .slice(1)
            .map((t, i) => t - times[i])
            .sort((a, b) => a - b)[Math.floor((times.length - 1) / 2)];
          assert.ok(median >= interval - 15 && median < interval + 900, String(median));
          console.log(name, "elapsed ms", Math.round(elapsed), "polls", times.length, "median ms", Math.round(median));
        }
        await assert.rejects(supervisor.selectProfile(1, "patient"));
      },
    }),
  },
);
const deadline = setTimeout(() => {
  throw new Error("recovery timed out");
}, 60000);
await supervisor.recover();
const result = await done;
clearTimeout(deadline);
assert.equal(result.status, "succeeded", JSON.stringify(result.lastError));
assert.deepEqual(attempts, ["original", "original", "original", "patient", "standard"]);
console.log("Recovered one transfer and ran two keyed turns on the same job");
await cold.close();
