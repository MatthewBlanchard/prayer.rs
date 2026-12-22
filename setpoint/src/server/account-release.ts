/**
 * Explicit account force-release helper.
 * Cancels any active synchronous goal, async job, loop, or lease owned by
 * Setpoint for a bot and sends `halt` to stateless Prayer so the bot lane
 * clears cleanly.
 */

import type { PrayerActionExecutor } from "../prayer/executor.js";
import type { JobManager } from "./job-manager.js";
import type { LeaseManager } from "./lease-manager.js";
import type { LoopManager } from "./loop-manager.js";

export interface ForceReleaseResult {
  botId: string;
  releasedSyncGoal: boolean;
  cancelledJob: boolean;
  stoppedLoop: boolean;
  releasedLease: boolean;
  haltedPrayer: boolean;
}

export async function forceReleaseAccount(params: {
  botId: string;
  syncControllers: Map<string, AbortController>;
  jobs: JobManager;
  loops: LoopManager;
  leases: LeaseManager;
  executor: PrayerActionExecutor;
  reason?: string;
}): Promise<ForceReleaseResult> {
  const { botId, syncControllers, jobs, loops, leases, executor } = params;
  const reason = params.reason ?? "force-released via Setpoint";

  let releasedSyncGoal = false;
  const syncCtrl = syncControllers.get(botId);
  if (syncCtrl) {
    syncCtrl.abort();
    releasedSyncGoal = true;
  }

  const cancelledJob = jobs.cancelForBot(botId);
  const stoppedLoop = Boolean(await loops.stop(botId));
  const releasedLease = leases.revokeBot(botId);

  let haltedPrayer = false;
  try {
    await executor.haltBot(botId, reason);
    haltedPrayer = true;
  } catch {
    haltedPrayer = false;
  }

  return {
    botId,
    releasedSyncGoal,
    cancelledJob,
    stoppedLoop,
    releasedLease,
    haltedPrayer,
  };
}
