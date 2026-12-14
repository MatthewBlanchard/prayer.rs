import fs from "fs/promises";
import path from "path";
import { createHash } from "node:crypto";
import { createServer, type Server } from "node:net";
import type { JobRun } from "./types.js";

type JobRunsFile = { schemaVersion: 1; runs: JobRun[] };

export class JobRunStore {
  private runs = new Map<string, JobRun>();
  private writeChain = Promise.resolve();
  constructor(private readonly filePath: string) {}
  private owner?: Server;
  // A Linux abstract socket is a process-lifetime lease. No stale PID files
  // survive a crash. Embedded hosts can supply their own single writer.
  async claim(): Promise<void> {
    const owner = createServer((socket) => socket.destroy());
    const key = createHash("sha256").update(path.resolve(this.filePath)).digest("hex");
    await new Promise<void>((resolve, reject) => {
      owner.once("error", reject);
      owner.listen("\0prayer-jobs-" + key, resolve);
    });
    this.owner = owner;
  }
  get ownsLease() {
    return this.owner?.listening === true;
  }
  close() {
    this.owner?.close();
  }
  async load(): Promise<void> {
    try {
      const parsed = JSON.parse(await fs.readFile(this.filePath, "utf8")) as JobRunsFile;
      if (parsed.schemaVersion !== 1) throw new Error(`unsupported job run schema ${String(parsed.schemaVersion)}`);
      const runs = new Map<string, JobRun>();
      if (!Array.isArray(parsed.runs)) throw new Error("missing runs");
      for (const run of parsed.runs) {
        if (!run.id || runs.has(run.id) || !Number.isSafeInteger(run.revision) || !Array.isArray(run.config.botIds))
          throw new Error("invalid or duplicate run");
        for (const [id, state] of Object.entries(run.botStates)) {
          const child = state.child;
          if (
            state.botId !== id ||
            (child &&
              (!child.key ||
                child.botId !== id ||
                !child.payload ||
                (state.prayerRunId && child.runId !== state.prayerRunId) ||
                (child.kind === "script") !== (typeof child.payload === "string")))
          ) {
            throw new Error("conflicting child identity");
          }
        }
        runs.set(run.id, run);
      }
      this.runs = runs;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
  }
  list(): JobRun[] {
    return [...this.runs.values()].sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  }
  get(id: string): JobRun | undefined {
    return this.runs.get(id);
  }
  async put(run: JobRun): Promise<void> {
    this.runs.set(run.id, run);
    await this.persist();
  }
  async delete(id: string): Promise<boolean> {
    const deleted = this.runs.delete(id);
    if (deleted) await this.persist();
    return deleted;
  }
  private persist(): Promise<void> {
    const snapshot = JSON.stringify({ schemaVersion: 1, runs: this.list() } satisfies JobRunsFile, null, 2) + "\n";
    this.writeChain = this.writeChain.then(async () => {
      await fs.mkdir(path.dirname(this.filePath), { recursive: true });
      const temporary = `${this.filePath}.tmp`;
      const file = await fs.open(temporary, "w", 0o600);
      try {
        await file.writeFile(snapshot);
        await file.sync();
      } finally {
        await file.close();
      }
      await fs.rename(temporary, this.filePath);
      const directory = await fs.open(path.dirname(this.filePath), "r");
      try {
        await directory.sync();
      } finally {
        await directory.close();
      }
    });
    return this.writeChain;
  }
}
