// Invoked by the Rust integration test with an ephemeral loopback listener.
import assert from "node:assert/strict";
import { Prayer } from "@prayer/sdk";
import { JobRunStore } from "../dist/server/server/job-runner/store.js";
import { JobSupervisor } from "../dist/server/server/job-runner/supervisor.js";

const [, , baseUrl, file] = process.argv;
assert.match(baseUrl, /^http:\/\/127\.0\.0\.1:\d+\/$/);
const attempts = [];
const prayer = await Prayer.connect({
  baseUrl,
  startupTimeoutMs: 30000,
  fetch: async (url, init) => {
    if (init?.method !== "POST") return fetch(url, init);
    attempts.push(new Headers(init.headers).get("idempotency-key"));
    if (attempts.length === 1) throw new Error("before admission");
    const response = await fetch(url, init);
    if (attempts.length === 2) {
      assert.equal(response.status, 202);
      await response.arrayBuffer();
      throw new Error("after admission");
    }
    return response;
  },
});
const store = new JobRunStore(file);
const now = new Date().toISOString();
const action = { type: "transfer", request: { subject: { kind: "credits", quantity: 7 }, from: { kind: "cargo" }, to: { kind: "faction" } } };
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
await cold.load();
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
      execute: async ({ run }) => {
        assert.equal(run.botStates["bot-1"].child.status, "confirmed");
      },
    }),
  },
);
const deadline = setTimeout(() => {
  throw new Error("recovery timed out");
}, 30000);
await supervisor.recover();
const result = await done;
clearTimeout(deadline);
assert.equal(result.status, "succeeded", JSON.stringify(result.lastError));
const child = result.botStates["bot-1"].child;
assert.equal(child.progress.tick, 42);
assert.equal(child.progress.reason, "confirmed");
assert.deepEqual(attempts, ["original", "original", "original"]);
console.log("One original job and three HTTP attempts recovered a confirmed transfer");
