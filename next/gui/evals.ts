import type { Located } from "./maintenance.ts";

const metric = {
  id: "session.start_attention", title: "Sessions with a held, refused or uncertain start",
  description: "Current status of visible sessions grouped by creation time. Includes sleeping sessions.",
  version: 1, domain: "sessions", role: "guardrail", statistic: "proportion", unit: "ratio",
  direction: "lower_is_better", strata: ["provider", "machine_id"], lifecycle: "active",
  numerator: { family: "sessions", count: "sessions", where: { start: ["held", "unknown", "refused"] } },
  denominator: { family: "sessions", count: "sessions" },
};
const day = 86400000;
const attention = ({ summary }: Located) => ["held", "refused", "unknown"].includes(summary.start.tag);
const unavailable = "Current session census, no sampling interval";
function aggregate(rows: readonly Located[]) {
  return {
    estimate: rows.length > 0 ? rows.filter(attention).length / rows.length : null,
    ci: null, ci_unavailable: unavailable, ci_method: null,
    n_units: rows.length, n_events: rows.length, excluded: {},
  };
}
function dimension(row: Located, key: string): string {
  return key === "provider" ? row.summary.provider : row.machine ?? "unreported";
}
function groups(rows: readonly Located[], key: string) {
  const result = new Map<string, Located[]>();
  for (const row of rows) {
    const value = dimension(row, key);
    const group = result.get(value) ?? [];
    group.push(row);
    result.set(value, group);
  }
  return result;
}
function duration(value: string | null): number {
  return value !== null && ["1d","7d","28d","90d"].includes(value) ? Number(value.slice(0,-1)) * day : 0;
}

export function evaluateSessions(url: URL, all: readonly Located[], now: number, timings = false): Response {
  const name = url.pathname.slice("/api/evals/".length);
  const q = url.searchParams;
  const bad = () => new Response("Unsupported session metric or dimension.", { status: 400 });
  const fields = ["provider","machine_id"];
  const window = q.get("window") ?? q.get("a_window") ?? "7d";
  const width = duration(window);
  const dim = q.get("dim") ?? "provider", by = q.get("by");
  if (width === 0 || !fields.includes(dim) || (by !== null && !fields.includes(by)) ||
    (q.has("metric") && q.get("metric") !== metric.id) ||
    ["model","execution_mode","account_id","session_origin"].some(key => q.has(key))) return bad();
  const filters = Object.fromEntries(fields.filter(key => q.has(key)).map(key => [key, q.get(key)?.split(",")]));
  const within = (span: number) => all.filter(row => row.summary.created_ms >= now - span &&
    row.summary.created_ms < now && fields.every(key => filters[key]?.includes(dimension(row,key)) ?? true));
  const rows = within(width);
  const bucket = q.get("granularity") === "hour" || (width === day && q.get("granularity") !== "day") ? day / 24 : day;
  const bounds = { from_ms: now - width, to_ms: now, duration_ms: width, bucket_ms: bucket, window };
  const answer = (data: object) => Response.json({ schema: "matrix.evals." + name + "/v1",
    resolved_query: { as_of_ms: now, filters, window: bounds, engine_version: "session-summary-v1" }, ...data });
  const points = (group: readonly Located[]) => {
    const buckets = new Map<number, Located[]>();
    for (const row of group) {
      const index = Math.floor((row.summary.created_ms - bounds.from_ms) / bucket);
      const items = buckets.get(index) ?? [];
      items.push(row);
      buckets.set(index, items);
    }
    return Array.from({ length: width / bucket }, (_, i) => ({
      bucket_start_ms: bounds.from_ms + i * bucket, partial: false, ...aggregate(buckets.get(i) ?? []),
    }));
  };
  switch (name) {
    case "registry":
      return answer({ metrics: [metric], packs: [], rejected: [], next_cursor: null,
        strata: Object.fromEntries(fields.map(key => [key, [...groups(all,key).keys()].sort()])) });
    case "health":
      return answer({ mode: "monitor", ledger: { backend: "session summaries", rows: all.length, bytes: null },
        capture: { emitted_total: 0, dropped_total: 0, emitted_24h: 0, dropped_24h: 0 },
        projectors: [], facts_24h: [{ family: "sessions", rows: within(day).length }],
        // The timings go to Vela on the host of the service. Nothing reads them back here.
        vela: { configured: timings, readable: false,
          error: timings ? "Evals use session summaries here, Vela holds timings only" : "Evals use session summaries here, timings are off", complete_through_ms: null, unsent_facts: 0, oldest_unsent_age_ms: null } });
    case "overview":
      return answer({ domains: [{ domain: metric.domain, metrics: [{
        ...metric, metric: metric.id, ...aggregate(rows), delta: null,
        delta_unavailable: "Current state only", sparkline: points(rows),
        coverage: { projector_lag_ms: null, capture_drop_rate: null, capture_scope: "visible sessions", excluded_facts: 0 },
      }] }], release_markers: [], budget: { points: width / bucket, exhausted: [] } });
    case "metric": {
      const parts = by !== null ? [...groups(rows, by)] : [[null, rows] as const];
      const limit = Math.min(20, Math.floor(5000 / (width / bucket)));
      return answer({ metric, summary: aggregate(rows), release_markers: [],
        series: parts.slice(0,limit).map(([stratum, group]) => ({ stratum, points: points(group) })),
        omitted: { series: Math.max(0, parts.length - limit) }, control_unavailable: "Current state only" });
    }
    case "drilldown": {
      const parts = [...groups(rows,dim)].sort((a,b) => b[1].length - a[1].length);
      return answer({ rows: parts.slice(0,20).map(([value, group]) => ({ value, ...aggregate(group),
        shrunk: null, shrunk_unavailable: unavailable, excess_share: null })),
        next_cursor: null, omitted: { rows: Math.max(0, parts.length - 20) } });
    }
    case "exemplars": {
      const examples = rows.filter(attention).sort((a,b) => b.summary.created_ms - a.summary.created_ms);
      return answer({ sessions: examples.slice(0,20).map(({summary:s}) => ({ session_id: s.session,
        session_created_at_ms: s.created_ms, events: 1, first_at_ms: s.changed_ms, last_at_ms: s.changed_ms })),
        sampling: { population: "latest session summaries needing attention", scanned: rows.length },
        next_cursor: null, omitted: { sessions: Math.max(0, examples.length - 20) } });
    }
    case "compare": {
      const windows = q.has("a_window");
      if (windows ? duration(q.get("b_window")) === 0 : !q.has("a") || !q.has("b")) return bad();
      const side = (key: string) => windows ? within(duration(q.get(key + "_window")))
        : rows.filter(row => dimension(row, dim) === q.get(key));
      const left = side("a"), right = side("b"), shared = new Set(left);
      const a = aggregate(left), b = aggregate(right);
      const change = a.estimate === null || b.estimate === null ? null : b.estimate - a.estimate;
      return answer({ a, b, difference: { estimate: change, ci: null, ci_unavailable: unavailable },
        relative: change === null || a.estimate === null || a.estimate === 0 ? null : { estimate: change / a.estimate, ci: null },
        shared_units: right.filter(row => shared.has(row)).length, observational: true });
    }
    default: return bad();
  }
}
