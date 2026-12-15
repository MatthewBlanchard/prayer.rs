import { FuelWatcher } from "../fuel-watcher.js";
import assert from "node:assert/strict";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import test, { afterEach } from "node:test";
import { Prayer } from "@prayer/sdk";
import { JobRunStore } from "./store.js";
import { JobSupervisor } from "./supervisor.js";
import type { JobRun } from "./types.js";
import type { PluginRegistry } from "../plugins/registry.js";

const writers = new Set<JobRunStore>();
async function writer(file: string) {
  const store = new JobRunStore(file);
  await store.claim();
  writers.add(store);
  return store;
}
afterEach(async () => {
  for (const store of writers) await store.close();
  writers.clear();
});

test("restore original children, legacy helper claims and a lost admission before plugin code", async () => {
  const file = path.join(await mkdtemp(path.join(tmpdir(), "resume-")), "runs.json");
  const initial = await writer(file);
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
  await initial.close();
  const store = await writer(file);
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
  const start = (id: string) => supervisor.start({ kind: "navigate", destination: "poi-1" }, { id: "other", name: "other", botIds: [id] });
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
    const turn = (name: string) => async () => ({ name, render: () => [{ type: "wait" as const, request: { ticks: 1 } }] });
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
    await store.close();
  }
});

async function syntheticRun() {
  const file = path.join(await mkdtemp(path.join(tmpdir(), "job-")), "runs.json");
  const store = await writer(file);
  const now = new Date().toISOString();
  const run: JobRun = {
    id: "active",
    squadId: "s",
    squadName: "sample",
    kind: "navigate",
    config: { kind: "navigate", destination: "poi-1", botIds: ["a", "b"] },
    status: "running",
    phase: "running",
    createdAt: now,
    updatedAt: now,
    revision: 1,
    events: [],
    summary: {},
    botStates: {
      a: { botId: "a", updatedAt: now, status: "failed", prayerRunId: "prior", prayerRunKind: "actions" },
      b: {
        botId: "b",
        updatedAt: now,
        status: "running",
        prayerRunId: "original",
        prayerRunKind: "actions",
        child: {
          kind: "actions",
          botId: "b",
          key: "key",
          payload: [{ type: "go", request: { destination: { kind: "identifier", value: "poi-1" } } }],
          status: "running",
          runId: "original",
        },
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
    await store.close();
    const cold = await writer(file);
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
        if (path.endsWith("/bots")) return Response.json([{ botId: "a" }, { botId: "b" }]);
        if (path.endsWith("/bots/b")) return Response.json({ botId: "b", connection: "connected" });
        if (path.endsWith("/cancel")) {
          cancels++;
          throw new Error("lost cancellation reply");
        }
        if (init?.method === "POST") posts++;
        assert.ok(path.endsWith("/action-runs/original"), path);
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
      if (path.endsWith("/bots")) return Response.json([{ botId: "a" }]);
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
  await store.close();
  const cold = await writer(file);
  let lookups = 0,
    posts = 0;
  const prayer = await Prayer.connect({
    baseUrl: "http://example.invalid/",
    fetch: async (url, init) => {
      const path = new URL(String(url)).pathname;
      if (init?.method === "POST") posts++;
      if (path.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
      if (path.endsWith("/bots")) return Response.json([{ botId: "a" }, { botId: "b" }]);
      if (path.endsWith("/action-run-receipt")) {
        lookups++;
        assert.equal(new Headers(init?.headers).get("idempotency-key"), "key");
        return Response.json({ botId: "b", runId: "original", intentVerified: true });
      }
      if (path.endsWith("/bots/b")) return Response.json({ botId: "b", connection: "connected" });
      assert.ok(path.endsWith("/action-runs/original"));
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

for (const kind of ["actions"] as const)
  for (const conflict of [true, false]) {
    test(kind + " stopped after lost submission checks exact intent " + (conflict ? "conflict" : "match"), { timeout: 5000 }, async () => {
      const { run, store, file, publish, done } = await syntheticRun();
      run.stopRequestedAt = run.updatedAt;
      run.stopMode = "halt_now";
      run.status = "stopping";
      const state = run.botStates.b!;
      delete state.prayerRunId;
      state.prayerRunKind = kind;
      state.child = {
        kind,
        botId: "b",
        key: "same",
        submitted: true,
        payload: { type: "wait", request: { ticks: 1 } },
        status: "reserved",
      };
      await store.put(run);
      await store.close();
      const cold = await writer(file);
      let reads = 0,
        cancels = 0,
        posts = 0,
        lookups = 0;
      const prayer = await Prayer.connect({
        baseUrl: "http://example.invalid/",
        fetch: async (url, init) => {
          const route = new URL(String(url)).pathname;
          if (route.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
          if (route.endsWith("/bots")) return Response.json([{ botId: "a" }, { botId: "b" }]);
          if (route.endsWith("-receipt")) {
            lookups++;
            assert.equal(init?.method, "QUERY");
            assert.deepEqual(JSON.parse(String(init?.body)), { actions: [{ type: "wait", request: { ticks: 1 } }] });
            if (conflict) return Response.json({ error: { code: "idempotency_conflict", message: "conflict", retryable: false } }, { status: 409 });
            return Response.json({ botId: "b", runId: "existing", intentVerified: true });
          }
          if (route.endsWith("/bots/b")) return Response.json({ botId: "b", connection: "connected" });
          if (route.endsWith("/cancel")) cancels++;
          else if (init?.method === "POST") posts++;
          else reads++;
          return Response.json({ botId: "b", runId: "existing", status: cancels ? "cancelled" : "running" });
        },
      });
      const supervisor = new JobSupervisor(prayer, cold, publish);
      await supervisor.recover();
      const final = await done;
      assert.equal(lookups, 1);
      assert.equal(posts, 0);
      assert.equal(cancels, conflict ? 0 : 1);
      if (conflict) {
        assert.equal(reads, 0);
        assert.equal(final.botStates.b?.child?.status, "reserved");
        await assert.rejects(supervisor.start({ kind: "navigate", destination: "poi-1" }, { id: "other", name: "other", botIds: ["b"] }), /locked/);
      } else assert.equal(final.botStates.b?.child?.status, "rejected");
    });
  }

for (const replacement of [true, false]) {
  test("settling held work cannot hand a job to " + (replacement ? "another plugin" : "a built-in"), async () => {
    const { run, store } = await syntheticRun();
    run.pluginId = "original";
    await store.put(run);
    let posts = 0,
      executions = 0;
    const client = await Prayer.connect({
      baseUrl: "http://example.invalid/",
      fetch: async (url, init) => {
        const route = new URL(String(url)).pathname;
        if (route.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
        if (route.endsWith("/bots")) return Response.json([{ botId: "a" }, { botId: "b" }]);
        if (init?.method === "POST") posts++;
        if (route.endsWith("/bots/b")) return Response.json({ botId: "b", connection: "connected" });
        return Response.json({ botId: "b", runId: "original", status: "succeeded" });
      },
    });
    let finish!: () => void;
    const settled = new Promise<void>((r) => (finish = r));
    const supervisor = new JobSupervisor(
      client,
      store,
      (r) => {
        if (r.botStates.b?.child?.status === "confirmed") finish();
      },
      replacement ? ({ owner: () => "other", job: () => ({ execute: () => executions++ }) } as unknown as PluginRegistry) : undefined,
    );
    await supervisor.recover();
    await settled;
    assert.equal(run.botStates.b?.child?.status, "confirmed");
    assert.equal(run.status, "interrupted");
    assert.deepEqual([posts, executions], [0, 0]);
  });
}

test("helper aliases and stable IDs share a claim across admission, cold restore and reassignment", async () => {
  const { run, store, file, publish, done } = await syntheticRun();
  run.kind = "sample";
  run.pluginId = "test";
  run.config = { kind: "sample", botIds: ["a"] };
  run.botStates = { a: { botId: "a", status: "queued", updatedAt: run.updatedAt } };
  await store.put(run);
  let name = "Helper",
    posts = 0;
  let release!: () => void, started!: () => void;
  const gate = new Promise<void>((r) => (release = r)),
    ready = new Promise<void>((r) => (started = r));
  const prayer = await Prayer.connect({
    baseUrl: "http://example.invalid/",
    fetch: async (url, init) => {
      const route = new URL(String(url)).pathname;
      if (route.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
      if (route.endsWith("/bots")) return Response.json([{ botId: "a" }, { botId: "b", name }, { botId: "c", name: "Other" }]);
      if (route.endsWith("/bots/b")) return Response.json({ botId: "b", connection: "connected" });
      assert.ok(route.includes("/bots/b/action-runs"));
      if (init?.method === "POST") {
        posts++;
        started();
        await gate;
      }
      return Response.json({ botId: "b", runId: "one", status: "succeeded" });
    },
  });
  const plugins = {
    validate: (v: unknown) => v,
    definitions: () => [],
    owner: (k: string) => (k === "sample" ? "test" : undefined),
    job: () => ({
      execute: async ({ execute }: { execute: (id: string, a: { type: "dock" }, o: { idempotencyKey: string }) => Promise<unknown> }) => {
        const first = execute(" helper ", { type: "dock" }, { idempotencyKey: "step" });
        await assert.rejects(execute("b", { type: "dock" }, { idempotencyKey: "next" }), /outstanding/);
        await first;
        await execute("Helper", { type: "dock" }, { idempotencyKey: "step" });
      },
    }),
  } as unknown as PluginRegistry;
  const runner = new JobSupervisor(prayer, store, publish, plugins);
  await runner.recover();
  await ready;
  const start = (id: string) => runner.start({ kind: "navigate", destination: "poi-1" }, { id: "s", name: "s", botIds: [id] });
  await Promise.all(["Helper", "b", "HELPER"].map((id) => assert.rejects(start(id), /locked/)));
  const cold = new JobRunStore(file);
  await cold.load();
  assert.deepEqual(cold.get(run.id)?.helpers, ["b"]);
  assert.equal(cold.get(run.id)?.botStates.b?.child?.botId, "b");
  name = "Other";
  await assert.rejects(start("Other"), /ambiguous/);
  await assert.rejects(start("missing"), /unknown/);
  await assert.rejects(start("b"), /locked/);
  release();
  assert.equal((await done).status, "succeeded");
  assert.equal(posts, 1);
  await store.close();
  await cold.claim();
  writers.add(cold);
  const old = cold.get(run.id)!;
  old.status = "running";
  old.helpers = ["Helper"];
  await assert.rejects(new JobSupervisor(prayer, cold, () => {}, plugins).recover(), /unknown|reassigned/);
  assert.equal(posts, 1);
});

test("only the restored writer may reserve a durable fuel trip and reattach it", async () => {
  const { store, file } = await syntheticRun();
  let effects = 0;
  const keys = new Set<string>();
  const client = await Prayer.connect({
    baseUrl: "http://example.invalid/",
    fetch: async (url, init) => {
      const route = new URL(String(url)).pathname;
      if (route.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
      if (route.endsWith("/bots")) return Response.json([{ botId: "b" }, { botId: "a" }]);
      if (route.endsWith("/bots/b")) return Response.json({ botId: "b", connection: "connected" });
      if (route.endsWith("/action-runs")) {
        const key = new Headers(init?.headers).get("idempotency-key")!;
        assert.ok(key);
        if (!keys.has(key)) {
          keys.add(key);
          effects++;
          throw new Error("lost reply after keyed admission");
        }
        return Response.json({ botId: "b", runId: "trip", status: "succeeded" });
      }
      throw new Error(route);
    },
  });
  client.state = async () =>
    ({
      fleet: { bots: { b: { id: "b", state: { fuel_pct: 10, location: { system_id: "home" } }, connection: "connected" } } },
      world: { map: { knownPois: [{ id: "base", hasBase: true, systemId: "home", type: "station" }] }, stationMarkets: {} },
    }) as unknown as Awaited<ReturnType<Prayer["state"]>>;
  const losing = new JobRunStore(file);
  try {
    await assert.rejects(losing.claim(), /EADDRINUSE/);
    const loser = new JobSupervisor(client, losing, () => {});
    await assert.rejects(loser.recover(), /lease/);
    await new FuelWatcher(client, loser).tick();
    let complete!: () => void;
    const done = new Promise<void>((r) => (complete = r));
    const runner = new JobSupervisor(client, store, (r) => {
      if (r.status === "succeeded") complete();
    });
    const watcher = new FuelWatcher(client, runner);
    await watcher.tick();
    assert.equal(effects, 0);
    await runner.recover();
    await Promise.all([watcher.tick(), watcher.tick()]);
    await done;
    await watcher.tick();
    assert.equal(effects, 1);
    const trip = store.list()[0]!;
    const child = trip.botStates.b!.child!;
    trip.status = "running";
    child.status = "reserved";
    delete child.runId;
    delete trip.botStates.b!.prayerRunId;
    delete child.outcome;
    await store.put(trip);
    await store.close();
    await losing.claim();
    await losing.load();
    let recovered!: () => void;
    const success = new Promise<void>((r) => (recovered = r));
    const next = new JobSupervisor(client, losing, (r) => {
      if (r.status === "succeeded") recovered();
    });
    await next.recover();
    await new FuelWatcher(client, next).tick();
    await success;
    assert.equal(effects, 1);
    assert.equal(keys.size, 1);
    assert.equal(next.canWatch("b"), false);
  } finally {
    await store.close();
    await losing.close();
  }
});

test("restore legacy squad and helper names against pinned owners before admitting a watcher", async () => {
  const { store, run, file } = await syntheticRun();
  run.config.botIds = ["Alpha", "b"];
  run.botStates.a!.name = "Alpha";
  run.helpers = ["Gamma"];
  run.botStates.c = { botId: "c", name: "Gamma", updatedAt: run.updatedAt, status: "running" };
  run.pluginId = "absent";
  run.botStates.b!.child!.status = "reserved";
  delete run.botStates.b!.child!.runId;
  delete run.botStates.b!.prayerRunId;
  await store.put(run);
  await store.close();
  const cold = new JobRunStore(file);
  await cold.claim();
  try {
    await cold.load();
    let queries = 0;
    const prayer = await Prayer.connect({
      baseUrl: "http://example.invalid/",
      fetch: async (url, init) => {
        const route = new URL(String(url)).pathname;
        if (route.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
        if (route.endsWith("/bots")) return Response.json([{ botId: "a", name: "Alpha" }, { botId: "b" }, { botId: "c", name: "Gamma" }]);
        queries++;
        assert.equal(init?.method, "QUERY");
        return Response.json({ error: { code: "idempotency_conflict", message: "wrong intent", retryable: false } }, { status: 409 });
      },
    });
    let reconciled!: () => void;
    const check = new Promise<void>((r) => (reconciled = r));
    const runner = new JobSupervisor(prayer, cold, (r) => {
      if (r.phase === "reconciliation required") reconciled();
    });
    await Promise.all([runner.recover(), runner.recover()]);
    await check;
    assert.equal(queries, 1);
    assert.deepEqual(runner.getRun(run.id)?.config.botIds, ["a", "b"]);
    assert.deepEqual(runner.getRun(run.id)?.helpers, ["c"]);
    assert.equal(runner.canWatch("b"), false);
    assert.equal(await runner.watchFuel("b", "base"), undefined);
    await assert.rejects(runner.start({ kind: "navigate", destination: "poi-1" }, { id: "group", name: "group", botIds: ["b"] }), /locked/);
    assert.equal(queries, 1);
  } finally {
    await cold.close();
  }
});

test("concurrent new alias and canonical starts reserve once, even when the name changes", async () => {
  const { store, done, publish } = await syntheticRun();
  let starts = 0,
    renamed = false;
  let release!: () => void;
  const gate = new Promise<void>((r) => (release = r));
  const prayer = await Prayer.connect({
    baseUrl: "http://example.invalid/",
    fetch: async (url, init) => {
      const path = new URL(String(url)).pathname;
      if (path.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
      if (path.endsWith("/bots"))
        return Response.json([
          { botId: "a", name: renamed ? "New" : "Alpha" },
          { botId: "b", name: renamed ? "Alpha" : "Beta" },
        ]);
      if (path.endsWith("/bots/a")) return Response.json({ botId: "a", connection: "connected" });
      assert.ok(path.endsWith("/bots/a/action-runs"));
      assert.equal(init?.method, "POST");
      starts++;
      await gate;
      return Response.json({ botId: "a", runId: "first", status: "succeeded" });
    },
  });
  const runner = new JobSupervisor(prayer, store, publish);
  await runner.recover();
  const start = (id: string) => runner.start({ kind: "navigate", destination: "poi-1" }, { id: "group", name: "group", botIds: [id] });
  const attempts = await Promise.allSettled([start(" alpha "), start("a")]);
  assert.equal(attempts.filter((a) => a.status === "fulfilled").length, 1);
  renamed = true;
  await assert.rejects(start("New"), /locked/);
  release();
  const run = await done;
  assert.deepEqual(run.config.botIds, ["a"]);
  assert.equal(starts, 1);
});

for (const changed of [true, false])
  test("raw legacy child names require original run ownership " + (changed ? "after reassignment" : "on migration"), async () => {
    const { run, store, file, done, publish } = await syntheticRun();
    const state = run.botStates.b!;
    state.botId = "Old";
    state.child!.botId = "Old";
    run.botStates = { Old: state };
    run.config.botIds = ["Old"];
    await store.put(run);
    await store.close();
    const cold = await writer(file);
    const requests: string[] = [];
    const client = await Prayer.connect({
      baseUrl: "http://example.invalid/",
      fetch: async (url, init) => {
        const path = new URL(String(url)).pathname;
        requests.push(init?.method ?? "GET");
        if (path.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
        if (path.endsWith("/bots"))
          return Response.json([
            { botId: "b", name: changed ? "New" : "Old" },
            { botId: "c", name: changed ? "Old" : "Other" },
          ]);
        if (path.endsWith("/bots/b") || path.endsWith("/bots/c")) return Response.json({ botId: changed ? "c" : "b", connection: "connected" });
        if (changed) return Response.json({ error: { message: "missing", code: "not_found", retryable: false } }, { status: 404 });
        assert.ok(path.endsWith("/bots/b/action-runs/original"));
        return Response.json({ botId: "b", runId: "original", status: "succeeded" });
      },
    });
    const supervisor = new JobSupervisor(client, cold, publish);
    if (changed) {
      await assert.rejects(supervisor.recover(), /missing/);
      await assert.rejects(supervisor.start(run.config, { id: "s", name: "s", botIds: ["b"] }), /restored/);
    } else {
      await supervisor.recover();
      const final = await done;
      assert.equal(final.status, "succeeded");
      assert.deepEqual(final.config.botIds, ["b"]);
      assert.equal(final.botStates.b!.child!.botId, "b");
    }
    assert.ok(requests.every((method) => method === "GET"));
  });

for (const kind of ["actions"] as const)
  test(kind + " admission conflict racing halt never reaches the other run", async () => {
    const { run, store, done, publish } = await syntheticRun();
    run.config.botIds = ["b"];
    delete run.botStates.a;
    const state = run.botStates.b!;
    delete state.prayerRunId;
    state.prayerRunKind = kind;
    state.child = { kind, botId: "b", key: "shared", payload: { type: "dock" }, submitted: true, status: "reserved" };
    if (kind === "actions") {
      run.pluginId = "original";
      run.kind = "sample";
      run.config.kind = run.kind;
    }
    await store.put(run);
    let conflict!: () => void, release!: () => void;
    const submitted = new Promise<void>((r) => (conflict = r));
    const gate = new Promise<void>((r) => (release = r));
    const methods: string[] = [];
    const client = await Prayer.connect({
      baseUrl: "http://example.invalid/",
      fetch: async (url, init) => {
        const path = new URL(String(url)).pathname;
        if (path.endsWith("/meta")) return Response.json({ apiVersion: "1.0" });
        if (path.endsWith("/bots")) return Response.json([{ botId: "b" }]);
        if (path.endsWith("/bots/b")) return Response.json({ botId: "b", connection: "connected" });
        methods.push(init!.method!);
        const response = Response.json({ error: { code: "idempotency_conflict", message: "other work", retryable: false } }, { status: 409 });
        if (init!.method === "POST") {
          conflict();
          await gate;
        }
        return response;
      },
    });
    const supervisor = new JobSupervisor(client, store, publish, kind === "actions" ? ({ owner: () => "original" } as unknown as PluginRegistry) : undefined);
    await supervisor.recover();
    await submitted;
    await supervisor.stop(run.id, "halt_now");
    release();
    const stopped = await done;
    assert.equal(stopped.botStates.b?.child?.status, "reserved");
    assert.equal(stopped.botStates.b?.child?.runId, undefined);
    assert.deepEqual(methods, ["POST", "QUERY"]);
    await assert.rejects(supervisor.delete(run.id), /unresolved/);
  });
