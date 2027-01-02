import { UiLogs } from "./uiLogs.ts";
import type { Located } from "./maintenance.ts";
import { record } from "../crates/service/contract.generated.ts";

// A summary gives the time of the last session change, not the start of
// the incident. Never copy a reason, user title, link or prompt to logs.
function issues(rows: readonly Located[]) {
  return rows.flatMap(({ summary: s }) => {
    const status = s.start.tag === "refused" || s.start.tag === "unknown" || s.start.tag === "held"
      ? "start_" + s.start.tag : s.worker?.state === "unknown" ? "worker_unknown"
      : s.issue?.state === "held" ? "input_held" : undefined;
    if (status === undefined) return [];
    return [{
      id: s.session + "." + String(s.changed_ms) + "." + status,
      occurred_at_ms: s.changed_ms, kind: "session_error", severity: "error",
      state: "active", title: "Session needs attention", provider: s.provider,
      agent: s.provider, classification: status, session_ref: s.session,
      summary: "Last session update · " + status.replaceAll("_", " "),
    }];
  }).sort((a,b) => a.occurred_at_ms === b.occurred_at_ms ? a.id.localeCompare(b.id) : b.occurred_at_ms - a.occurred_at_ms);
}

/** What the service says of its timings. Without it they are off. */
export interface Recorded { readonly arrived: number; readonly batches: number; readonly lost: number; readonly last: number | undefined }
export function recorded(value: unknown): Recorded | undefined {
  if (!record(value)) return undefined;
  const { arrived, batches, lost, last_ms: last } = value;
  return typeof arrived === "number" && typeof batches === "number" && typeof lost === "number"
    ? { arrived, batches, lost, last: typeof last === "number" ? last : undefined } : undefined;
}
/** Records leave every second while a person is here, and every minute anyway. */
const SILENT_MS = 180_000;

export function diagnostics(url: URL, rows: readonly Located[], now: number, logs: UiLogs = new UiLogs(), timings?: Recorded | "unread"): Response {
  const q = url.searchParams;
  const all = issues(rows);
  const bad = () => new Response("Invalid diagnostics query.", { status: 400 });
  if (url.pathname.startsWith("/api/logs/")) {
    const found = all.find(row => row.id === decodeURIComponent(url.pathname.slice(10)));
    if (found === undefined) return new Response("Session status has changed.", { status: 404 });
    return Response.json({ ...found, sections: [{ title: "Current session", fields: [
      { label: "Session", value: found.session_ref, copyable: true },
      { label: "Provider", value: found.provider, copyable: true },
    ] }] });
  }
  if (url.pathname === "/api/logs") {
    const from = Number(q.get("from_ms") ?? 0), to = Number(q.get("to_ms") ?? now);
    const limit = Number(q.get("limit") ?? 25);
    if (![from,to,limit].every(Number.isSafeInteger) || from > to || limit < 1 || limit > 100) return bad();
    const filtered = all.filter(row => row.occurred_at_ms >= from && row.occurred_at_ms <= to &&
      (["severity","state","kind","agent"] as const).every(key => !q.has(key) || q.get(key)?.split(",").includes(row[key]) === true));
    const start = q.has("cursor") ? filtered.findIndex(row => row.id === q.get("cursor")) : 0;
    if (start < 0) return bad();
    return Response.json({ items: filtered.slice(start, start + limit), next_cursor: filtered[start + limit]?.id });
  }
  const window = q.get("window");
  const hours = window === "1h" ? 1 : window === "24h" ? 24 : window === "7d" ? 168 : 0;
  if (hours === 0) return bad();
  const range = { window, from_ms: now - hours * 3600000, to_ms: now };
  const limit = Number(q.get("limit") ?? 50);
  if (!Number.isInteger(limit) || limit < 1 || limit > 50) return bad();
  const {coverage: ui, health, items, omitted, rollups} = logs.report(range.from_ms, now, q);
  if (url.pathname.endsWith("/ui-anomalies"))
    return Response.json({ schema: "cowboy.observability.ui-anomalies/v1", ...range, ...ui,
      items, omitted_items: omitted, truncated: ui.truncated || omitted > 0 });
  const known = typeof timings === "object" ? timings : undefined;
  const live = known?.last !== undefined && now - known.last < SILENT_MS;
  const state = timings === undefined ? "Timings are off. The service has no collector."
    : timings === "unread" ? "The service did not say whether timings arrive."
    : live ? "Timings of the page, the service and the Machines arrive in Vela on the service host. Read them there."
    : "Timings are on, but none arrived in the last three minutes.";
  // The page refuses the whole overview if a store is called available without
  // its size, age and limits, and nobody tells these here. The counters stay.
  const store = { available: false, health: { accepted: known?.batches ?? 0, accepted_events: known?.arrived ?? 0,
    refused: 0, dropped: known?.lost ?? 0, errors: 0 } };
  const unavailable = { available: false, health: { accepted: 0, refused: 0, dropped: 0, errors: 0 } };
  const active = all.filter(row => row.occurred_at_ms >= range.from_ms && row.occurred_at_ms <= now);
  return Response.json({
    schema: "cowboy.observability.overview/v1", ...range,
    pilot: { enabled: live, scope: live ? "timings in Vela" : "session summaries" },
    storage: { frontend_performance: known === undefined ? unavailable : store, ui_logs: { available: false, health },
      controller_logs: known === undefined ? unavailable : store,
      runtime: { db_bytes: null, daemon_rss_bytes: null, daemon_rss_peak_bytes: null,
        cgroup_memory_bytes: null, cgroup_memory_peak_bytes: null } },
    coverage_status: "incomplete", local_query_complete: false, unobserved_page_tail: "unknown",
    slo_rows: [], omitted_slo_rows: 0, anomaly_rollups: rollups.slice(0,20), omitted_anomaly_rollups: Math.max(0, rollups.length-20), ui_anomalies: ui,
    runtime_incidents: active.slice(0,10).map(row => ({ ...row, session_id: row.session_ref, trace_id: null })),
    omitted_runtime_incidents: Math.max(0, active.length - 10), truncated: active.length > 10 || ui.truncated || rollups.length > 20,
    issues: [state, "Current session issues by last update only.", ...ui.issues],
  });
}
