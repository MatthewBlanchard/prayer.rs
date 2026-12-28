import { PrayerAbortError, PrayerApiError, PrayerConnectionError, PrayerTimeoutError } from "./errors.js";
import type { ErrorEnvelope } from "./generated/types.js";

export interface RequestOptions { waitForChange?: boolean; followRecovery?: boolean; signal?: AbortSignal; timeoutMs?: number }
export interface TransportOptions { startupTimeoutMs?: number; baseUrl: string; token?: string; fetch?: typeof globalThis.fetch; timeoutMs?: number; signal?: AbortSignal; headers?: Record<string, string> }

export class Transport {
  private readonly fetcher: typeof globalThis.fetch;
  constructor(private readonly options: TransportOptions) { this.fetcher = options.fetch ?? globalThis.fetch.bind(globalThis); }
  async request<T>(path: string, init: RequestInit = {}, options: RequestOptions = {}): Promise<T> {
    const timeoutMs = options.timeoutMs ?? this.options.timeoutMs ?? 30_000;
    const timeout = AbortSignal.timeout(timeoutMs);
    const callerSignal = options.signal ?? this.options.signal;
    const signal = callerSignal ? AbortSignal.any([callerSignal, timeout]) : timeout;
    const headers = new Headers(this.options.headers);
    headers.set("accept", "application/json");
    if (options.waitForChange && timeoutMs > 2500 && path.includes("/action-runs/") && !init.method) {
      headers.set("prefer", "wait=2");
    }
    if (init.body) headers.set("content-type", "application/json");
    if (this.options.token) headers.set("authorization", `Bearer ${this.options.token}`);
    if (init.headers) new Headers(init.headers).forEach((v, k) => headers.set(k, v));
    const base = this.options.baseUrl.endsWith("/") ? this.options.baseUrl : `${this.options.baseUrl}/`;
    let response: Response;
    try { response = await this.fetcher(new URL(path, base), { ...init, headers, signal }); }
    catch (error) {
      if (callerSignal?.aborted) throw new PrayerAbortError(callerSignal.reason ?? error);
      if (timeout.aborted) throw new PrayerTimeoutError(timeoutMs, error);
      throw new PrayerConnectionError(`Prayer API ${init.method ?? "GET"} ${path} failed${error instanceof Error && error.message ? `: ${error.message}` : ""}`, error);
    }
    if (response.status === 204) return undefined as T;
    const body = await response.json().catch(() => undefined) as T | ErrorEnvelope | undefined;
    if (path === "ready" && response.status === 503 && body && typeof body === "object" && "ready" in body) return body as T;
    if (response.ok && body === undefined) throw new PrayerConnectionError("Missing or truncated response");
    if (!response.ok) {
      if (body && typeof body === "object" && "error" in body) throw PrayerApiError.from(response.status, body as ErrorEnvelope);
      throw new PrayerApiError(response.status, "http_error", `Prayer API returned ${response.status}`, response.status >= 500);
    }
    return body as T;
  }
}
