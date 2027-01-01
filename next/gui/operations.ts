import { record } from "../crates/service/contract.generated.ts";
import type { UiLogs } from "./uiLogs.ts";
import { decodeBrowserInventory, Refusal as InvalidGrant } from "../crates/signin/contract.generated.ts";
import { evaluateSessions } from "./evals.ts";
import { diagnostics, recorded } from "./diagnostics.ts";
import { maintenance, switches, type Located } from "./maintenance.ts";
import { decodeExperimentRegistry, decodeSettingsSnapshot, Refusal } from "../crates/service/account/contract.generated.ts";
import { upgrades } from "./upgrades.ts";
import type { Call } from "./service.ts";

export async function operationalRead(request: Request, call: Call, list?: () => Promise<readonly Located[]> | undefined, choice?: unknown, logs?: UiLogs): Promise<Response | undefined> {
  // Missing is distinct from unreadable. The existing upgrade and diagnostics
  // views have an explicit fallback for a service without that capability.
  const missing = new Error("Absent endpoint");
  return readReport(request, async (path, init) => {
    const response = await call(path, init);
    if (response.status === 404) throw missing;
    return response;
  }, list, choice, logs).catch(error => {
    if (error === missing) return new Response("{}", { status: 404, statusText: "Not Found" });
    throw error;
  });
}

async function readReport(request: Request, call: Call, list?: () => Promise<readonly Located[]> | undefined, choice?: unknown, logs?: UiLogs) {
  const url = new URL(request.url);
  const path = url.pathname;
  if (path === "/api/experiments" || path.startsWith("/api/experiments/")) {
    if (request.method !== "GET" || path !== "/api/experiments")
      return new Response("This Matrix runs no experiments.", { status: request.method === "GET" ? 404 : 409 });
    const response = await call("/v1/settings/experiments", { signal: request.signal, cache: "no-store", redirect: "error" });
    if (!response.ok) throw new Error("Unavailable");
    const registry = decodeExperimentRegistry(await response.json());
    if (registry instanceof Refusal || registry.enabled || registry.total !== 0)
      throw new Error("Unsupported experiment registry");
    return Response.json({
      experiments: [], next_cursor: null, pending_proposals_total: 0,
      policy: { enabled: false, ai_control_policy: "disabled", max_active_experiments: 0,
        hard_min_sessions_per_arm: 0, hard_min_days: 0, hard_srm_alpha: 0 },
    }, { headers: { "cache-control": "no-store" } });
  }
  if (request.method !== "GET") return undefined;
  // This endpoint lists browser-approved CLI and ACP clients only. The
  // service issues no such clients. Browser grants belong to sessions.
  if (path === "/api/auth/devices")
    return Response.json({ devices: [] }, { headers: { "cache-control": "no-store" } });
  if (path === "/api/auth/sessions") {
    const response = await call("/v1/settings/security", { signal: request.signal, cache: "no-store", redirect: "error" });
    if (!response.ok) throw new Error("Unavailable");
    const grants = decodeBrowserInventory(await response.json());
    if (grants instanceof InvalidGrant || grants.sessions.filter(s => s.current).length !== 1)
      throw new Error("Invalid browser list");
    return Response.json({ sessions: grants.sessions.map(s => ({ current: s.current, expires_at_ms: s.expires_ms })) }, { headers: { "cache-control": "no-store" } });
  }
  const read = async (name: string) => {
    const response = await call("/v1/settings/" + name, {
      ...(name === "upgrades" ? { headers: { "matrix-reads": "acp_generation" } } : {}),
      signal: request.signal, redirect: "error", cache: "no-store",
    });
    if (!response.ok) throw new Error("Unavailable");
    const data = decodeSettingsSnapshot(await response.json());
    if (data instanceof Refusal) throw new Error("Invalid snapshot");
    return data;
  };
  if (path.startsWith("/api/evals/")) {
    if ((await read("evals")).about === undefined) throw new Error("Unavailable");
    const sessions = await list?.();
    if (sessions === undefined) throw new Error("Disconnected");
    return evaluateSessions(url, sessions, Date.now(), record(choice) && choice["timings"] === true);
  }
  if (path === "/api/logs" || path.startsWith("/api/logs/") ||
    path === "/api/observability/overview" || path === "/api/observability/ui-anomalies") {
    if ((await read("observability")).about === undefined) throw new Error("Unavailable");
    const sessions = await list?.();
    if (sessions === undefined) throw new Error("Disconnected");
    const history = logs != null && path.startsWith("/api/observability/") && record(choice) && choice["ui_history"] === true
      ? await logs.history(call, request.signal) : logs;
    const offered = path.endsWith("/overview") && record(choice) && choice["timings"] === true;
    const timings = offered ? await call("/v1/timings", { signal: request.signal, cache: "no-store", redirect: "error" })
      .then(async (reply) => reply.ok ? recorded(await reply.json()) ?? "unread" as const : "unread" as const)
      .catch(() => "unread" as const) : undefined;
    return diagnostics(url, sessions, Date.now(), history, timings);
  }
  if (path === "/api/session-maintenance" || path === "/api/telemetry/binding") {
    const data = await read("maintenance");
    if (path === "/api/telemetry/binding") {
      return Response.json({ schema: 1, resolution_admission: "closed", journal: { state: "absent" } });
    }
    const sessions = await list?.();
    if (sessions === undefined) throw new Error("Disconnected");
    const rows = await switches(call, choice, request.signal);
    if (rows instanceof Response) throw new Error("Unavailable");
    return maintenance(data, sessions, choice, rows);
  }
  if (path === "/api/upgrades/overview") return upgrades(await read("upgrades"), Date.now(), choice);
  return undefined;
}
