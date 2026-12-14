import type { ActionRun, Prayer, ScriptRun } from "@prayer/sdk";
import { JOB_DEFINITIONS } from "./definitions.js";
import { scriptFor } from "./scripts.js";
import { JobRunStore } from "./store.js";
import { ACTIVE_JOB_STATUSES, type JobRun, type ChildIntent } from "./types.js";
import { parseJobConfig } from "./validation.js";
import type { PluginRegistry } from "../plugins/registry.js";

type Turn = { pollMs?: number; name: string; render: typeof scriptFor };
const claims = (run: JobRun) => [...new Set([...run.config.botIds, ...(run.helpers ?? []), ...Object.keys(run.botStates).filter((id) => held(run, id))])];
const held = (run: JobRun, id: string) => {
  const state = run.botStates[id];
  if (state?.child) return ["reserved", "running", "reconcile"].includes(state.child.status);
  return Boolean(state?.prayerRunId && !["succeeded", "cancelled", "failed"].includes(state.status));
};
type StopMode = "after_current" | "halt_now";
type ActiveProcess = {
  children: Map<string, Promise<unknown>>;
  controller: AbortController;
  handles: Map<string, ScriptRun | ActionRun>;
  stopSettled?: Promise<void>;
};

export class JobSupervisor {
  private turn: Turn = { name: "initial", render: scriptFor };
  private generation = 1;
  get revision() {
    return { generation: this.generation, name: this.turn.name };
  }
  async selectProfile(expected: number, name: "standard" | "patient") {
    return this.replaceTurn(expected, async () => ({ name, render: scriptFor, pollMs: name === "patient" ? 2000 : 500 }), 2000);
  }
  async replaceTurn(expected: number, prepare: () => Promise<Turn>, budgetMs: number) {
    const deadline = performance.now() + budgetMs;
    const candidate = await Promise.race([
      prepare(),
      new Promise<never>((_, reject) => {
        setTimeout(() => reject(new Error("late candidate")), budgetMs).unref();
      }),
    ]);
    const probe = candidate.render({ kind: "script", botIds: ["sample"], script: "wait 1;" });
    if (
      !candidate.name ||
      !Number.isSafeInteger(candidate.pollMs ?? 500) ||
      (candidate.pollMs ?? 500) < 100 ||
      (candidate.pollMs ?? 500) > 15000 ||
      !probe.trim() ||
      performance.now() >= deadline ||
      this.generation !== expected
    )
      throw new Error("invalid or stale candidate");
    this.turn = Object.freeze({ ...candidate });
    this.generation++;
    return this.revision;
  }
  private readonly active = new Map<string, ActiveProcess>();
  private readonly locks = new Map<string, string>();
  constructor(
    private readonly prayer: Prayer,
    private readonly store: JobRunStore,
    private readonly publish: (run: JobRun) => void,
    private readonly plugins?: PluginRegistry,
  ) {}
  listDefinitions() {
    return [...JOB_DEFINITIONS, ...(this.plugins?.definitions() ?? [])];
  }
  listRuns(filter: { status?: string; kind?: string; limit?: number } = {}) {
    return this.store
      .list()
      .filter((run) => !filter.status || run.status === filter.status)
      .filter((run) => !filter.kind || run.kind === filter.kind)
      .slice(0, filter.limit ?? 50);
  }
  getRun(id: string) {
    return this.store.get(id);
  }
  private restored = false;
  async start(input: unknown, squad: { id: string; name: string; botIds: string[] }): Promise<JobRun> {
    if (!this.restored) throw new Error("claims have not been restored");
    const fleet = await this.prayer.bots();
    const identifiers = new Map(fleet.flatMap((bot) => [[bot.botId, bot.botId], ...(bot.name ? [[bot.name, bot.botId] as const] : [])]));
    const config = parseJobConfig({ ...(input as Record<string, unknown>), botIds: squad.botIds.map((id) => identifiers.get(id) ?? id) }, this.plugins);
    for (const botId of config.botIds) if (this.locks.has(botId)) throw new Error(`bot ${botId} is locked by run ${this.locks.get(botId)}`);
    const now = new Date().toISOString();
    const known = new Map(fleet.map((bot) => [bot.botId, bot]));
    const run: JobRun = {
      id: `job_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}`,
      pluginId: this.plugins?.owner(config.kind),
      squadId: squad.id,
      squadName: squad.name,
      kind: config.kind,
      config,
      status: "queued",
      phase: "queued",
      createdAt: now,
      updatedAt: now,
      summary: { bots: config.botIds.length, completed: 0, failed: 0 },
      botStates: Object.fromEntries(
        config.botIds.map((botId) => [botId, { botId, name: known.get(botId)?.name ?? undefined, status: "queued", updatedAt: now }]),
      ),
      events: [{ at: now, level: "info", message: "Run queued" }],
      revision: 1,
    };
    this.reserve(run);
    try {
      await this.store.put(run);
    } catch (error) {
      this.release(run);
      throw error;
    }
    this.publish(run);
    this.launch(run);
    return run;
  }
  async stop(id: string, mode: StopMode = "after_current"): Promise<JobRun> {
    const run = this.requireRun(id);
    const process = this.active.get(id);
    if (!ACTIVE_JOB_STATUSES.has(run.status)) throw new Error("run is already terminal");
    if (!process) throw new Error("run process is not active");
    await this.update(
      run,
      {
        status: "stopping",
        stopMode: mode,
        phase: mode === "halt_now" ? "halting" : "finishing current operations",
        stopRequestedAt: new Date().toISOString(),
      },
      `Stop requested (${mode})`,
    );
    if (mode === "halt_now") {
      process.controller.abort(new Error("stop requested"));
      process.stopSettled = this.resolveStopped(run);
      await process.stopSettled;
    }
    return run;
  }
  private async resolveStopped(run: JobRun) {
    const pending = claims(run).filter((id) => held(run, id));
    const results = await Promise.allSettled(
      pending.map(async (id) => {
        const state = run.botStates[id]!;
        const child = state.child;
        const kind = child?.kind ?? state.prayerRunKind ?? "script";
        const options = { followRecovery: true };
        if (child?.submitted === false && !child.runId && !state.prayerRunId) {
          child.status = "rejected";
          await this.setBot(run, id, { child, status: "cancelled" });
          return;
        }
        let original = child?.runId ?? state.prayerRunId;
        for (let attempt = 0; child && !original && attempt < 5; attempt++) {
          if (attempt) await new Promise((resolve) => setTimeout(resolve, 100 * 2 ** attempt));
          original = (await this.prayer.lookupRun(id, kind, child.key, options)) ?? undefined;
        }
        if (!original) throw new Error("No original receipt available");
        const bot = await this.prayer.bot(id, options);
        const handle = kind === "actions" ? await bot.actionRun(original, options) : await bot.scriptRun(original, options);
        if (handle.id !== original) throw new Error("child identity changed");
        if (run.stopMode === "halt_now" && handle.snapshot.status === "running") {
          // A lost cancellation response is followed only by reads.
          await handle.cancel("job halted by user").catch(() => undefined);
        }
        const result = await handle.wait({ ...options, pollMs: child?.pollMs ?? 500 });
        if (result.progress?.disposition === "reconcile") throw new Error("unresolved effect");
        if (child) {
          child.runId = original;
          child.status = result.status === "succeeded" ? "confirmed" : "rejected";
          child.progress = result.progress;
        }
        await this.setBot(run, id, { child, prayerRunId: original, status: result.status === "succeeded" ? "succeeded" : "cancelled" });
      }),
    );
    if (results.some((r) => r.status === "rejected")) await this.update(run, { phase: "reconciliation required" }, "Original receipt unavailable", "warning");
  }
  async delete(id: string) {
    const run = this.requireRun(id);
    if (ACTIVE_JOB_STATUSES.has(run.status) || claims(run).some((id) => held(run, id))) throw new Error("active or unresolved runs cannot be deleted");
    return this.store.delete(id);
  }
  private reserve(run: JobRun) {
    for (const id of claims(run)) {
      const owner = this.locks.get(id);
      if (owner && owner !== run.id) throw new Error("conflicting job claim");
    }
    for (const id of claims(run)) this.locks.set(id, run.id);
  }
  private release(run: JobRun) {
    for (const id of claims(run)) if (!held(run, id) && this.locks.get(id) === run.id) this.locks.delete(id);
  }
  async recover(): Promise<void> {
    // Restore every claim before the first asynchronous operation.
    for (const run of this.store.list()) {
      for (const id of claims(run)) {
        if (!run.config.botIds.includes(id) && !run.helpers?.includes(id)) (run.helpers ??= []).push(id);
      }
      if (ACTIVE_JOB_STATUSES.has(run.status)) this.reserve(run);
      else
        for (const id of claims(run).filter((id) => held(run, id))) {
          if (this.locks.has(id) && this.locks.get(id) !== run.id) throw new Error("conflicting held resource");
          this.locks.set(id, run.id);
        }
    }
    this.restored = true;
    for (const run of this.store.list().filter((r) => !ACTIVE_JOB_STATUSES.has(r.status) && claims(r).some((id) => held(r, id)))) {
      void this.resolveStopped(run)
        .then(() => this.release(run))
        .catch((error) => console.error("Child reconciliation failed", error));
    }
    for (const run of this.store.list().filter((candidate) => ACTIVE_JOB_STATUSES.has(candidate.status))) {
      if (run.pluginId && this.plugins?.owner(run.kind) !== run.pluginId && !claims(run).some((id) => held(run, id))) {
        await this.update(
          run,
          {
            status: "interrupted",
            phase: "plugin unavailable",
            finishedAt: new Date().toISOString(),
            lastError: { message: `Plugin '${run.pluginId}' is unavailable` },
          },
          "Run could not recover because its plugin is unavailable",
          "error",
        );
        this.release(run);
        continue;
      }
      if (this.active.has(run.id)) continue;
      await this.update(run, { status: "queued", phase: "recovering" }, "Recovering run after server restart");
      this.launch(run, true);
    }
  }
  private launch(run: JobRun, recovering = false) {
    this.reserve(run);
    const process: ActiveProcess = { children: new Map(), controller: new AbortController(), handles: new Map() };
    this.active.set(run.id, process);
    void this.execute(run, process, recovering).then(
      () => {
        this.active.delete(run.id);
        this.release(run);
      },
      (error: unknown) => {
        this.active.delete(run.id);
        console.error("Job checkpoint unavailable. Retaining claims", run.id, error);
      },
    );
  }
  private async execute(run: JobRun, process: ActiveProcess, recovering: boolean) {
    try {
      await this.update(
        run,
        { status: "starting", phase: recovering ? "recovering" : "starting", startedAt: run.startedAt ?? new Date().toISOString() },
        "Starting run",
      );
      if (recovering && run.stopRequestedAt) await this.resolveStopped(run);
      else if (recovering && run.pluginId) {
        const recovered = await Promise.allSettled(
          claims(run).map(async (id) => {
            const state = run.botStates[id];
            if (!state || !held(run, id)) return;
            if (run.stopRequestedAt && !state.prayerRunId) throw new Error("stopped before receipt was recorded");
            if (state.child?.kind === "actions") {
              await this.executePluginActions(run, process, id, state.child.payload as Exclude<ChildIntent["payload"], string>, {
                idempotencyKey: state.child.key,
              });
            } else if (state.child?.kind === "script") {
              await this.runScript(run, process, id, run.config);
            } else if (state.prayerRunId) {
              const options = { signal: process.controller.signal, followRecovery: true };
              const bot = await this.prayer.bot(id, options);
              const child =
                state.prayerRunKind === "actions" ? await bot.actionRun(state.prayerRunId, options) : await bot.scriptRun(state.prayerRunId, options);
              const result = await child.wait(options);
              if (result.progress?.disposition === "reconcile") throw new Error("legacy child incomplete");
              if (result.status !== "succeeded") {
                await this.setBot(run, id, { status: "failed" });
                throw new Error("legacy child failed");
              }
              await this.setBot(run, id, { status: "succeeded" });
            }
          }),
        );
        const failed = recovered.find((item) => item.status === "rejected");
        if (failed?.status === "rejected") throw failed.reason;
      }
      if (run.stopRequestedAt) {
        await this.update(run, { status: "cancelled", phase: "cancelled", finishedAt: new Date().toISOString() }, "Run stopped");
        return;
      }
      await this.update(run, { status: "running", phase: "executing" }, "Run started");
      if (
        recovering &&
        run.pluginId &&
        claims(run).some(
          (id) => run.botStates[id]?.child?.automatic || run.botStates[id]?.child?.status === "rejected" || run.botStates[id]?.status === "failed",
        )
      )
        throw new Error("Recovered legacy or rejected child requires an explicit continuation");
      const plugin = this.plugins?.job(run.kind);
      if (plugin)
        await plugin.execute({
          prayer: this.prayer,
          run,
          config: run.config,
          signal: process.controller.signal,
          recovering,
          update: (patch, message, level) => this.update(run, patch, message, level),
          setBot: (botId, patch) => this.setBot(run, botId, patch),
          delay: (ms) => delay(ms, process.controller.signal),
          execute: (botId, actions, options) => {
            if (recovering && !options?.idempotencyKey && run.botStates[botId]?.prayerRunId && !run.botStates[botId]?.child)
              return Promise.reject(new Error("legacy child needs a stable continuation key"));
            if (process.children.has(botId)) return Promise.reject(new Error("child still outstanding"));
            const child = this.executePluginActions(run, process, botId, actions, options);
            process.children.set(botId, child);
            const clear = () => process.children.delete(botId);
            void child.then(clear, clear);
            return child;
          },
        });
      else if (JOB_DEFINITIONS.some((definition) => definition.kind === run.kind)) await this.runScripts(run, process, recovering);
      else throw new Error(`plugin for job kind '${run.kind}' is unavailable`);
      await Promise.all(process.children.values());
      await process.stopSettled;
      const cancelled = Boolean(run.stopRequestedAt);
      await this.update(
        run,
        { status: cancelled ? "cancelled" : "succeeded", phase: cancelled ? "cancelled" : "complete", finishedAt: new Date().toISOString() },
        cancelled ? "Run stopped" : "Run completed",
      );
    } catch (error) {
      await Promise.allSettled(process.children.values());
      await process.stopSettled;
      const message = error instanceof Error ? error.message : String(error);
      await this.update(
        run,
        {
          status: run.stopRequestedAt ? "cancelled" : "failed",
          phase: run.stopRequestedAt ? "cancelled" : "failed",
          finishedAt: new Date().toISOString(),
          ...(run.stopRequestedAt ? {} : { lastError: { message } }),
        },
        run.stopRequestedAt ? "Run stopped" : message,
        run.stopRequestedAt ? "info" : "error",
      );
    }
  }
  private async runScripts(run: JobRun, process: ActiveProcess, recovering: boolean) {
    const previousFailure =
      recovering && run.config.botIds.some((id) => run.botStates[id]?.child?.status === "rejected" || run.botStates[id]?.status === "failed");
    const ids = recovering
      ? run.config.botIds.filter((id) => held(run, id) || (!previousFailure && !["succeeded", "confirmed"].includes(run.botStates[id]?.status ?? "")))
      : run.config.botIds;
    const quantity = typeof run.config.quantity === "number" ? run.config.quantity : 0;
    const results = await Promise.allSettled(
      ids.map(async (botId) => {
        const index = run.config.botIds.indexOf(botId);
        const config =
          run.kind === "mine"
            ? { ...run.config, quantity: Math.floor(quantity / run.config.botIds.length) + (index < quantity % run.config.botIds.length ? 1 : 0) }
            : run.config;
        await this.runScript(run, process, botId, config);
      }),
    );
    const failed = results.find((result) => result.status === "rejected");
    if (failed?.status === "rejected") throw failed.reason;
    if (previousFailure) throw new Error("a previous child failed");
  }
  private async runScript(run: JobRun, process: ActiveProcess, botId: string, config: JobRun["config"]) {
    const state = run.botStates[botId]!;
    const signal = process.controller.signal;
    const bot = state.prayerRunId
      ? await this.prayer.bot(botId, { signal, followRecovery: true })
      : await this.prayer.waitForBot(botId, { signal, followRecovery: true });
    const turn = this.turn;
    const child: ChildIntent = state.child ?? {
      kind: "script",
      botId,
      key: `${run.id}:${botId}:script`,
      payload: turn.render(config),
      servingRevision: turn.name,
      pollMs: turn.pollMs ?? 500,
      status: "reserved",
      runId: state.prayerRunId,
      submitted: Boolean(state.prayerRunId),
    };
    if (child.kind !== "script" || typeof child.payload !== "string") throw new Error("wrong child kind");
    if (!state.child) run.servingRevision = turn.name;
    if (!child.runId) {
      signal.throwIfAborted();
      child.submitted = true;
    }
    await this.setBot(run, botId, { child });
    signal.throwIfAborted();
    const handle = child.runId
      ? await bot.scriptRun(child.runId, { signal, followRecovery: true })
      : await bot.reattachScript(child.key, child.payload, { signal, followRecovery: true });
    await this.settle(run, process, child, handle);
    run.summary["completed"] = Number(run.summary["completed"] ?? 0) + 1;
    await this.setBot(run, botId, { status: "succeeded" });
  }
  private async executePluginActions(
    run: JobRun,
    process: ActiveProcess,
    botId: string,
    actions: Parameters<Awaited<ReturnType<Prayer["bot"]>>["startActions"]>[0],
    options?: { idempotencyKey?: string },
  ) {
    const signal = process.controller.signal;
    signal.throwIfAborted();
    const turn = this.turn;
    if (run.stopRequestedAt) throw new Error("stop requested");
    const automatic = options?.idempotencyKey === undefined;
    if (automatic) run.automaticSequence = (run.automaticSequence ?? 0) + 1;
    const key = options?.idempotencyKey ?? `${run.id}:${botId}:legacy:${run.automaticSequence}`;
    if (!key?.trim()) throw new Error("a stable child intent key is required");
    if (!claims(run).includes(botId)) {
      if (this.locks.has(botId)) throw new Error("helper already claimed");
      this.locks.set(botId, run.id);
      (run.helpers ??= []).push(botId);
    }
    const previous = run.botStates[botId]?.child;
    if (previous && held(run, botId) && previous.key !== key) throw new Error("child still outstanding");
    const child: ChildIntent =
      previous?.key === key
        ? previous
        : {
            kind: "actions",
            botId,
            key,
            payload: structuredClone(actions),
            status: "reserved",
            servingRevision: turn.name,
            pollMs: turn.pollMs ?? 500,
            automatic,
            submitted: false,
          };
    run.servingRevision = child.servingRevision ?? run.servingRevision;
    if (child.kind !== "actions" || typeof child.payload === "string" || JSON.stringify(child.payload) !== JSON.stringify(actions))
      throw new Error("conflicting action intent");
    if (child.status === "confirmed" && child.outcome) return structuredClone(child.outcome);
    if (child.status === "rejected") throw new Error("child already rejected");
    await this.setBot(run, botId, { child, prayerRunId: child.runId, prayerRunKind: "actions" });
    const bot = child.runId
      ? await this.prayer.bot(botId, { signal, followRecovery: true })
      : await this.prayer.waitForBot(botId, { signal, followRecovery: true });
    if (child.submitted === false) {
      signal.throwIfAborted();
      child.submitted = true;
      await this.setBot(run, botId, { child });
    }
    signal.throwIfAborted();
    const handle = child.runId
      ? await bot.actionRun(child.runId, { signal, followRecovery: true })
      : await bot.reattachActions(key, child.payload, { signal, followRecovery: true });
    return this.settle(run, process, child, handle);
  }
  private async settle<H extends ActionRun | ScriptRun>(run: JobRun, process: ActiveProcess, child: ChildIntent, handle: H): Promise<H["snapshot"]> {
    const botId = child.botId;
    if (child.runId && child.runId !== handle.id) throw new Error("child identity changed");
    process.handles.set(botId, handle);
    try {
      child.runId = handle.id;
      child.status = "running";
      await this.setBot(run, botId, { status: "running", child, prayerRunId: handle.id, prayerRunKind: child.kind });
      const outcome = await handle.wait({
        signal: process.controller.signal,
        pollMs: child.pollMs ?? 500,
        followRecovery: true,
        onStatus: async (state) => {
          if (state.progress?.disposition === "reconcile" && child.status !== "reconcile") {
            child.status = "reconcile";
            child.progress = state.progress;
            await this.setBot(run, botId, { child, status: child.status });
          }
        },
      });
      child.progress = outcome.progress;
      if (child.kind === "actions" && outcome.status === "succeeded") child.outcome = structuredClone(outcome) as ActionRun["snapshot"];
      child.status = outcome.progress?.disposition === "reconcile" ? "reconcile" : outcome.status === "succeeded" ? "confirmed" : "rejected";
      await this.setBot(run, botId, { child, status: child.status });
      if (child.status !== "confirmed") throw new Error(`Child ${handle.id} ended ${child.status}`);
      return outcome;
    } finally {
      process.handles.delete(botId);
    }
  }
  private async setBot(run: JobRun, botId: string, patch: Partial<JobRun["botStates"][string]>) {
    run.botStates[botId] = { ...run.botStates[botId]!, ...patch, botId, updatedAt: new Date().toISOString() };
    await this.update(run, {});
  }
  private async update(run: JobRun, patch: Partial<JobRun>, message?: string, level: "info" | "warning" | "error" = "info") {
    Object.assign(run, patch);
    run.updatedAt = new Date().toISOString();
    run.revision += 1;
    if (message) run.events.push({ at: run.updatedAt, level, message });
    await this.store.put(run);
    this.publish(run);
  }
  private requireRun(id: string) {
    const run = this.store.get(id);
    if (!run) throw new Error("job run not found");
    return run;
  }
}
function delay(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    if (signal.aborted) return reject(signal.reason);
    const onAbort = () => {
      clearTimeout(timer);
      reject(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    signal.addEventListener("abort", onAbort, { once: true });
  });
}
