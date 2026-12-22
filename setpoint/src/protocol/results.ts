/**
 * Core Setpoint protocol result, reconcile, loop, and job types.
 * Ported from cahaseler/setpoint for stateless Prayer (@prayer/sdk).
 */

/** Outcome of executing a single declarative goal. */
export interface GoalResult {
  /** Whether the desired state was achieved. */
  success: boolean;
  /** Human-readable description of what happened. */
  message: string;
  /** Whether the goal was already satisfied before execution (0 ticks). */
  alreadySatisfied: boolean;
  /** Number of mutation actions / ticks consumed. */
  ticksUsed: number;
  /**
   * True when stateless Prayer reported an uncertain write outcome
   * (`disposition: "reconcile"` or `run_not_found` across a restart).
   * Callers must re-read live state before deciding whether to act again.
   */
  reconcileRequired?: boolean;
  /** Underlying Prayer action run ID when an action batch was dispatched. */
  prayerRunId?: string;
  /** Structured goal output metadata (e.g., Prayer progress, carrierPayout, nativeJobId). */
  data?: Record<string, unknown>;
}

/** Result of a single step within a compound goal. */
export interface StepResult {
  goalName: string;
  result: GoalResult;
}

/** Extended result for compound goals that execute multiple steps. */
export interface CompoundGoalResult extends GoalResult {
  steps: StepResult[];
}

/** Result of a single loop iteration. */
export interface IterationResult {
  iteration: number;
  result: GoalResult;
}

/** Extended result for loops that run multiple iterations. */
export interface LoopResult extends GoalResult {
  iterations: IterationResult[];
  iterationCount: number;
}

/** Mutable progress handle updated as a compound sequence advances. */
export interface ProgressRef {
  currentStep?: string;
  completedSteps: string[];
  remainingSteps: string[];
}

/**
 * What a reconciling goal did to one subject it was asked to bring into line.
 * `"none"` covers both "already correct" and "deliberately skipped" —
 * distinguished by `ok` plus `message`.
 */
export type ReconcileAction = "none" | "created" | "updated" | "removed";

interface ReconcileSubjectBase {
  id: string;
  kind: string;
  action: ReconcileAction;
  desired?: Record<string, unknown>;
  after?: Record<string, unknown>;
}

export interface ReconcileSubjectOk extends ReconcileSubjectBase {
  ok: true;
  message?: string;
  before?: Record<string, unknown>;
}

export interface ReconcileSubjectFailed extends ReconcileSubjectBase {
  ok: false;
  message: string;
  before: Record<string, unknown>;
}

export type ReconcileSubject = ReconcileSubjectOk | ReconcileSubjectFailed;

export interface ReconcileResult extends GoalResult {
  subjects: ReconcileSubject[];
  summary: { total: number; changed: number; unchanged: number; failed: number };
  context?: Record<string, unknown>;
}

export interface FleetOperationResult extends GoalResult {
  accounts: Record<string, GoalResult | ReconcileResult>;
  summary: { total: number; succeeded: number; failed: number };
}

export interface LoopStatus {
  type: string;
  startedAt: string;
  running: boolean;
  lastStep?: string;
  lastStepAt?: string;
  consecutiveFailures?: number;
  lastFailure?: string;
  lastFailureAt?: string;
  result?: LoopResult;
  options?: Record<string, unknown>;
}

export type JobStatus = "pending" | "running" | "completed" | "failed";
export type JobOutcome = "succeeded" | "failed" | "aborted";

export interface JobRecord {
  jobId: string;
  accountId: string;
  goalType?: string;
  goalOptions?: unknown;
  submittedAt: string;
  status: JobStatus;
  outcome?: JobOutcome;
  completedAt?: string;
  result?: GoalResult | FleetOperationResult;
  error?: string;
}

export function alreadySatisfied(message: string): GoalResult {
  return { success: true, message, alreadySatisfied: true, ticksUsed: 0 };
}

export function succeeded(
  message: string,
  ticksUsed: number,
  extra?: { prayerRunId?: string; data?: Record<string, unknown> },
): GoalResult {
  return {
    success: true,
    message,
    alreadySatisfied: false,
    ticksUsed,
    ...(extra?.prayerRunId ? { prayerRunId: extra.prayerRunId } : {}),
    ...(extra?.data ? { data: extra.data } : {}),
  };
}

export function failed(
  message: string,
  ticksUsed = 0,
  extra?: { reconcileRequired?: boolean; prayerRunId?: string; data?: Record<string, unknown> },
): GoalResult {
  return {
    success: false,
    message,
    alreadySatisfied: false,
    ticksUsed,
    ...(extra?.reconcileRequired ? { reconcileRequired: true } : {}),
    ...(extra?.prayerRunId ? { prayerRunId: extra.prayerRunId } : {}),
    ...(extra?.data ? { data: extra.data } : {}),
  };
}

export function reconciled(
  subjects: ReconcileSubject[],
  ticksUsed: number,
  options?: { context?: Record<string, unknown>; message?: string },
): ReconcileResult {
  const total = subjects.length;
  const failedCount = subjects.filter((s) => !s.ok).length;
  const changed = subjects.filter((s) => s.ok && s.action !== "none").length;
  const unchanged = subjects.filter((s) => s.ok && s.action === "none").length;
  const success = failedCount === 0;
  const allNone = subjects.every((s) => s.action === "none");
  const summary = { total, changed, unchanged, failed: failedCount };

  const defaultMessage = success
    ? allNone
      ? `Already reconciled (${total} subject(s) unchanged)`
      : `Reconciled ${total} subject(s): ${changed} changed, ${unchanged} unchanged`
    : `Reconcile incomplete: ${failedCount}/${total} failed (${changed} changed, ${unchanged} unchanged)`;

  return {
    success,
    message: options?.message ?? defaultMessage,
    alreadySatisfied: success && allNone && ticksUsed === 0,
    ticksUsed,
    subjects,
    summary,
    ...(options?.context !== undefined ? { context: options.context } : {}),
  };
}

export function fleetOperation(
  accounts: Record<string, GoalResult | ReconcileResult>,
  ticksUsed?: number,
  message?: string,
): FleetOperationResult {
  const entries = Object.values(accounts);
  const total = entries.length;
  const succeededCount = entries.filter((r) => r.success).length;
  const failedCount = total - succeededCount;
  const totalTicks = ticksUsed ?? entries.reduce((sum, r) => sum + r.ticksUsed, 0);
  const allSatisfied = total > 0 && entries.every((r) => r.alreadySatisfied);

  return {
    success: failedCount === 0,
    message:
      message ??
      (failedCount === 0
        ? `Fleet operation succeeded across ${succeededCount}/${total} account(s)`
        : `Fleet operation completed with failures: ${succeededCount}/${total} succeeded, ${failedCount} failed`),
    alreadySatisfied: failedCount === 0 && allSatisfied,
    ticksUsed: totalTicks,
    accounts,
    summary: { total, succeeded: succeededCount, failed: failedCount },
  };
}
