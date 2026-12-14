import assert from "node:assert/strict";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { Prayer } from "@prayer/sdk";
import { JobRunStore } from "./store.js";
import { JobSupervisor } from "./supervisor.js";
import type { JobRun } from "./types.js";
import type { PluginRegistry } from "../plugins/registry.js";

test("restore original children, legacy helper claims and a lost admission before plugin code", async () => {
  const file = path.join(await mkdtemp(path.join(tmpdir(), "resume-")), "runs.json");
  const initial = new JobRunStore(file);
  const now = new Date().toISOString();
  const run: JobRun = {
    id: "original",
    squadId: "group",
    squadName: "group",
    kind: "sample",
    pluginId: "test",
    config: { kind: "sample", botIds: ["a"] },
    status: "running",
    phase: "executing",
    createdAt: now,
    updatedAt: now,
    summary: {},
    events: [],
    revision: 4,
    botStates: {
      a: {
        botId: "a",
        status: "running",
        updatedAt: now,
        prayerRunId: "first",
        prayerRunKind: "actions",
        child: { key: "k1", kind: "actions", botId: "a", payload: { type: "dock" }, runId: "first", status: "running" },
      },
      b: { botId: "b", status: "running", updatedAt: now, prayerRunId: "second", prayerRunKind: "actions" },
      c: { botId: "c", status: "running", updatedAt: now, child: { key: "k3", kind: "actions", botId: "c", payload: { type: "dock" }, status: "reserved" } },
    },
  };
  await initial.put(run);
  const store = new JobRunStore(file);
  await store.load();
  let effects = 0;
  const requests: string[] = [];
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const client = await Prayer.connect({
    baseUrl: "http://example.invalid/",
    fetch: async (url, init) => {
      const route = new URL(String(url)).pathname;
      const id = route.split("/")[4];
      if (route.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
      if (route.endsWith("/bots")) return Response.json(["a", "b", "c"].map((botId) => ({ botId })));
      if (!route.includes("/action-runs")) return Response.json({ botId: id, connection: "connected" });
      requests.push(route);
      if (init?.method === "POST") {
        assert.equal(id, "c");
        assert.equal(new Headers(init.headers).get("idempotency-key"), "k3");
        assert.deepEqual(JSON.parse(String(init.body)), { actions: [{ type: "dock" }] });
        if (!effects++) {
          throw new Error("reply lost after commit");
        }
      }
      await gate;
      return Response.json({
        runId: id === "a" ? "first" : id === "b" ? "second" : "third",
        botId: id,
        status: "succeeded",
        progress: { disposition: "complete" },
      });
    },
  });
  let resumed = 0;
  const plugins = {
    validate: (config: unknown) => config,
    definitions: () => [],
    owner: () => "test",
    job: () => ({
      execute: async () => {
        assert.equal(store.get("original")?.botStates["c"]?.child?.runId, "third");
        assert.equal(store.get("original")?.botStates["b"]?.status, "succeeded");
        resumed++;
      },
    }),
  } as unknown as PluginRegistry;
  let finish!: (run: JobRun) => void;
  const done = new Promise<JobRun>((resolve) => {
    finish = resolve;
  });
  const supervisor = new JobSupervisor(
    client,
    store,
    (current) => {
      if (["failed", "succeeded"].includes(current.status)) finish(current);
    },
    plugins,
  );
  const start = (id: string) => supervisor.start({ kind: "script", script: "wait 1;" }, { id: "other", name: "other", botIds: [id] });
  await assert.rejects(start("a"), /restored/);
  await supervisor.recover();
  await assert.rejects(start("b"), /locked/);
  await assert.rejects(start("c"), /locked/);
  assert.equal(resumed, 0);
  release();
  const terminal = await done;
  assert.equal(terminal.status, "succeeded", terminal.lastError?.message);
  assert.equal(resumed, 1);
  assert.equal(requests.length, 4);
  assert.equal(requests.filter((route) => route.endsWith("/first")).length, 1);
  assert.equal(requests.filter((route) => route.endsWith("/second")).length, 1);
  const cold = new JobRunStore(file);
  await cold.load();
  assert.equal(cold.get("original")?.botStates["c"]?.child?.status, "confirmed");
});

test("one job writer and forward-only turn rollback", async () => {
  const file = path.join(await mkdtemp(path.join(tmpdir(), "writer-")), "runs.json");
  const store = new JobRunStore(file);
  await store.claim();
  try {
    await assert.rejects(new JobRunStore(file).claim(), /EADDRINUSE/);
    const supervisor = new JobSupervisor({} as Prayer, store, () => {});
    const turn = (name: string) => async () => ({ name, render: () => "wait 1;" });
    const results = await Promise.allSettled([supervisor.replaceTurn(1, turn("one"), 1000), supervisor.replaceTurn(1, turn("two"), 1000)]);
    assert.equal(results.filter((r) => r.status === "fulfilled").length, 1);
    await assert.rejects(
      supervisor.replaceTurn(
        2,
        async () => {
          throw new Error("bad candidate");
        },
        1000,
      ),
    );
    assert.deepEqual(await supervisor.replaceTurn(2, turn("initial"), 1000), { generation: 3, name: "initial" });
  } finally {
    store.close();
  }
});
