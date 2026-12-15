import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import fs from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import test, { type TestContext } from "node:test";
import { DatabaseSync } from "node:sqlite";
import { lockSidecar, requireLeasePlatform, syncJobDirectory } from "./lease.js";
import { JobRunStore } from "./store.js";
import type { JobRun } from "./types.js";

async function fixture(t: TestContext) {
  const dir = await fs.mkdtemp(path.join(tmpdir(), "job lease-"));
  const home = path.join(dir, "data");
  const alias = path.join(dir, "alias");
  await fs.mkdir(home);
  await fs.symlink(home, alias, process.platform === "win32" ? "junction" : "dir");
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  return { file: path.join(home, "jobs.json"), alias: path.join(alias, "jobs.json") };
}

const record: JobRun = {
  id: "original",
  squadId: "s",
  squadName: "group",
  kind: "navigate",
  config: { kind: "navigate", destination: "poi-1", botIds: [] },
  status: "queued",
  phase: "reserved",
  createdAt: "2026-01-01",
  updatedAt: "2026-01-01",
  summary: {},
  botStates: {},
  events: [],
  revision: 1,
};

function contender(t: TestContext, file: string) {
  const source = import.meta.url.endsWith(".ts");
  const moduleUrl = new URL(source ? "./store.ts" : "./store.js", import.meta.url);
  const code = `
    import {JobRunStore} from ${JSON.stringify(moduleUrl.href)};
    let store;
    process.on("message", async command => {
      if (command === "release") {
        await store.close();
        process.send("released");
        return;
      }
      store = new JobRunStore(process.argv[1] + command);
      try {
        await store.claim();
      } catch (error) {
        // A Linux socket collision must never hide two SQLite winners.
        if (error.code !== "EADDRINUSE" || error.cause?.code !== "ERR_SQLITE_ERROR") throw error;
        process.send("busy");
        return;
      }
      await store.put(${JSON.stringify(record)});
      process.send("owner");
    });
    process.send("ready");
  `;
  const child = spawn(process.execPath, [...(source ? ["--import", "tsx"] : []), "--input-type=module", "--eval", code, file], {
    stdio: ["ignore", "ignore", "inherit", "ipc"],
  });
  const exited = once(child, "exit");
  t.after(async () => {
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
    await exited;
  });
  function receive() {
    return Promise.race([
      once(child, "message").then(([result]) => result),
      exited.then(() => {
        throw new Error("writer exited before reporting");
      }),
    ]);
  }
  return {
    child,
    ready: receive(),
    exited,
    send(command: string) {
      const result = receive();
      child.send(command);
      return result;
    },
  };
}

test("two processes race through aliases and a crash releases ownership without deleting the sidecar", { timeout: 30000 }, async (t) => {
  const { file, alias } = await fixture(t);
  const contenders = [contender(t, file), contender(t, alias)];
  assert.deepEqual(await Promise.all(contenders.map((c) => c.ready)), ["ready", "ready"]);
  // Start both processes before racing. Keep the winner locked until
  // both replies arrive, then repeat on fresh and existing sidecars.
  const round = (command: string) => Promise.all(contenders.map((c) => c.send(command)));
  for (let index = 0; index < 6; index++) {
    for (let pass = 0; pass < 2; pass++) {
      assert.deepEqual((await round(String(index))).sort(), ["busy", "owner"]);
      assert.deepEqual(await round("release"), ["released", "released"]);
    }
  }
  const replies = await round("");
  assert.deepEqual([...replies].sort(), ["busy", "owner"]);
  const winner = contenders[replies.indexOf("owner")]!;
  const loser = contenders[replies.indexOf("busy")]!;
  loser.child.disconnect();
  assert.equal((await loser.exited)[0], 0);
  const next = new JobRunStore(alias);
  await assert.rejects(next.claim(), { code: "EADDRINUSE" });
  await assert.rejects(next.put(record), /lease/);
  await assert.rejects(next.delete("original"), /lease/);
  const lock = file + ".lease.sqlite";
  const before = await fs.stat(lock, { bigint: true });
  winner.child.kill("SIGKILL");
  await winner.exited;
  await next.claim();
  try {
    assert.equal(next.get("original")?.revision, 1);
    await next.put({ ...record, revision: 2 });
    assert.equal((await fs.stat(lock, { bigint: true })).ino, before.ino);
    await assert.rejects(new JobRunStore(file).claim(), { code: "EADDRINUSE" });
  } finally {
    await next.close();
  }
  const restarted = new JobRunStore(file);
  await restarted.claim();
  assert.equal(restarted.get("original")?.revision, 2);
  await restarted.close();
});

test("SQLite retries a transient reader, bounds persistent contention and preserves other errors", { timeout: 5000 }, async (t) => {
  const { file } = await fixture(t);
  const sidecar = file + ".lease.sqlite";
  const reader = new DatabaseSync(sidecar);
  reader.exec("BEGIN; SELECT count(*) FROM sqlite_schema");
  // The initial synchronous BEGIN fails before the first asynchronous wait.
  const pending = lockSidecar(sidecar);
  reader.close();
  const owner = await pending;
  try {
    await assert.rejects(lockSidecar(sidecar), { code: "EADDRINUSE" });
    const probe = new DatabaseSync(sidecar);
    try {
      assert.throws(() => probe.exec("BEGIN EXCLUSIVE"), /locked/);
    } finally {
      probe.close();
    }
  } finally {
    owner.close();
  }
  await fs.writeFile(sidecar, "not a SQLite database".repeat(64));
  await assert.rejects(lockSidecar(sidecar), { code: "ERR_SQLITE_ERROR", message: /not a database/ });
});

test("the filesystem lease excludes an independent SQLite writer across atomic replacements", async (t) => {
  const { file, alias } = await fixture(t);
  const owner = new JobRunStore(file);
  await owner.claim();
  try {
    const reserved = new JobRunStore(alias + ".lease.sqlite");
    await assert.rejects(reserved.load(), /Reserved/);
    await assert.rejects(reserved.claim(), /Reserved/);
    for (const revision of [1, 2]) {
      await owner.put({ ...record, revision });
      const upper = path.join(path.dirname(alias), "JOBS.JSON");
      if (
        await fs.stat(upper).then(
          () => true,
          () => false,
        )
      ) {
        await assert.rejects(new JobRunStore(upper).claim(), { code: "EADDRINUSE" });
      }
      const probe = new DatabaseSync(alias + ".lease.sqlite");
      try {
        assert.throws(() => probe.exec("BEGIN EXCLUSIVE"), /locked/);
      } finally {
        probe.close();
      }
      await assert.rejects(new JobRunStore(alias).claim(), { code: "EADDRINUSE" });
    }
    const other = new JobRunStore(file + ".different");
    await other.claim();
    await other.close();
    const writes = [3, 4, 5].map((revision) => owner.put({ ...record, revision }));
    const closing = owner.close();
    assert.equal(owner.ownsLease, false);
    await assert.rejects(owner.put(record), /lease/);
    await Promise.all([...writes, closing]);
  } finally {
    await owner.close();
  }
  const next = new JobRunStore(alias);
  await next.claim();
  assert.equal(next.get(record.id)?.revision, 5);
  await next.close();
});

test("file aliases preserve the link and hard-linked snapshots fail closed", async (t) => {
  const { file } = await fixture(t);
  await fs.writeFile(file, JSON.stringify({ schemaVersion: 1, runs: [] }));
  if (process.platform !== "win32") {
    await fs.symlink(file, file + ".link");
    const owner = new JobRunStore(file + ".link");
    await owner.claim();
    try {
      await owner.put(record);
      assert.ok((await fs.lstat(file + ".link")).isSymbolicLink());
      await assert.rejects(new JobRunStore(file).claim(), { code: "EADDRINUSE" });
    } finally {
      await owner.close();
    }
  }
  await fs.link(file, file + ".hard");
  await assert.rejects(new JobRunStore(file + ".hard").claim(), /single-link/);
  await assert.rejects(new JobRunStore(file).claim(), /single-link/);
});

test("failed checkpoint load releases the lease without overwriting data", async (t) => {
  const { file } = await fixture(t);
  await fs.writeFile(file, "broken");
  const store = new JobRunStore(file);
  await assert.rejects(store.claim(), SyntaxError);
  assert.equal(store.ownsLease, false);
  assert.equal(await fs.readFile(file, "utf8"), "broken");
  await fs.writeFile(file, JSON.stringify({ schemaVersion: 1, runs: [] }));
  await store.claim();
  await store.close();
});

test("Linux retains exclusion against the previous abstract socket owner", { skip: process.platform !== "linux" }, async (t) => {
  const { file } = await fixture(t);
  const guard = createServer();
  guard.listen("\0prayer-jobs-" + createHash("sha256").update(file).digest("hex"));
  await once(guard, "listening");
  const store = new JobRunStore(file);
  try {
    await assert.rejects(store.claim(), { code: "EADDRINUSE" });
  } finally {
    guard.close();
  }
  await store.claim();
  await store.close();
});

test("unsupported systems fail closed and only known directory sync limits are tolerated", async () => {
  assert.throws(() => requireLeasePlatform("freebsd"), /Unsupported/);
  let opened = 0,
    closed = 0;
  const fake = (code: string) => async () => {
    opened++;
    return {
      sync: async () => {
        throw Object.assign(new Error(code), { code });
      },
      close: async () => {
        closed++;
      },
    } as unknown as fs.FileHandle;
  };
  await syncJobDirectory("unused", "win32", fake("EPERM"));
  assert.equal(opened, 0);
  for (const code of ["EINVAL", "ENOTSUP"]) await syncJobDirectory("unused", "darwin", fake(code));
  for (const platform of ["linux", "darwin"] as const) {
    for (const code of ["EPERM", "EIO", "EACCES", "ENOSPC"]) await assert.rejects(syncJobDirectory("unused", platform, fake(code)), { code });
    await assert.rejects(
      syncJobDirectory("unused", platform, async () => {
        throw new Error("directory open failed");
      }),
      /open failed/,
    );
  }
  await assert.rejects(syncJobDirectory("unused", "linux", fake("EINVAL")), { code: "EINVAL" });
  assert.equal(opened, closed);
});

test("file sync failure preserves the prior snapshot and releases the failed writer on close", async (t) => {
  const { file } = await fixture(t);
  const store = new JobRunStore(file);
  await store.claim();
  await store.put(record);
  const open = fs.open;
  const mock = t.mock.method(fs, "open", async (...args: Parameters<typeof open>) => {
    const handle = await open(...args);
    if (args[1] === "wx")
      handle.sync = async () => {
        throw Object.assign(new Error("file sync denied"), { code: "EPERM" });
      };
    return handle;
  });
  try {
    await assert.rejects(store.put({ ...record, revision: 2 }), { code: "EPERM" });
    await assert.rejects(store.close(), { code: "EPERM" });
  } finally {
    mock.mock.restore();
  }
  assert.equal(
    (await fs.readdir(path.dirname(file))).some((name) => name.endsWith(".tmp")),
    false,
  );
  const next = new JobRunStore(file);
  await next.claim();
  assert.equal(next.get(record.id)?.revision, 1);
  await next.close();
});
