import assert from "node:assert/strict";
import test from "node:test";
import {
  PrayerAccountManager,
  PrayerActionExecutor,
  prayerActions,
} from "../src/prayer/index.js";
import { FakePrayerClient } from "./fake-prayer.js";

test("executor: 404 run_not_found (Prayer restart) returns reconcile and NEVER blindly retries", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b1", username: "MinerOne", credits: 5000 });
  fake.enqueueFault("b1", { kind: "run_not_found", applyBeforeFail: true });

  const accounts = new PrayerAccountManager(fake);
  const executor = new PrayerActionExecutor(accounts, { pollMs: 10, reconcileWaitMs: 50 });

  const res = await executor.execute("b1", [
    prayerActions.buy({ item: "fuel_cell", quantity: 5, max_price: 20, place_order: false }),
  ]);

  assert.equal(res.ok, false);
  assert.equal(res.uncertain, true);
  assert.equal(res.disposition, "reconcile");
  // Must have dispatched EXACTLY ONCE — zero blind retry!
  assert.equal(fake.dispatched.length, 1);
  // Live refreshed snapshot shows the mutation actually landed before the restart.
  assert.equal(res.snapshot.fleet.bots["b1"]?.state.cargo["fuel_cell"], 5);
});

test("executor: progress.disposition === 'reconcile' returns uncertain without retrying", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b1", username: "TraderOne", credits: 5000 });
  fake.enqueueFault("b1", { kind: "reconcile", applyBeforeFail: true, status: "failed" });

  const accounts = new PrayerAccountManager(fake);
  const executor = new PrayerActionExecutor(accounts, { pollMs: 10, reconcileWaitMs: 50 });

  const res = await executor.execute("b1", [
    prayerActions.transfer({
      from: { kind: "cargo" },
      to: { kind: "faction" },
      subject: { kind: "credits", quantity: 1000 },
    }),
  ]);

  assert.equal(res.ok, false);
  assert.equal(res.uncertain, true);
  assert.equal(res.disposition, "reconcile");
  assert.equal(fake.dispatched.length, 1);
  assert.equal(res.snapshot.fleet.bots["b1"]?.state.player.credits, 4000);
});

test("executor: 409 lane_busy surfaces laneBusy without preempting", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b1" });
  fake.enqueueFault("b1", { kind: "lane_busy" });

  const accounts = new PrayerAccountManager(fake);
  const executor = new PrayerActionExecutor(accounts, { pollMs: 10 });

  const res = await executor.execute("b1", [prayerActions.undock()]);
  assert.equal(res.ok, false);
  assert.equal(res.laneBusy, true);
  assert.equal(fake.halts.length, 0);
});

test("executor: AbortSignal cancels active run cleanly", async () => {
  const fake = new FakePrayerClient();
  fake.addBot({ id: "b1" });
  fake.enqueueFault("b1", { kind: "delay", ms: 2_000 });

  const accounts = new PrayerAccountManager(fake);
  const executor = new PrayerActionExecutor(accounts, { pollMs: 10 });
  const controller = new AbortController();

  setTimeout(() => controller.abort(), 30);
  const res = await executor.execute("b1", [prayerActions.undock()], { signal: controller.signal });

  assert.equal(res.ok, false);
  assert.equal(res.aborted, true);
  assert.equal(fake.cancels.length, 1);
});
