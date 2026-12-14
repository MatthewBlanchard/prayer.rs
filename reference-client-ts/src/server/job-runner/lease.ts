import { createHash } from "node:crypto";
import fs from "node:fs/promises";
import { createServer, type Server } from "node:net";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as delay } from "node:timers/promises";

export function requireLeasePlatform(platform: NodeJS.Platform) {
  if (platform !== "linux" && platform !== "darwin" && platform !== "win32") throw new Error(`Unsupported job store platform ${platform}`);
}

async function entry(file: string) {
  try {
    return await fs.lstat(file);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    return undefined;
  }
}

export async function canonicalStore(file: string) {
  const directory = path.dirname(file);
  const name = path.basename(file);
  if (process.platform === "win32" && /[:]|[. ]$/.test(name)) throw new Error("Invalid Windows job store name");
  const target = (await entry(file)) ? await fs.realpath(file) : path.join(await fs.realpath(directory), name);
  // Even closing an unrelated descriptor for a SQLite lock file can
  // release process-wide POSIX locks. Keep readers off the sidecar too.
  if (/\.lease\.sqlite(?:-journal|-shm|-wal)?$/i.test(target)) throw new Error("Reserved job lease path");
  const existing = await entry(target);
  if (existing && (!existing.isFile() || existing.nlink !== 1)) throw new Error("Expected a single-link regular job file");
  return target;
}

// Hold the old Linux name too, so an older host using the same configured
// path cannot start while this writer is active.
async function legacyGuard(file: string) {
  const server = createServer((socket) => socket.destroy());
  const key = createHash("sha256").update(file).digest("hex");
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen({ path: "\0prayer-jobs-" + key, exclusive: true }, resolve);
  });
  server.unref();
  return server;
}

// Two simultaneous BEGIN EXCLUSIVE calls can both fail while upgrading
// shared locks. Drop the entire connection before waiting, including any
// pending lock. Never wait inside SQLite on the server's event loop.
export async function lockSidecar(sidecar: string): Promise<DatabaseSync> {
  for (let attempt = 0; ; attempt++) {
    let db: DatabaseSync | undefined;
    try {
      db = new DatabaseSync(sidecar);
      db.exec("PRAGMA busy_timeout = 0; BEGIN EXCLUSIVE");
      return db;
    } catch (error) {
      db?.close();
      const { code, errcode, message } = error as { code?: string; errcode?: number; message?: string };
      // Extended SQLite result codes retain the primary code in the low byte.
      // Early node:sqlite versions expose only SQLite text and a generic code.
      const busy = errcode === undefined ? message === "database is locked" : (errcode & 0xff) === 5;
      if (code !== "ERR_SQLITE_ERROR" || !busy) throw error;
      if (attempt === 5) throw Object.assign(new Error("EADDRINUSE job store already claimed", { cause: error }), { code: "EADDRINUSE" });
      const base = 2 ** (attempt + 1);
      await delay(base + Math.floor(Math.random() * base));
    }
  }
}

export interface JobLease {
  file: string;
  release(): void;
}

export async function acquireJobLease(input: string): Promise<JobLease> {
  requireLeasePlatform(process.platform);
  const configured = path.resolve(input);
  await fs.mkdir(path.dirname(configured), { recursive: true });
  const file = await canonicalStore(configured);
  // The lock must not be on the inode replaced by each snapshot rename.
  // SQLite owns the OS locks. Never unlink the sidecar, even after a crash.
  const sidecar = file + ".lease.sqlite";
  const existing = await entry(sidecar);
  if (existing && (!existing.isFile() || existing.nlink !== 1)) throw new Error("Invalid job lease file");
  const guards: Server[] = [];
  const db = await lockSidecar(sidecar);
  function release() {
    try {
      db.close();
    } finally {
      for (const guard of guards) guard.close();
    }
  }
  try {
    if (process.platform === "linux") {
      for (const name of new Set([configured, file])) guards.push(await legacyGuard(name));
    }
    return { file, release };
  } catch (error) {
    release();
    throw error;
  }
}

// Windows Node cannot open a directory as a syncable file. Never suppress
// failures from writing, syncing or replacing the snapshot itself.
export async function syncJobDirectory(directory: string, platform: NodeJS.Platform = process.platform, open = fs.open) {
  requireLeasePlatform(platform);
  if (platform === "win32") return;
  const handle = await open(directory, "r");
  try {
    await handle.sync();
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (platform !== "darwin" || (code !== "EINVAL" && code !== "ENOTSUP")) throw error;
  } finally {
    await handle.close();
  }
}
