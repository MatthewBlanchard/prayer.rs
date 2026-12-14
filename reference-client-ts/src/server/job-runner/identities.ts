import type { Prayer } from "@prayer/sdk";
import type { JobRun } from "./types.js";

type Identity = { botId: string; name?: string | null };
export function identities(fleet: readonly Identity[]) {
  const ids = new Set<string>();
  const names = new Map<string, Set<string>>();
  for (const { botId, name } of fleet) {
    if (!botId || botId.trim() !== botId || ids.has(botId)) throw new Error("duplicate or invalid bot identity");
    ids.add(botId);
    const alias = name?.trim().toLowerCase();
    if (alias) names.set(alias, (names.get(alias) ?? new Set()).add(botId));
  }
  return (selector: string) => {
    const key = selector.trim();
    if (ids.has(key)) return key;
    const matches = names.get(key.toLowerCase());
    if (matches?.size !== 1) throw new Error("unknown or ambiguous bot selector");
    return [...matches][0]!;
  };
}

// Old checkpoints can contain a display name in a squad or helper list.
// Only migrate it when the checkpoint also identifies the stable owner.
export async function restoreIdentities(run: JobRun, fleet: readonly Identity[], prayer: Prayer, signal?: AbortSignal) {
  const current = identities(fleet);
  const evidence = run.identities ?? [];
  if (!run.identities) {
    for (const state of Object.values(run.botStates)) {
      const id = current(state.botId);
      if (id === state.botId) {
        evidence.push({ botId: id, name: state.name });
        continue;
      }
      // A legacy name alone cannot identify a previous owner. Prove the
      // recorded run belongs to the canonical account before rewriting it.
      const original = state.child?.runId ?? state.prayerRunId;
      if (!original) throw new Error("unbound legacy bot identity");
      const options = { signal };
      const bot = await prayer.bot(id, options);
      if (bot.id !== id) throw new Error("reassigned legacy bot identity");
      const handle = (state.child?.kind ?? state.prayerRunKind) === "actions" ? await bot.actionRun(original, options) : await bot.scriptRun(original, options);
      if (handle.id !== original || handle.snapshot.botId !== id) throw new Error("legacy run owner changed");
      evidence.push({ botId: id, name: state.botId });
    }
  }
  const pinned = identities(evidence);
  const resolve = (raw: string) => {
    const id = current(raw);
    if (raw !== id && pinned(raw) !== id) throw new Error("reassigned bot identity");
    if (run.identities && !run.identities.some((b) => b.botId === id)) throw new Error("unbound bot identity");
    return id;
  };
  const states: JobRun["botStates"] = Object.create(null);
  for (const [raw, state] of Object.entries(run.botStates)) {
    const id = resolve(raw);
    if (states[id] || resolve(state.botId) !== id || (state.child && resolve(state.child.botId) !== id)) throw new Error("conflicting child identity");
    states[id] = { ...state, botId: id, ...(state.child ? { child: { ...state.child, botId: id } } : {}) };
  }
  const bots = run.config.botIds.map(resolve);
  if (new Set(bots).size !== bots.length || bots.some((id) => !states[id])) throw new Error("duplicate or missing job identity");
  run.config.botIds = bots;
  run.helpers = [...new Set((run.helpers ?? []).map(resolve))].filter((id) => !bots.includes(id));
  run.botStates = states;
  run.identities ??= fleet.map(({ botId, name }) => ({ botId, name }));
}
