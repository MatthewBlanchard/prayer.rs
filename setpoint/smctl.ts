/**
 * `smctl` — thin HTTP CLI client for Prayer Setpoint.
 *
 * Usage:
 *   SETPOINT_URL=http://127.0.0.1:3100 node --import ./setpoint/ts-loader.ts setpoint/smctl.ts <command>
 *
 * Commands:
 *   health | status | schema
 *   accounts | account <id> | release <id> [reason]
 *   leases [owner] | lease-acquire <owner> <acct1,acct2,...> [ttlSec]
 *   lease-renew <leaseId> [ttlSec] | lease-release <leaseId>
 *   goal <account> <goalType> [jsonOptions] [--lease <leaseId>]
 *   submit <account> <goalType> [jsonOptions] [--lease <leaseId>]
 *   jobs [account] [status] | job <jobId> | wait-job <jobId> [timeoutMs] | cancel-job <jobId>
 *   loops | loop <account>
 *   loop-start <account> <loopType> <jsonOptions> [--lease <leaseId>]
 *   loop-patch <account> <jsonPatch>
 *   loop-stop <account>
 *   batch <goalType> <accountsCsv> [jsonOptions] [--all-or-nothing] [--lease <leaseId>]
 *   plan <jsonItemsArray> [--all-or-nothing] [--lease <leaseId>]
 *   fleet-move <systemId> <accountsCsv> [poiId] [baseId] [--all-or-nothing] [--lease <leaseId>]
 *   handoff <jsonHandoffSpec>
 *   assign <jsonTasksOrSpec> [--dry-run] [--lease-owner <owner>] [--lease-ttl <sec>]
 */

import { SetpointClient } from "./src/client/index.js";
import type { GoalType } from "./src/protocol/goals.js";
import type { LoopType } from "./src/protocol/loops.js";
import type { JobStatus } from "./src/protocol/results.js";

function parseJsonArg(raw: string | undefined, fallback: unknown = {}): unknown {
  if (!raw) return fallback;
  return JSON.parse(raw) as unknown;
}

function printJson(value: unknown): void {
  console.log(JSON.stringify(value, null, 2));
}

function extractFlagValue(args: readonly string[], flag: string): string | undefined {
  const idx = args.indexOf(flag);
  if (idx === -1) return undefined;
  return args[idx + 1];
}

function stripFlags(args: readonly string[], valueFlags: readonly string[]): string[] {
  const out: string[] = [];
  for (let i = 0; i < args.length; i++) {
    const cur = args[i]!;
    if (valueFlags.includes(cur)) {
      i += 1;
      continue;
    }
    if (cur.startsWith("--")) continue;
    out.push(cur);
  }
  return out;
}

function usage(): void {
  console.log(
    [
      "smctl — Prayer Setpoint CLI",
      "",
      "Environment:",
      "  SETPOINT_URL    Base URL (default: http://127.0.0.1:3100)",
      "  SETPOINT_TOKEN  Optional Bearer token",
      "",
      "Commands:",
      "  health | status | schema",
      "  accounts | account <id> | release <id> [reason]",
      "  leases [owner] | lease-acquire <owner> <acct1,acct2,...> [ttlSec]",
      "  lease-renew <leaseId> [ttlSec] | lease-release <leaseId>",
      "  goal <account> <type> [jsonOptions] [--lease <leaseId>]",
      "  submit <account> <type> [jsonOptions] [--lease <leaseId>]",
      "  jobs [account] [status] | job <jobId> | wait-job <jobId> [timeoutMs] | cancel-job <jobId>",
      "  loops | loop <account>",
      "  loop-start <account> <type> <jsonOptions> [--lease <leaseId>]",
      "  loop-patch <account> <jsonPatch>",
      "  loop-stop <account>",
      "  batch <type> <acct1,acct2,...> [jsonOptions] [--all-or-nothing] [--lease <leaseId>]",
      "  plan <jsonItemsArray> [--all-or-nothing] [--lease <leaseId>]",
      "  fleet-move <systemId> <acct1,acct2,...> [poiId] [baseId] [--all-or-nothing] [--lease <leaseId>]",
      "  handoff <jsonHandoffSpec>",
      "  assign <jsonTasksOrSpec> [--dry-run] [--lease-owner <owner>] [--lease-ttl <sec>]",
    ].join("\n"),
  );
}

export async function runSmctl(argv: readonly string[]): Promise<number> {
  const baseUrl = process.env["SETPOINT_URL"] ?? "http://127.0.0.1:3100";
  const token = process.env["SETPOINT_TOKEN"] || undefined;
  const client = new SetpointClient({ baseUrl, ...(token ? { token } : {}) });

  const [cmd, ...rest] = argv;
  if (!cmd || cmd === "-h" || cmd === "--help" || cmd === "help") {
    usage();
    return 0;
  }

  switch (cmd) {
    case "health":
      printJson(await client.health());
      return 0;
    case "status":
      printJson(await client.status());
      return 0;
    case "schema":
      printJson(await client.schema());
      return 0;
    case "accounts":
      printJson(await client.listAccounts());
      return 0;
    case "account":
      if (!rest[0]) throw new Error("Usage: smctl account <id>");
      printJson(await client.getAccount(rest[0]));
      return 0;
    case "release":
      if (!rest[0]) throw new Error("Usage: smctl release <id> [reason]");
      printJson(await client.forceRelease(rest[0], rest.slice(1).join(" ") || undefined));
      return 0;
    case "leases":
      printJson(await client.listLeases(rest[0] ? { owner: rest[0] } : undefined));
      return 0;
    case "lease-acquire": {
      const [owner, accountsCsv, rawTtl] = rest;
      if (!owner || !accountsCsv) {
        throw new Error("Usage: smctl lease-acquire <owner> <acct1,acct2,...> [ttlSec]");
      }
      const accounts = accountsCsv
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      const ttlSec = rawTtl !== undefined ? Number(rawTtl) : undefined;
      printJson(
        await client.acquireLease({
          owner,
          accounts,
          ...(ttlSec !== undefined ? { ttlSec } : {}),
        }),
      );
      return 0;
    }
    case "lease-renew": {
      const [leaseId, rawTtl] = rest;
      if (!leaseId) throw new Error("Usage: smctl lease-renew <leaseId> [ttlSec]");
      const ttlSec = rawTtl !== undefined ? Number(rawTtl) : undefined;
      printJson(await client.renewLease(leaseId, ttlSec));
      return 0;
    }
    case "lease-release":
      if (!rest[0]) throw new Error("Usage: smctl lease-release <leaseId>");
      printJson(await client.releaseLease(rest[0]));
      return 0;
    case "goal": {
      const leaseId = extractFlagValue(rest, "--lease");
      const [account, type, rawOpts] = stripFlags(rest, ["--lease"]);
      if (!account || !type) throw new Error("Usage: smctl goal <account> <type> [jsonOptions]");
      const res = await client.runGoal(
        account,
        type as GoalType,
        parseJsonArg(rawOpts) as never,
        leaseId ? { leaseId } : undefined,
      );
      printJson(res);
      return res.success ? 0 : 1;
    }
    case "submit": {
      const leaseId = extractFlagValue(rest, "--lease");
      const [account, type, rawOpts] = stripFlags(rest, ["--lease"]);
      if (!account || !type) throw new Error("Usage: smctl submit <account> <type> [jsonOptions]");
      printJson(
        await client.submitJob(
          account,
          type as GoalType,
          parseJsonArg(rawOpts) as never,
          leaseId ? { leaseId } : undefined,
        ),
      );
      return 0;
    }
    case "jobs": {
      const [account, status] = rest;
      printJson(
        await client.listJobs({
          ...(account ? { account } : {}),
          ...(status ? { status: status as JobStatus } : {}),
        }),
      );
      return 0;
    }
    case "job":
      if (!rest[0]) throw new Error("Usage: smctl job <jobId>");
      printJson(await client.getJob(rest[0]));
      return 0;
    case "wait-job": {
      const [jobId, rawTimeout] = rest;
      if (!jobId) throw new Error("Usage: smctl wait-job <jobId> [timeoutMs]");
      const timeoutMs = rawTimeout !== undefined ? Number(rawTimeout) : undefined;
      const job = await client.waitForJob(jobId, timeoutMs !== undefined ? { timeoutMs } : {});
      printJson(job);
      return job.status === "completed" ? 0 : 1;
    }
    case "cancel-job":
      if (!rest[0]) throw new Error("Usage: smctl cancel-job <jobId>");
      printJson(await client.cancelJob(rest[0]));
      return 0;
    case "loops":
      printJson(await client.listLoops());
      return 0;
    case "loop":
      if (!rest[0]) throw new Error("Usage: smctl loop <account>");
      printJson(await client.getLoop(rest[0]));
      return 0;
    case "loop-start": {
      const leaseId = extractFlagValue(rest, "--lease");
      const [account, type, rawOpts] = stripFlags(rest, ["--lease"]);
      if (!account || !type) {
        throw new Error("Usage: smctl loop-start <account> <type> <jsonOptions>");
      }
      printJson(
        await client.startLoop(
          account,
          type as LoopType,
          parseJsonArg(rawOpts) as never,
          leaseId ? { leaseId } : undefined,
        ),
      );
      return 0;
    }
    case "loop-patch": {
      const [account, rawPatch] = rest;
      if (!account || !rawPatch) {
        throw new Error("Usage: smctl loop-patch <account> <jsonPatch>");
      }
      printJson(await client.patchLoop(account, parseJsonArg(rawPatch) as Record<string, unknown>));
      return 0;
    }
    case "loop-stop":
      if (!rest[0]) throw new Error("Usage: smctl loop-stop <account>");
      printJson(await client.stopLoop(rest[0]));
      return 0;
    case "batch": {
      const leaseId = extractFlagValue(rest, "--lease");
      const allOrNothing = rest.includes("--all-or-nothing");
      const [type, accountsCsv, rawOpts] = stripFlags(rest, ["--lease"]);
      if (!type || !accountsCsv) {
        throw new Error("Usage: smctl batch <type> <acct1,acct2,...> [jsonOptions]");
      }
      const accounts = accountsCsv
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      const res = await client.batchGoal(accounts, type as GoalType, parseJsonArg(rawOpts) as never, {
        ...(leaseId ? { leaseId } : {}),
        ...(allOrNothing ? { allOrNothing: true } : {}),
      });
      printJson(res);
      return res.success ? 0 : 1;
    }
    case "plan": {
      const leaseId = extractFlagValue(rest, "--lease");
      const allOrNothing = rest.includes("--all-or-nothing");
      const [jsonArg] = stripFlags(rest, ["--lease"]);
      if (!jsonArg) throw new Error("Usage: smctl plan <jsonItemsArray> [--all-or-nothing]");
      const parsed = parseJsonArg(jsonArg);
      const items = Array.isArray(parsed) ? parsed : ((parsed as { items?: unknown[] }).items ?? []);
      const res = await client.fleetPlan({
        items: items as never,
        ...(allOrNothing ? { allOrNothing: true } : {}),
        ...(leaseId ? { leaseId } : {}),
      });
      printJson(res);
      return res.success ? 0 : 1;
    }
    case "fleet-move": {
      const leaseId = extractFlagValue(rest, "--lease");
      const allOrNothing = rest.includes("--all-or-nothing");
      const [systemId, accountsCsv, poiId, baseId] = stripFlags(rest, ["--lease"]);
      if (!systemId || !accountsCsv) {
        throw new Error("Usage: smctl fleet-move <systemId> <acct1,acct2,...> [poiId] [baseId]");
      }
      const accounts = accountsCsv
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      const res = await client.fleetMove({
        accounts,
        systemId,
        ...(poiId ? { poiId } : {}),
        ...(baseId ? { baseId } : {}),
        ...(allOrNothing ? { allOrNothing: true } : {}),
        ...(leaseId ? { leaseId } : {}),
      });
      printJson(res);
      return res.success ? 0 : 1;
    }
    case "handoff": {
      if (!rest[0]) throw new Error("Usage: smctl handoff <jsonHandoffSpec>");
      const res = await client.fleetHandoff(parseJsonArg(rest[0]) as never);
      printJson(res);
      return res.success ? 0 : 1;
    }
    case "assign": {
      const dryRun = rest.includes("--dry-run");
      const leaseOwner = extractFlagValue(rest, "--lease-owner");
      const rawLeaseTtl = extractFlagValue(rest, "--lease-ttl");
      const leaseTtlSec = rawLeaseTtl !== undefined ? Number(rawLeaseTtl) : undefined;
      const [jsonArg] = stripFlags(rest, ["--lease-owner", "--lease-ttl"]);
      if (!jsonArg) throw new Error("Usage: smctl assign <jsonTasksArray> [--dry-run]");
      const parsed = parseJsonArg(jsonArg);
      const tasks = Array.isArray(parsed) ? parsed : ((parsed as { tasks?: unknown[] }).tasks ?? []);
      printJson(
        await client.assignFleet({
          tasks: tasks as never,
          dryRun,
          ...(leaseOwner ? { leaseOwner } : {}),
          ...(leaseTtlSec !== undefined ? { leaseTtlSec } : {}),
        }),
      );
      return 0;
    }
    default:
      throw new Error(`Unknown command '${cmd}'. Run with --help for usage.`);
  }
}

const isDirect =
  process.argv[1] &&
  (process.argv[1].endsWith("/smctl.ts") || process.argv[1].endsWith("\\smctl.ts"));

if (isDirect) {
  runSmctl(process.argv.slice(2))
    .then((code) => {
      process.exit(code);
    })
    .catch((err) => {
      console.error(err instanceof Error ? err.message : String(err));
      process.exit(1);
    });
}
