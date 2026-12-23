import { SignalCodes } from "../signalCodes.generated";
import { createSuccessSampler } from "./httpSuccessSampling";
import { recordUiEvent, type UiTelemetryFields } from "../uiTelemetry";

/** Route classes never contain a user id, path, query, host or error body. */
export type RouteClass =
  | "auth"
  | "session"
  | "queue"
  | "document"
  | "review"
  | "setup"
  | "automation"
  | "admin"
  | "provider"
  | "settings"
  | "usage"
  | "extension"
  | "attachment"
  | "version"
  | "asset"
  | "other";
export interface ApiFetchOptions extends RequestInit {
  routeClass?: RouteClass;
  attempt?: number;
  expectedStatuses?: readonly number[];
}
type FailureKind = "timeout" | "offline" | "abort" | "http" | "parse";
type HttpEvidence = {
  routeClass: RouteClass;
  attempt: number;
  started: number;
  exempt: boolean;
  signal?: AbortSignal | null;
  settled: boolean;
  visibility?: ReturnType<typeof trackVisibility>;
  online: () => boolean;
  report: (fields: UiTelemetryFields, expected: boolean, completed: boolean) => void;
  clock: () => number;
};
type Page = {
  document: EventTarget & { visibilityState: DocumentVisibilityState };
  window: EventTarget;
};

// Keep observing through body decoding, including a hide followed by a resume
// before the response settles. Durations still represent total elapsed time.
function trackVisibility({ document, window }: Page, signal?: AbortSignal | null) {
  const start = document.visibilityState === "hidden" ? "hidden" : "visible";
  let hidden = false;
  let stopped = signal?.aborted === true;
  const hide = () => {
    hidden = true;
    stop();
  };
  const change = () => {
    if (document.visibilityState === "hidden") hide();
  };
  const stop = () => {
    if (stopped) return;
    stopped = true;
    document.removeEventListener("visibilitychange", change);
    window.removeEventListener("pagehide", hide);
    signal?.removeEventListener("abort", stop);
  };
  if (!stopped) {
    document.addEventListener("visibilitychange", change);
    window.addEventListener("pagehide", hide);
    signal?.addEventListener("abort", stop, { once: true });
  }
  return () => {
    stop();
    return { visibility_start: start, hidden_during_request: hidden };
  };
}

interface Dependencies {
  page?: Page;
  request?: typeof fetch;
  clock?: () => number;
  online?: () => boolean;
  report?: HttpEvidence["report"];
}
const evidence = new WeakMap<Response, HttpEvidence>();
const routes: Record<string, RouteClass> = {
  auth: "auth",
  sessions: "session",
  sync: "session",
  history: "session",
  drafts: "document",
  documents: "document",
  "doc-translation": "document",
  queue: "queue",
  code: "review",
  artifacts: "attachment",
  machines: "setup",
  workspaces: "setup",
  upgrades: "setup",
  automations: "automation",
  workflows: "automation",
  admin: "admin",
  plugins: "provider",
  providers: "provider",
  "provider-accounts": "provider",
  preferences: "settings",
  "project-policies": "settings",
  usage: "usage",
  extensions: "extension",
  notifications: "settings",
  telemetry: "settings",
};
function requestPath(input: RequestInfo | URL): string {
  const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
  // Only the known route namespace is used, never the actual request path.
  if (url.startsWith("/")) return url.split(/[?#]/, 1)[0] ?? "";
  if (URL.canParse(url)) return new URL(url).pathname;
  return "";
}
function classify(path: string): RouteClass {
  if (path === "/version" || path === "/sw.js" || path === "/") return "version";
  if (path.startsWith("/assets/")) return "asset";
  if (/^\/api\/sessions\/[^/]+\/(?:queue|delivery-policy|delivery-hold)(?:\/|$)/.test(path))
    return "queue";
  if (/^\/api\/sessions\/[^/]+\/(?:calls|review-fetch|specs)(?:\/|$)/.test(path)) return "review";
  if (/^\/api\/sessions\/[^/]+\/(?:workflows|automations)(?:\/|$)/.test(path)) return "automation";
  const prefix = /^\/api\/([a-z-]+)(?:\/|$)/.exec(path)?.[1];
  return prefix && Object.hasOwn(routes, prefix) ? routes[prefix]! : "other";
}
function telemetryEndpoint(path: string): boolean {
  return (
    path === "/api/telemetry/ui-logs" ||
    /^\/api\/telemetry\/v1\/(?:logs|metrics|traces)$/.test(path) ||
    path === "/api/observability/batches"
  );
}
const sampleSuccess = createSuccessSampler();
function reportHttp(fields: UiTelemetryFields, expected: boolean, completed: boolean): void {
  const code = completed ? SignalCodes.NetworkHttpCompleted : SignalCodes.NetworkHttpFailed;
  const recorded = completed ? sampleSuccess(fields) : fields;
  if (!recorded) return;
  recordUiEvent("network", completed || expected ? "info" : "warn", code, code, recorded);
}
function emit(
  meta: HttpEvidence,
  status: number,
  kind: FailureKind | "completed",
  expected = false,
): void {
  if (meta.settled) return;
  meta.settled = true;
  if (meta.exempt) return;
  meta.report(
    {
      route_class: meta.routeClass,
      status,
      kind,
      duration_ms: Math.max(0, meta.clock() - meta.started),
      attempt: meta.attempt,
      ...meta.visibility?.(),
    },
    expected,
    kind === "completed",
  );
}
function failureKind(
  error: unknown,
  signal: AbortSignal | null | undefined,
  online: boolean,
): FailureKind {
  const reason = signal?.aborted ? signal.reason : error;
  if (reason instanceof Error && reason.name === "TimeoutError") return "timeout";
  if (signal?.aborted || (error instanceof Error && error.name === "AbortError")) return "abort";
  return online ? "http" : "offline";
}
/** A successful API response proves that this page reaches the Service now.
 * The socket's owner uses it to end a reconnect wait early. */
let serverReached: ((requestStartedAt: number) => void) | undefined;
export function onServerReached(listener: (requestStartedAt: number) => void): void {
  serverReached = listener;
}

export function createHttpClient({
  request = (input, init) => globalThis.fetch(input, init),
  clock = () => performance.now(),
  online = () => globalThis.navigator?.onLine !== false,
  report = reportHttp,
  page = typeof document !== "undefined" && typeof window !== "undefined"
    ? { document, window }
    : undefined,
}: Dependencies = {}) {
  return async (input: RequestInfo | URL, options: ApiFetchOptions = {}): Promise<Response> => {
    const { routeClass, attempt, expectedStatuses, ...init } = options;
    const path = requestPath(input);
    const signal =
      init.signal ??
      (typeof Request !== "undefined" && input instanceof Request ? input.signal : undefined);
    const meta: HttpEvidence = {
      routeClass: routeClass ?? classify(path),
      attempt: Number.isSafeInteger(attempt) && attempt! > 0 ? attempt! : 1,
      started: clock(),
      exempt: telemetryEndpoint(path),
      settled: false,
      online,
      report,
      clock,
      ...(signal === undefined ? {} : { signal }),
    };
    if (page && !meta.exempt) meta.visibility = trackVisibility(page, signal);
    let response: Response;
    try {
      response = await request(input, init);
    } catch (error) {
      const kind = failureKind(error, signal, online());
      emit(meta, 0, kind, kind === "abort" && signal?.aborted === true);
      throw error;
    }
    evidence.set(response, meta);
    if (response.ok && path.startsWith("/api/")) serverReached?.(meta.started);
    if (!response.ok)
      emit(meta, response.status, "http", expectedStatuses?.includes(response.status) === true);
    // Body-bearing success is only a header receipt. The body reader below
    // establishes successful traffic; cancellation or malformed JSON cannot
    // first count as a completed request.
    else if (response.body === null) emit(meta, response.status, "completed");
    return response;
  };
}

/** Single product HTTP boundary; injected test transports remain possible. */
export const apiFetch = createHttpClient();

/** The caller intentionally needs only the HTTP status, not its payload.
 * This is different from declaring a body-bearing JSON read completed at
 * header arrival. It also works with an injected transport. */
export function apiAcceptStatus(response: Response): Response {
  const meta = evidence.get(response);
  if (meta && response.ok) emit(meta, response.status, "completed");
  return response;
}

export async function apiFetchStatus(
  input: RequestInfo | URL,
  options?: ApiFetchOptions,
): Promise<Response> {
  return apiAcceptStatus(await apiFetch(input, options));
}

function bodyFailed(response: Response, error: unknown, malformed: "parse" | "http"): void {
  const meta = evidence.get(response);
  if (!meta || !response.ok) return;
  const kind = failureKind(error, meta.signal, meta.online());
  const actual = kind === "abort" || kind === "timeout" || kind === "offline" ? kind : malformed;
  emit(meta, response.status, actual, actual === "abort" && meta.signal?.aborted === true);
}

/** Own a bounded/specialized body reader as well as regular JSON reads. Its
 * reader may include decoding and protocol validation. Never emit two
 * terminal outcomes, or count headers as successful parse evidence. */
export async function apiReadBody<T>(
  response: Response,
  read: () => Promise<T>,
  complete = true,
  malformed: "parse" | "http" = "parse",
): Promise<T> {
  try {
    const value = await read();
    const meta = evidence.get(response);
    if (complete && meta && response.ok) emit(meta, response.status, "completed");
    return value;
  } catch (error) {
    bodyFailed(response, error, malformed);
    throw error;
  }
}

/** Expected non-success bodies may be plain text on older servers. */
export function apiFetchJson<T = unknown>(response: Response): Promise<T> {
  return apiReadBody(response, () => response.json() as Promise<T>);
}

/** Intermediate text read for protocols interpreting both text errors and
 * JSON success. Decode with apiParseJson before counting success. */
export function apiFetchText(response: Response, beforeJson = false): Promise<string> {
  return apiReadBody(response, () => response.text(), !beforeJson, "http");
}

/** For protocols which need the body as text before interpreting the status. */
export function apiParseJson<T = unknown>(response: Response, text: string): T {
  try {
    const value = JSON.parse(text) as T;
    const meta = evidence.get(response);
    if (meta && response.ok) emit(meta, response.status, "completed");
    return value;
  } catch (error) {
    bodyFailed(response, error, "parse");
    throw error;
  }
}
