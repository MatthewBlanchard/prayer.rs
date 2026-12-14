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

async function syntheticRun() {
  const file = path.join(await mkdtemp(path.join(tmpdir(), "job-")), "runs.json");
  const store = new JobRunStore(file);
  const now = new Date().toISOString();
  const run: JobRun = {
    id: "active",
    squadId: "s",
    squadName: "sample",
    kind: "script",
    config: { kind: "script", script: "wait 1;", botIds: ["a", "b"] },
    status: "running",
    phase: "running",
    createdAt: now,
    updatedAt: now,
    revision: 1,
    events: [],
    summary: {},
    botStates: {
      a: { botId: "a", updatedAt: now, status: "failed", prayerRunId: "prior", prayerRunKind: "script" },
      b: {
        botId: "b",
        updatedAt: now,
        status: "running",
        prayerRunId: "original",
        prayerRunKind: "script",
        child: { kind: "script", botId: "b", key: "key", payload: "wait 1;", status: "running", runId: "original" },
      },
    },
  };
  let finish!: (run: JobRun) => void;
  const done = new Promise<JobRun>((resolve) => {
    finish = resolve;
  });
  const publish = (current: JobRun) => {
    if (["cancelled", "failed", "succeeded"].includes(current.status)) finish(current);
  };
  return { file, store, run, done, publish };
}

for (const mode of ["failed sibling", "cold halt", "live halt"]) {
  test(mode + " settles the original run without a new submission", { timeout: 5000 }, async () => {
    const { file, store, run, done, publish } = await syntheticRun();
    if (mode === "cold halt") {
      run.stopRequestedAt = run.updatedAt;
      run.stopMode = "halt_now";
      run.status = "stopping";
    }
    await store.put(run);
    const cold = new JobRunStore(file);
    await cold.load();
    let reads = 0,
      cancels = 0,
      posts = 0;
    let started!: () => void;
    const gate = new Promise<void>((resolve) => {
      started = resolve;
    });
    const prayer = await Prayer.connect({
      baseUrl: "http://example.invalid/",
      fetch: async (url, init) => {
        const path = new URL(String(url)).pathname;
        if (path.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
        if (path.endsWith("/bots")) return Response.json([{ botId: "b" }]);
        if (path.endsWith("/bots/b")) return Response.json({ botId: "b", connection: "connected" });
        if (path.endsWith("/cancel")) {
          cancels++;
          throw new Error("lost cancellation reply");
        }
        if (init?.method === "POST") posts++;
        assert.ok(path.endsWith("/script-runs/original"), path);
        if (++reads === 1) throw new Error("maintenance");
        started();
        return Response.json({ botId: "b", runId: "original", status: mode === "failed sibling" ? "succeeded" : cancels ? "cancelled" : "running" });
      },
    });
    const runner = new JobSupervisor(prayer, cold, publish);
    await runner.recover();
    if (mode === "live halt") {
      await gate;
      await runner.stop("active", "halt_now");
    }
    const terminal = await done;
    assert.equal(terminal.status, mode === "failed sibling" ? "failed" : "cancelled");
    assert.equal(terminal.botStates.b?.child?.status, mode === "failed sibling" ? "confirmed" : "rejected");
    assert.equal(cancels, mode === "failed sibling" ? 0 : 1);
    assert.equal(posts, 0);
    await new Promise<void>((resolve) => setImmediate(resolve));
    await runner.delete("active");
    assert.equal(runner.getRun("active"), undefined);
  });
}

test("live plugin turns pin children across a policy change and rollback", { timeout: 10000 }, async () => {
  const { store, run, done, publish } = await syntheticRun();
  run.kind = "sample";
  run.pluginId = "test";
  run.config = { kind: "sample", botIds: ["a"] };
  run.botStates = { a: { botId: "a", status: "queued", updatedAt: run.updatedAt } };
  await store.put(run);
  const keys: string[] = [];
  const polls: number[] = [];
  const prayer = await Prayer.connect({
    baseUrl: "http://example.invalid/",
    fetch: async (url, init) => {
      const path = new URL(String(url)).pathname;
      if (path.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
      if (path.endsWith("/bots/a")) return Response.json({ botId: "a", connection: "connected" });
      if (init?.method === "POST") {
        keys.push(new Headers(init.headers).get("idempotency-key")!);
        if (keys.length === 1) await supervisor.selectProfile(1, "patient");
        if (keys.length === 2) await supervisor.selectProfile(2, "standard");
        return Response.json({ botId: "a", runId: String(keys.length), status: "running" });
      }
      assert.equal(path.split("/").at(-1), String(keys.length));
      return Response.json({ botId: "a", runId: String(keys.length), status: "succeeded" });
    },
  });
  const plugins = {
    owner: () => "test",
    job: () => ({
      execute: async ({ execute }: { execute: (id: string, action: { type: "dock" }, options?: { idempotencyKey: string }) => Promise<unknown> }) => {
        for (const key of ["one", "two", undefined]) {
          const start = performance.now();
          await execute("a", { type: "dock" }, key ? { idempotencyKey: key } : undefined);
          polls.push(performance.now() - start);
          if (key) await execute("a", { type: "dock" }, { idempotencyKey: key });
        }
      },
    }),
  } as unknown as PluginRegistry;
  const supervisor = new JobSupervisor(prayer, store, publish, plugins);
  await supervisor.recover();
  const result = await done;
  assert.equal(result.status, "succeeded", result.lastError?.message);
  assert.deepEqual(keys, ["one", "two", "active:a:legacy:1"]);
  assert.ok(polls[0]! < 1500 && polls[1]! >= 1950 && polls[2]! < 1500, String(polls));
  assert.equal(result.botStates.a?.child?.servingRevision, "standard");
  await assert.rejects(supervisor.selectProfile(1, "patient"));
});

test("stopped child with a lost reply looks up the original key without another admission", async () => {
  const { run, store, file, done, publish } = await syntheticRun();
  run.stopRequestedAt = run.updatedAt;
  run.stopMode = "halt_now";
  run.status = "stopping";
  const state = run.botStates.b!;
  delete state.prayerRunId;
  delete state.child!.runId;
  state.child!.status = "reserved";
  await store.put(run);
  const cold = new JobRunStore(file);
  await cold.load();
  let lookups = 0,
    posts = 0;
  const prayer = await Prayer.connect({
    baseUrl: "http://example.invalid/",
    fetch: async (url, init) => {
      const path = new URL(String(url)).pathname;
      if (init?.method === "POST") posts++;
      if (path.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
      if (path.endsWith("/script-run-receipt")) {
        lookups++;
        assert.equal(new Headers(init?.headers).get("idempotency-key"), "key");
        return Response.json({ botId: "b", runId: "original" });
      }
      if (path.endsWith("/bots/b")) return Response.json({ botId: "b", connection: "connected" });
      assert.ok(path.endsWith("/script-runs/original"));
      return Response.json({ botId: "b", runId: "original", status: "succeeded" });
    },
  });
  const runner = new JobSupervisor(prayer, cold, publish);
  await runner.recover();
  const terminal = await done;
  assert.equal(terminal.botStates.b?.child?.status, "confirmed");
  assert.equal(terminal.botStates.b?.child?.runId, "original");
  assert.deepEqual([lookups, posts], [1, 0]);
});
