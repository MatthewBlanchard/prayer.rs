import fs from "fs/promises";
import path from "path";
import { randomUUID } from "node:crypto";
import { acquireJobLease, canonicalStore, syncJobDirectory, type JobLease } from "./lease.js";
import type { JobRun } from "./types.js";

type JobRunsFile = { schemaVersion: 1; runs: JobRun[] };

export class JobRunStore {
  private runs = new Map<string, JobRun>();
  private writeChain = Promise.resolve();
  constructor(private readonly filePath: string) {}
  private owner?: JobLease;
  private claiming = false;
  private closing?: Promise<void>;

  async claim(): Promise<void> {
    if (this.owner || this.claiming || this.closing) throw new Error("Job store already claimed or closed");
    this.claiming = true;
    try {
      const owner = await acquireJobLease(this.filePath);
      this.owner = owner;
      this.runs.clear();
      try {
        await this.load();
      } catch (error) {
        this.owner = undefined;
        owner.release();
        throw error;
      }
    } finally {
      this.claiming = false;
    }
  }
  get ownsLease() {
    return !!this.owner && !this.claiming && !this.closing;
  }
  close(): Promise<void> {
    if (this.claiming) throw new Error("Job store acquisition in progress");
    const owner = this.owner;
    if (!owner) return Promise.resolve();
    return (this.closing ??= this.writeChain.finally(() => {
      this.owner = undefined;
      owner.release();
    }));
  }
  private requireOwner() {
    if (!this.owner || this.claiming || this.closing) throw new Error("Job store writer lease required");
    return this.owner.file;
  }
  async load(): Promise<void> {
    try {
      const parsed = JSON.parse(await fs.readFile(this.owner?.file ?? (await canonicalStore(path.resolve(this.filePath))), "utf8")) as JobRunsFile;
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
                child.kind !== "actions" ||
                typeof child.payload === "string"))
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
    this.requireOwner();
    this.runs.set(run.id, run);
    await this.persist();
  }
  async delete(id: string): Promise<boolean> {
    this.requireOwner();
    const deleted = this.runs.delete(id);
    if (deleted) await this.persist();
    return deleted;
  }
  private persist(): Promise<void> {
    const snapshot = JSON.stringify({ schemaVersion: 1, runs: this.list() } satisfies JobRunsFile, null, 2) + "\n";
    const destination = this.requireOwner();
    this.writeChain = this.writeChain.then(async () => {
      const temporary = destination + "." + randomUUID() + ".tmp";
      const file = await fs.open(temporary, "wx", 0o600);
      try {
        try {
          await file.writeFile(snapshot);
          await file.sync();
        } finally {
          await file.close();
        }
        await fs.rename(temporary, destination);
      } catch (error) {
        await fs.unlink(temporary).catch(() => undefined);
        throw error;
      }
      await syncJobDirectory(path.dirname(destination));
    });
    return this.writeChain;
  }
}
