/**
 * Sequential compound goal runner.
 * Executes a list of child goals in order, updating progress and stopping
 * immediately on failure, abort, or stateless Prayer reconcile requirement.
 */

import type { CompoundGoalResult, StepResult } from "../protocol/results.js";
import type { Goal, GoalContext } from "./goal-context.js";

export async function runSequence(
  name: string,
  goals: readonly Goal[],
  ctx: GoalContext,
): Promise<CompoundGoalResult> {
  const steps: StepResult[] = [];
  let totalTicks = 0;
  let allAlreadySatisfied = true;
  let lastPrayerRunId: string | undefined;
  let lastData: Record<string, unknown> | undefined;

  if (ctx.progress) {
    ctx.progress.completedSteps = [];
    ctx.progress.remainingSteps = goals.map((g) => g.name);
    ctx.progress.currentStep = undefined;
  }

  for (let i = 0; i < goals.length; i++) {
    const goal = goals[i]!;
    if (ctx.isAborted()) {
      return {
        success: false,
        message: `${name} aborted before step '${goal.name}'`,
        alreadySatisfied: false,
        ticksUsed: totalTicks,
        ...(lastPrayerRunId ? { prayerRunId: lastPrayerRunId } : {}),
        ...(lastData ? { data: lastData } : {}),
        steps,
      };
    }

    if (ctx.progress) {
      ctx.progress.currentStep = goal.name;
      ctx.progress.remainingSteps = goals.slice(i + 1).map((g) => g.name);
    }
    ctx.onStep?.(goal.name);

    let result;
    try {
      result = await goal.execute(ctx);
    } catch (err) {
      result = {
        success: false,
        message: err instanceof Error ? err.message : String(err),
        alreadySatisfied: false,
        ticksUsed: 0,
      };
    }

    steps.push({ goalName: goal.name, result });
    totalTicks += result.ticksUsed;
    if (!result.alreadySatisfied) allAlreadySatisfied = false;
    if (result.prayerRunId) lastPrayerRunId = result.prayerRunId;
    if (result.data) lastData = result.data;

    if (!result.success) {
      if (ctx.progress) ctx.progress.currentStep = undefined;
      return {
        success: false,
        message: `${name} failed at step '${goal.name}': ${result.message}`,
        alreadySatisfied: false,
        ticksUsed: totalTicks,
        ...(result.reconcileRequired ? { reconcileRequired: true } : {}),
        ...(lastPrayerRunId ? { prayerRunId: lastPrayerRunId } : {}),
        ...(lastData ? { data: lastData } : {}),
        steps,
      };
    }

    if (ctx.progress) {
      ctx.progress.completedSteps.push(goal.name);
    }
  }

  if (ctx.progress) {
    ctx.progress.currentStep = undefined;
    ctx.progress.remainingSteps = [];
  }

  return {
    success: true,
    message: allAlreadySatisfied
      ? `${name} already satisfied (${goals.length} step(s))`
      : `${name} completed (${goals.length} step(s), ${totalTicks} tick(s))`,
    alreadySatisfied: allAlreadySatisfied,
    ticksUsed: totalTicks,
    ...(lastPrayerRunId ? { prayerRunId: lastPrayerRunId } : {}),
    ...(lastData ? { data: lastData } : {}),
    steps,
  };
}
