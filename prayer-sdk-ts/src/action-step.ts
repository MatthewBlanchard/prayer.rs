import type { ActionInput, Prayer } from "./client.js";
import type { ActionRunResponse } from "./generated/types.js";
import { readActionRun } from "./jobs.js";

/** One action, supplied directly or in a singleton array. Persist this intent before dispatch. Reuse the same payload throughout recovery. */
export type ActionStep = {
  botId: string;
  key: string;
  actions: ActionInput;
  runId?: string;
  deadline: number;
};

export type ActionStepObservation =
  | { state: "waiting" | "escalated"; runId?: string }
  | { state: "conflict" }
  | { state: "confirmed" | "refused"; receipt: ActionRunResponse };

/** One read-only observation. Callers retain custody through waiting, escalation and conflict. */
export async function resolveActionStep(
  prayer: Pick<Prayer, "lookupRun" | "advanced">,
  step: ActionStep,
  options: { signal: AbortSignal; validate: () => void; now?: () => number },
): Promise<ActionStepObservation> {
  const { signal, validate } = options;
  const { botId, key, runId, deadline } = step;
  if (!botId.trim() || !key.trim() || !Number.isSafeInteger(deadline))
    throw Error("Invalid action checkpoint");
  const actions = structuredClone(step.actions);
  const check = () => { signal.throwIfAborted(); validate(); };
  const waiting = (id?: string): ActionStepObservation => ({
    state: (options.now ?? Date.now)() >= deadline ? "escalated" : "waiting",
    ...(id === undefined ? {} : { runId: id }),
  });
  check();
  if (Array.isArray(actions) && actions.length !== 1) return {state:"conflict"};
  const id = await prayer.lookupRun(botId, "actions", key, actions, {signal});
  check();
  if (!id) return waiting(runId);
  if (runId !== undefined && runId !== id) return {state:"conflict"};
  const receipt = await readActionRun(prayer.advanced.api, botId, id, signal);
  check();
  const proof = receipt.progress;
  if ((proof?.actionIndex != null && proof.actionIndex !== 0) ||
      (receipt.status === "failed" && receipt.outcome.status === "failed" && receipt.outcome.action_index !== 0))
    return {state:"conflict"};
  if (proof?.actionIndex !== 0) return waiting(id);
  if (receipt.status === "succeeded" && receipt.outcome.status === "succeeded" &&
      proof?.disposition === "complete" && proof.reason === "confirmed" &&
      proof.nativeSuccess === true && proof.interrupt === false)
    return {state:"confirmed", receipt};
  if (receipt.status === "failed" && receipt.outcome.status === "failed" &&
      proof?.disposition === "stop" && proof.reason === "refused" &&
      proof.nativeSuccess === false && proof.interrupt === false)
    return {state:"refused", receipt};
  return waiting(id);
}
