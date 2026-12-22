/**
 * Continuous declarative loop runner with live option patching, failure bounds,
 * abort support, and stateless Prayer reconcile awareness.
 */

import type { BaseLoopOptions } from "../protocol/loops.js";
import type { IterationResult, LoopResult } from "../protocol/results.js";
import type { Goal, GoalContext } from "./goal-context.js";
import { runSequence } from "./sequence.js";

export interface LoopCallbacks {
  onStep?: (stepName: string) => void;
  onIterationComplete?: (iteration: IterationResult) => void;
  onFailure?: (consecutiveFailures: number, message: string) => void;
}

export interface RunLoopParams<TOptions extends BaseLoopOptions> {
  name: string;
  getOptions: () => TOptions;
  makeIterationGoals: (iteration: number, options: TOptions) => Goal[] | Promise<Goal[]>;
  ctx: GoalContext;
  callbacks?: LoopCallbacks;
}

function abortableSleep(ms: number, signal?: AbortSignal): Promise<void> {
  if (ms <= 0 || signal?.aborted) return Promise.resolve();
  return new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, ms);
    signal?.addEventListener(
      "abort",
      () => {
        clearTimeout(timer);
        resolve();
      },
      { once: true },
    );
  });
}

export async function runLoop<TOptions extends BaseLoopOptions>(
  params: RunLoopParams<TOptions>,
): Promise<LoopResult> {
  const { name, getOptions, makeIterationGoals, ctx, callbacks } = params;
  const iterations: IterationResult[] = [];
  let totalTicks = 0;
  let consecutiveFailures = 0;
  let iteration = 0;

  while (!ctx.isAborted()) {
    const options = getOptions();
    const maxIterations = options.maxIterations;
    const maxConsecutiveFailures = options.maxConsecutiveFailures ?? 5;
    const retryDelayMs = options.retryDelayMs ?? 1_500;

    if (maxIterations !== undefined && iteration >= maxIterations) {
      return {
        success: true,
        message: `${name} completed ${iteration} iteration(s)`,
        alreadySatisfied: iteration === 0,
        ticksUsed: totalTicks,
        iterations,
        iterationCount: iteration,
      };
    }

    iteration += 1;
    let goals: Goal[];
    try {
      goals = await makeIterationGoals(iteration, options);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      consecutiveFailures += 1;
      callbacks?.onFailure?.(consecutiveFailures, msg);
      iterations.push({
        iteration,
        result: { success: false, message: msg, alreadySatisfied: false, ticksUsed: 0 },
      });
      if (consecutiveFailures >= maxConsecutiveFailures) {
        return {
          success: false,
          message: `${name} stopped after ${consecutiveFailures} consecutive failure(s): ${msg}`,
          alreadySatisfied: false,
          ticksUsed: totalTicks,
          iterations,
          iterationCount: iteration,
        };
      }
      await abortableSleep(retryDelayMs, ctx.signal);
      continue;
    }

    const iterCtx: GoalContext = {
      ...ctx,
      ...(options.routes ? { routes: options.routes } : {}),
      onStep: (stepName) => {
        ctx.onStep?.(stepName);
        callbacks?.onStep?.(stepName);
      },
    };

    const result = await runSequence(`${name}#${iteration}`, goals, iterCtx);
    totalTicks += result.ticksUsed;

    const iterRecord: IterationResult = { iteration, result };
    iterations.push(iterRecord);
    callbacks?.onIterationComplete?.(iterRecord);

    if (ctx.isAborted()) {
      return {
        success: false,
        message: `${name} aborted during iteration ${iteration}`,
        alreadySatisfied: false,
        ticksUsed: totalTicks,
        iterations,
        iterationCount: iteration,
      };
    }

    if (result.success) {
      consecutiveFailures = 0;
      if (result.ticksUsed === 0 && maxIterations === undefined) {
        // Avoid hot-spinning when an iteration was a 0-tick no-op.
        await abortableSleep(Math.max(retryDelayMs, 250), ctx.signal);
      }
    } else {
      consecutiveFailures += 1;
      callbacks?.onFailure?.(consecutiveFailures, result.message);
      if (consecutiveFailures >= maxConsecutiveFailures) {
        return {
          success: false,
          message: `${name} stopped after ${consecutiveFailures} consecutive failure(s): ${result.message}`,
          alreadySatisfied: false,
          ticksUsed: totalTicks,
          ...(result.reconcileRequired ? { reconcileRequired: true } : {}),
          iterations,
          iterationCount: iteration,
        };
      }
      // On reconcileRequired or failure, sleep before next iteration so live state settles.
      await abortableSleep(retryDelayMs, ctx.signal);
    }
  }

  return {
    success: false,
    message: `${name} aborted after ${iteration} iteration(s)`,
    alreadySatisfied: false,
    ticksUsed: totalTicks,
    iterations,
    iterationCount: iteration,
  };
}
