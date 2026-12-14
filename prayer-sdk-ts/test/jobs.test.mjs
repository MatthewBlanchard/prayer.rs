import test from "node:test";
import assert from "node:assert/strict";
import {
  queueFacts,
  readHistory,
  historyBetween,
  recoverAction,
  stoppedFailure,
  reserveMovement,
} from "../dist/src/index.js";

test("absence of busy flags is weaker than confirmed idle", () => {
  const scheduler = {
    halted: false,
    runningAction: false,
    pendingActions: 0,
    interruptActive: false,
  };
  assert.equal(queueFacts({ scheduler }).idle, true);
  assert.equal(
    queueFacts({ scheduler, scriptExecution: { state: "running" } }).idle,
    false,
  );
  for (const key of Object.keys(scheduler)) {
    const partial = { ...scheduler };
    delete partial[key];
    assert.equal(queueFacts({ scheduler: partial }).confirmedIdle, false);
  }
  assert.equal(
    queueFacts({ scheduler: { ...scheduler, owner: {} } }).occupied,
    true,
  );
});

test("time boundaries include ties but not overlapping, missing or reversed pages", async () => {
  const row = (id, t) => ({ id, created_at: new Date(t).toISOString() });
  const pages = [
    [row(4, 200), row(3, 100)],
    [row(2, 100), row(1, 50)],
  ];
  const read = async (i) => ({ entries: pages[i - 1], has_more: true });
  assert.deepEqual(
    (await historyBetween(read, 100, 200, 2)).map((x) => x.id),
    [4, 3, 2],
  );
  assert.equal(await historyBetween(read, 100, 200, 1), undefined);
  for (const page of [
    [],
    [row(3, 100)],
    [row(2, 101)],
    [{ id: 1, created_at: "?" }],
  ]) {
    pages[1] = page;
    assert.equal(await historyBetween(read, 100, 200, 2), undefined);
  }
  assert.equal(
    await readHistory(async () => ({ entries: [1], has_more: false }), {
      maxPages: 2,
      complete: () => false,
    }),
    undefined,
  );
  const signal = AbortSignal.abort();
  await assert.rejects(
    readHistory(read, { maxPages: 2, signal, complete: () => false }),
    { name: "AbortError" },
  );
});

test("existing receipt lookup never dispatches and checks each identity", async () => {
  const signal = new AbortController().signal;
  const good = {
    botId: "b",
    runId: "r",
    status: "succeeded",
    outcome: { status: "succeeded" },
  };
  const resume = (result, opts = {}) =>
    recoverAction(
      {
        lookupRun: async () => "r",
        advanced: { api: { getActionRun: async () => result } },
        bot: async () => ({
          actionRun: async () => ({
            id: "r",
            snapshot: good,
            wait: async () => good,
          }),
        }),
      },
      "b",
      "one",
      [],
      { signal, ...opts },
    );
  assert.equal(await resume({ ...good, status: "running" }), good);
  for (const patch of [
    { botId: "z" },
    { runId: "z" },
    { progress: { disposition: "reconcile" } },
    { outcome: { status: "failed" } },
  ])
    await assert.rejects(resume({ ...good, ...patch }));
  await assert.rejects(resume(good, { expectedId: "z" }));
  await assert.rejects(
    resume(good, { join: async () => ({ ...good, runId: "z" }) }),
  );
  await assert.rejects(
    resume(good, {
      validate() {
        throw Error("changed");
      },
    }),
    /changed/,
  );
  const missing = { lookupRun: async () => null };
  assert.equal(await recoverAction(missing, "b", "k", [], { signal }), null);
  await assert.rejects(
    recoverAction(missing, "b", "k", [], { signal, join: () => assert.fail() }),
    /unresolved/,
  );
});

test("failure evidence rejects ambiguous progress and interrupted writes", () => {
  const failed = {
    botId: "b",
    runId: "r",
    status: "failed",
    outcome: { status: "failed" },
  };
  assert.equal(stoppedFailure(failed, "b", "r"), true);
  assert.equal(stoppedFailure(failed, "b", "x"), false);
  for (const patch of [
    { interrupt: true },
    { nativeSuccess: true },
    { reason: "unknown_effect" },
    { disposition: "reconcile" },
  ])
    assert.equal(
      stoppedFailure(
        {
          ...failed,
          progress: { reason: "refused", disposition: "stop", ...patch },
        },
        "b",
        "r",
      ),
      false,
    );
});

test("reservation errors never start or release a movement", async () => {
  const log = [];
  const api = {
    reserveMarketMovement: async (_, key) => {
      log.push(key);
      return { accepted: true, movement: { movementId: "m" } };
    },
  };
  await assert.rejects(
    reserveMovement(
      api,
      {},
      "k",
      async (id) => {
        log.push(id);
        throw Error("disk");
      },
      "busy",
    ),
    /disk/,
  );
  await assert.rejects(
    reserveMovement(
      { reserveMarketMovement: async () => ({ accepted: false }) },
      {},
      "k",
      () => assert.fail(),
      "busy",
    ),
    /busy/,
  );
  assert.deepEqual(log, ["k", "m"]);
});
