/**
 * Language-agnostic HTTP/JSON + SSE server and Express mount adapter for Prayer Setpoint.
 * Zero external runtime dependencies — uses Node's built-in `node:http`.
 */

import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { AccountNotFoundError } from "../prayer/account-manager.js";
import { GoalValidationError } from "../protocol/goals.js";
import type { JobStatus } from "../protocol/results.js";
import type { SetpointEventType } from "./event-bus.js";
import { AccountBusyError, type AccountListFilter, type SetpointService } from "./service.js";

export interface SetpointHttpOptions {
  /** Optional static bearer token for non-localhost deployments. */
  apiToken?: string;
  /** Optional URL prefix stripped before routing (e.g. "/api/setpoint"). */
  basePath?: string;
}

export interface ExpressLikeApp {
  use(
    path: string,
    handler: (req: IncomingMessage & { body?: unknown }, res: ServerResponse) => void,
  ): unknown;
}

function sendJson(res: ServerResponse, status: number, body: unknown): void {
  const payload = JSON.stringify(body);
  res.statusCode = status;
  res.setHeader("Content-Type", "application/json; charset=utf-8");
  res.setHeader("Content-Length", Buffer.byteLength(payload));
  res.end(payload);
}

async function readJsonBody(
  req: IncomingMessage & { body?: unknown },
): Promise<Record<string, unknown>> {
  if (req.body !== undefined && typeof req.body === "object" && req.body !== null) {
    return req.body as Record<string, unknown>;
  }
  const chunks: Buffer[] = [];
  for await (const chunk of req) {
    chunks.push(typeof chunk === "string" ? Buffer.from(chunk) : (chunk as Buffer));
  }
  const raw = Buffer.concat(chunks).toString("utf8").trim();
  if (!raw) return {};
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new GoalValidationError("Request body must be a JSON object");
    }
    return parsed as Record<string, unknown>;
  } catch (err) {
    if (err instanceof GoalValidationError) throw err;
    throw new GoalValidationError(
      `Invalid JSON body: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
}

function mapError(err: unknown): { status: number; code: string; message: string } {
  if (err instanceof AccountNotFoundError) {
    return { status: 404, code: "account_not_found", message: err.message };
  }
  if (err instanceof AccountBusyError) {
    return { status: 409, code: "account_busy", message: err.message };
  }
  if (err instanceof GoalValidationError) {
    return { status: 400, code: "validation_error", message: err.message };
  }
  if (err instanceof Error && /No running loop/.test(err.message)) {
    return { status: 404, code: "loop_not_found", message: err.message };
  }
  return {
    status: 500,
    code: "internal_error",
    message: err instanceof Error ? err.message : String(err),
  };
}

function decodeSegment(seg: string): string {
  try {
    return decodeURIComponent(seg);
  } catch {
    return seg;
  }
}

function parseBoolParam(raw: string | null): boolean | undefined {
  if (raw === null) return undefined;
  const norm = raw.trim().toLowerCase();
  if (norm === "true" || norm === "1") return true;
  if (norm === "false" || norm === "0") return false;
  return undefined;
}

export function createSetpointRequestHandler(
  service: SetpointService,
  options: SetpointHttpOptions = {},
): (req: IncomingMessage & { body?: unknown }, res: ServerResponse) => Promise<void> {
  const basePath = (options.basePath ?? "").replace(/\/+$/, "");

  return async (req: IncomingMessage & { body?: unknown }, res: ServerResponse): Promise<void> => {
    try {
      if (options.apiToken) {
        const auth = req.headers.authorization ?? "";
        if (auth !== `Bearer ${options.apiToken}`) {
          sendJson(res, 401, { error: "unauthorized", message: "Missing or invalid Bearer token" });
          return;
        }
      }

      const method = (req.method ?? "GET").toUpperCase();
      const parsedUrl = new URL(req.url ?? "/", "http://127.0.0.1");
      let pathname = parsedUrl.pathname;
      if (basePath && pathname.startsWith(basePath)) {
        pathname = pathname.slice(basePath.length) || "/";
      }
      // Normalize both `/api/...` and bare `/...` (when mounted under `/api/setpoint`).
      const path = pathname.startsWith("/api/")
        ? pathname.slice(4)
        : pathname === "/api"
          ? "/"
          : pathname;
      const segments = path.split("/").filter(Boolean);

      // GET /health
      if (method === "GET" && (path === "/health" || pathname === "/health")) {
        sendJson(res, 200, {
          ok: true,
          service: "prayer-setpoint",
          uptimeSec: service.uptimeSec,
          activeJobs: service.listJobs({ status: "running" }).length,
          activeLoops: Object.values(service.listLoops()).filter((l) => l.running).length,
          activeLeases: service.listLeases().length,
        });
        return;
      }

      // GET /api/schema
      if (method === "GET" && path === "/schema") {
        sendJson(res, 200, service.getSchema());
        return;
      }

      // GET /api/status
      if (method === "GET" && path === "/status") {
        sendJson(res, 200, await service.getStatus());
        return;
      }

      // GET /api/events (Server-Sent Events)
      if (method === "GET" && segments.length === 1 && segments[0] === "events") {
        const accountFilter = parsedUrl.searchParams.get("account") ?? undefined;
        const rawTypes = parsedUrl.searchParams.get("types");
        const typesFilter = rawTypes
          ? (rawTypes
              .split(",")
              .map((t) => t.trim())
              .filter(Boolean) as SetpointEventType[])
          : undefined;

        res.statusCode = 200;
        res.setHeader("Content-Type", "text/event-stream; charset=utf-8");
        res.setHeader("Cache-Control", "no-cache");
        res.setHeader("Connection", "keep-alive");
        res.setHeader("X-Accel-Buffering", "no");
        res.flushHeaders?.();
        res.write(": connected\n\n");

        const unsubscribe = service.events.subscribe(
          (event) => {
            if (res.writableEnded) return;
            res.write(`id: ${event.id}\nevent: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`);
          },
          {
            ...(accountFilter ? { account: accountFilter } : {}),
            ...(typesFilter && typesFilter.length > 0 ? { types: typesFilter } : {}),
          },
        );

        const pingTimer = setInterval(() => {
          if (!res.writableEnded) {
            res.write(": ping\n\n");
          }
        }, 15_000);
        pingTimer.unref?.();

        let cleaned = false;
        const cleanup = () => {
          if (cleaned) return;
          cleaned = true;
          clearInterval(pingTimer);
          unsubscribe();
        };
        req.on("close", cleanup);
        res.on("close", cleanup);
        return;
      }

      // /api/accounts
      if (segments[0] === "accounts") {
        if (method === "GET" && segments.length === 1) {
          const idle = parseBoolParam(parsedUrl.searchParams.get("idle"));
          const connected = parseBoolParam(parsedUrl.searchParams.get("connected"));
          const docked = parseBoolParam(parsedUrl.searchParams.get("docked"));
          const systemId = parsedUrl.searchParams.get("system") ?? undefined;
          const leaseOwner = parsedUrl.searchParams.get("leaseOwner") ?? undefined;
          const filter: AccountListFilter = {
            ...(idle !== undefined ? { idle } : {}),
            ...(connected !== undefined ? { connected } : {}),
            ...(docked !== undefined ? { docked } : {}),
            ...(systemId ? { systemId } : {}),
            ...(leaseOwner ? { leaseOwner } : {}),
          };
          sendJson(res, 200, { accounts: await service.listAccounts(filter) });
          return;
        }
        if (method === "GET" && segments.length === 2) {
          const account = decodeSegment(segments[1]!);
          sendJson(res, 200, await service.getAccountDetail(account));
          return;
        }
        if (method === "POST" && segments.length === 3 && segments[2] === "release") {
          const account = decodeSegment(segments[1]!);
          const body = await readJsonBody(req);
          const reason = typeof body["reason"] === "string" ? body["reason"] : undefined;
          sendJson(res, 200, await service.forceRelease(account, reason));
          return;
        }
      }

      // /api/leases
      if (segments[0] === "leases") {
        if (method === "GET" && segments.length === 1) {
          const owner = parsedUrl.searchParams.get("owner") ?? undefined;
          sendJson(res, 200, { leases: service.listLeases(owner ? { owner } : undefined) });
          return;
        }
        if (method === "POST" && segments.length === 1) {
          const body = await readJsonBody(req);
          const accounts = body["accounts"];
          const owner = body["owner"];
          if (!Array.isArray(accounts) || accounts.some((a) => typeof a !== "string")) {
            throw new GoalValidationError("'accounts' must be an array of strings");
          }
          if (typeof owner !== "string" || !owner.trim()) {
            throw new GoalValidationError("'owner' must be a non-empty string");
          }
          const result = await service.acquireLease({
            accounts: accounts as string[],
            owner,
            ...(typeof body["ttlSec"] === "number" ? { ttlSec: body["ttlSec"] } : {}),
            ...(typeof body["allOrNothing"] === "boolean"
              ? { allOrNothing: body["allOrNothing"] }
              : {}),
            ...(body["metadata"] &&
            typeof body["metadata"] === "object" &&
            !Array.isArray(body["metadata"])
              ? { metadata: body["metadata"] as Record<string, unknown> }
              : {}),
          });
          sendJson(res, 201, result);
          return;
        }
        if (segments.length === 2) {
          const leaseId = decodeSegment(segments[1]!);
          if (method === "GET") {
            const lease = service.getLease(leaseId);
            if (!lease) {
              sendJson(res, 404, {
                error: "lease_not_found",
                message: `Lease '${leaseId}' not found or expired`,
              });
              return;
            }
            sendJson(res, 200, { lease });
            return;
          }
          if (method === "DELETE") {
            const lease = service.releaseLease(leaseId);
            if (!lease) {
              sendJson(res, 404, {
                error: "lease_not_found",
                message: `Lease '${leaseId}' not found or expired`,
              });
              return;
            }
            sendJson(res, 200, { released: true, lease });
            return;
          }
        }
        if (method === "POST" && segments.length === 3 && segments[2] === "renew") {
          const leaseId = decodeSegment(segments[1]!);
          const body = await readJsonBody(req);
          const ttlSec = typeof body["ttlSec"] === "number" ? body["ttlSec"] : undefined;
          const lease = service.renewLease(leaseId, ttlSec);
          if (!lease) {
            sendJson(res, 404, {
              error: "lease_not_found",
              message: `Lease '${leaseId}' not found or expired`,
            });
            return;
          }
          sendJson(res, 200, { lease });
          return;
        }
      }

      // POST /api/goals (synchronous goal execution)
      if (method === "POST" && segments.length === 1 && segments[0] === "goals") {
        const body = await readJsonBody(req);
        const account = body["account"];
        const type = body["type"];
        if (typeof account !== "string" || !account.trim()) {
          throw new GoalValidationError("'account' must be a non-empty string");
        }
        if (typeof type !== "string" || !type.trim()) {
          throw new GoalValidationError("'type' must be a non-empty string");
        }
        const ac = new AbortController();
        const onClose = () => {
          if (!res.writableEnded) ac.abort();
        };
        res.on("close", onClose);
        try {
          const result = await service.runGoal({
            account,
            type: type as never,
            options: (body["options"] ?? {}) as never,
            ...(body["routes"] !== undefined ? { routes: body["routes"] as never } : {}),
            ...(typeof body["leaseId"] === "string" ? { leaseId: body["leaseId"] } : {}),
            signal: ac.signal,
          });
          if (!res.writableEnded) {
            sendJson(res, 200, result);
          }
        } finally {
          res.off("close", onClose);
        }
        return;
      }

      // /api/jobs
      if (segments[0] === "jobs") {
        if (method === "POST" && segments.length === 1) {
          const body = await readJsonBody(req);
          const account = body["account"];
          const type = body["type"];
          if (typeof account !== "string" || !account.trim()) {
            throw new GoalValidationError("'account' must be a non-empty string");
          }
          if (typeof type !== "string" || !type.trim()) {
            throw new GoalValidationError("'type' must be a non-empty string");
          }
          const job = await service.submitJob({
            account,
            type,
            options: body["options"] ?? {},
            ...(body["routes"] !== undefined ? { routes: body["routes"] as never } : {}),
            ...(typeof body["leaseId"] === "string" ? { leaseId: body["leaseId"] } : {}),
          });
          sendJson(res, 202, job);
          return;
        }
        if (method === "GET" && segments.length === 1) {
          const accountId = parsedUrl.searchParams.get("account") ?? undefined;
          const status = (parsedUrl.searchParams.get("status") as JobStatus | null) ?? undefined;
          sendJson(res, 200, { jobs: service.listJobs({ accountId, status }) });
          return;
        }
        if (method === "GET" && segments.length === 2) {
          const job = service.getJob(decodeSegment(segments[1]!));
          if (!job) {
            sendJson(res, 404, {
              error: "job_not_found",
              message: `Job '${segments[1]}' not found`,
            });
            return;
          }
          sendJson(res, 200, job);
          return;
        }
        if (method === "GET" && segments.length === 3 && segments[2] === "wait") {
          const jobId = decodeSegment(segments[1]!);
          const rawTimeout = parsedUrl.searchParams.get("timeoutMs");
          let timeoutMs = 30_000;
          if (rawTimeout !== null) {
            const parsed = Number(rawTimeout);
            if (!Number.isFinite(parsed) || parsed <= 0) {
              throw new GoalValidationError("'timeoutMs' must be a positive number");
            }
            timeoutMs = Math.min(parsed, 120_000);
          }
          const ac = new AbortController();
          const onClose = () => {
            if (!res.writableEnded) ac.abort();
          };
          res.on("close", onClose);
          try {
            const waited = await service.waitForJob(jobId, timeoutMs, ac.signal);
            if (!waited) {
              sendJson(res, 404, {
                error: "job_not_found",
                message: `Job '${jobId}' not found`,
              });
              return;
            }
            if (!res.writableEnded) {
              sendJson(res, 200, waited);
            }
          } finally {
            res.off("close", onClose);
          }
          return;
        }
        if (method === "DELETE" && segments.length === 2) {
          const cancelled = await service.cancelJob(decodeSegment(segments[1]!));
          if (!cancelled) {
            sendJson(res, 404, {
              error: "job_not_found",
              message: `Running job '${segments[1]}' not found`,
            });
            return;
          }
          sendJson(res, 200, { cancelled: true, jobId: decodeSegment(segments[1]!) });
          return;
        }
      }

      // /api/loops
      if (segments[0] === "loops") {
        if (method === "GET" && segments.length === 1) {
          sendJson(res, 200, { loops: service.listLoops() });
          return;
        }
        if (method === "POST" && segments.length === 1) {
          const body = await readJsonBody(req);
          const account = body["account"];
          const type = body["type"];
          if (typeof account !== "string" || !account.trim()) {
            throw new GoalValidationError("'account' must be a non-empty string");
          }
          if (typeof type !== "string" || !type.trim()) {
            throw new GoalValidationError("'type' must be a non-empty string");
          }
          const status = await service.startLoop({
            account,
            type: type as never,
            options: (body["options"] ?? {}) as never,
            ...(typeof body["leaseId"] === "string" ? { leaseId: body["leaseId"] } : {}),
          });
          sendJson(res, 201, status);
          return;
        }
        if (segments.length === 2) {
          const account = decodeSegment(segments[1]!);
          if (method === "GET") {
            const status = await service.getLoop(account);
            if (!status) {
              sendJson(res, 404, { error: "loop_not_found", message: `No loop for '${account}'` });
              return;
            }
            sendJson(res, 200, status);
            return;
          }
          if (method === "PATCH") {
            const body = await readJsonBody(req);
            const patchObj = body["options"] ?? body;
            sendJson(res, 200, await service.patchLoop(account, patchObj));
            return;
          }
          if (method === "DELETE") {
            const status = await service.stopLoop(account);
            if (!status) {
              sendJson(res, 404, { error: "loop_not_found", message: `No loop for '${account}'` });
              return;
            }
            sendJson(res, 200, { stopped: true, status });
            return;
          }
        }
      }

      // /api/fleet/*
      if (segments[0] === "fleet" && method === "POST") {
        const body = await readJsonBody(req);
        if (segments[1] === "batch-goal") {
          const accounts = body["accounts"];
          const type = body["type"];
          if (!Array.isArray(accounts) || accounts.some((a) => typeof a !== "string")) {
            throw new GoalValidationError("'accounts' must be an array of strings");
          }
          if (typeof type !== "string" || !type.trim()) {
            throw new GoalValidationError("'type' must be a non-empty string");
          }
          const result = await service.batchGoal({
            accounts: accounts as string[],
            type: type as never,
            options: (body["options"] ?? {}) as never,
            ...(typeof body["leaseId"] === "string" ? { leaseId: body["leaseId"] } : {}),
            ...(typeof body["allOrNothing"] === "boolean"
              ? { allOrNothing: body["allOrNothing"] }
              : {}),
          });
          sendJson(res, 200, result);
          return;
        }
        if (segments[1] === "plan") {
          const items = body["items"];
          if (!Array.isArray(items)) {
            throw new GoalValidationError("'items' must be an array");
          }
          const result = await service.fleetPlan({
            items: items as never,
            ...(typeof body["allOrNothing"] === "boolean"
              ? { allOrNothing: body["allOrNothing"] }
              : {}),
            ...(typeof body["leaseId"] === "string" ? { leaseId: body["leaseId"] } : {}),
          });
          sendJson(res, 200, result);
          return;
        }
        if (segments[1] === "move") {
          const accounts = body["accounts"];
          const systemId = body["systemId"];
          if (!Array.isArray(accounts) || accounts.some((a) => typeof a !== "string")) {
            throw new GoalValidationError("'accounts' must be an array of strings");
          }
          if (typeof systemId !== "string" || !systemId.trim()) {
            throw new GoalValidationError("'systemId' must be a non-empty string");
          }
          const result = await service.fleetMove({
            accounts: accounts as string[],
            systemId,
            ...(typeof body["poiId"] === "string" ? { poiId: body["poiId"] } : {}),
            ...(typeof body["baseId"] === "string" ? { baseId: body["baseId"] } : {}),
            ...(typeof body["refuel"] === "boolean" ? { refuel: body["refuel"] } : {}),
            ...(typeof body["repair"] === "boolean" ? { repair: body["repair"] } : {}),
            ...(typeof body["safe"] === "boolean" ? { safe: body["safe"] } : {}),
            ...(typeof body["allOrNothing"] === "boolean"
              ? { allOrNothing: body["allOrNothing"] }
              : {}),
            ...(typeof body["leaseId"] === "string" ? { leaseId: body["leaseId"] } : {}),
          });
          sendJson(res, 200, result);
          return;
        }
        if (segments[1] === "handoff") {
          const result = await service.fleetHandoff(body as never);
          sendJson(res, 200, result);
          return;
        }
        if (segments[1] === "assign") {
          const tasks = body["tasks"];
          if (!Array.isArray(tasks)) {
            throw new GoalValidationError("'tasks' must be an array");
          }
          const result = await service.assignFleet({
            tasks: tasks as never,
            ...(Array.isArray(body["accounts"]) ? { accounts: body["accounts"] as string[] } : {}),
            ...(typeof body["safe"] === "boolean" ? { safe: body["safe"] } : {}),
            ...(typeof body["dryRun"] === "boolean" ? { dryRun: body["dryRun"] } : {}),
            ...(typeof body["leaseId"] === "string" ? { leaseId: body["leaseId"] } : {}),
            ...(typeof body["leaseOwner"] === "string" ? { leaseOwner: body["leaseOwner"] } : {}),
            ...(typeof body["leaseTtlSec"] === "number"
              ? { leaseTtlSec: body["leaseTtlSec"] }
              : {}),
          });
          sendJson(res, 200, result);
          return;
        }
      }

      sendJson(res, 404, { error: "not_found", message: `No route for ${method} ${pathname}` });
    } catch (err) {
      const mapped = mapError(err);
      if (!res.writableEnded) {
        sendJson(res, mapped.status, { error: mapped.code, message: mapped.message });
      }
    }
  };
}

/** Create a standalone Node HTTP server exposing the Setpoint REST + SSE API. */
export function createSetpointHttpServer(
  service: SetpointService,
  options: SetpointHttpOptions = {},
): Server {
  const handler = createSetpointRequestHandler(service, options);
  return createServer((req, res) => {
    void handler(req, res);
  });
}

/** Mount Setpoint HTTP routes onto an Express-compatible app (e.g. an application at `/api/setpoint`). */
export function mountSetpointExpressRoutes(
  app: ExpressLikeApp,
  service: SetpointService,
  mountPath = "/api/setpoint",
  options: Omit<SetpointHttpOptions, "basePath"> = {},
): void {
  const handler = createSetpointRequestHandler(service, options);
  app.use(mountPath, (req, res) => {
    void handler(req, res);
  });
}
