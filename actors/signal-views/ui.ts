import { Refusal, type T_Page } from "./contract.generated";
import type { T_Find, T_Incidents, T_Journal, T_Rollup, T_Ui } from "./contract.generated";
import { bytes, compare } from "./common";

export function incidents(facts: T_Incidents): unknown {
  const visible = facts.rows.filter(
    (row) => row.occurred_at_ms >= facts.from_ms && row.occurred_at_ms <= facts.to_ms,
  );
  const brief = (value: string, n: number) => Array.from(value).slice(0, n).join("");
  return {
    runtime_incidents: visible.slice(0, 10).map((row) => ({
      occurred_at_ms: row.occurred_at_ms,
      classification: brief(row.classification, 64),
      severity: brief(row.severity, 16),
      state: brief(row.state, 32),
      summary: brief(row.summary, 96),
      session_id: row.session_id === null ? null : brief(row.session_id, 64),
      trace_id: row.trace_id === null ? null : brief(row.trace_id, 64),
    })),
    runtime_incidents_truncated: facts.floor_inside_window || visible.length > 10,
    omitted_runtime_incidents: Math.max(0, visible.length - 10),
  };
}

export function rollups(facts: T_Ui): unknown {
  const rank = { warning: 1, error: 2, critical: 3 };
  const groups = new Map<
    string,
    {
      readonly first: T_Rollup;
      readonly count: number;
      readonly latest_ms: number;
      readonly level: T_Rollup["level"];
    }
  >();
  for (const row of facts.rows) {
    const current = groups.get(row.code);
    groups.set(row.code, {
      first: current?.first ?? row,
      count: (current?.count ?? 0) + row.count,
      latest_ms: Math.max(current?.latest_ms ?? 0, row.latest_ms),
      level:
        current !== undefined && rank[current.level] > rank[row.level] ? current.level : row.level,
    });
  }
  const sorted = [...groups.values()].sort((a, b) =>
    b.count === a.count ? compare(a.first.code, b.first.code) : b.count - a.count,
  );
  return {
    anomaly_rollups: sorted.slice(0, 20).map(({ first, ...rest }) => ({ ...first, ...rest })),
    omitted_anomaly_rollups: Math.max(0, sorted.length - 20),
  };
}

export function anomalies(facts: T_Find): unknown {
  const issues = new Set<string>(facts.issues);
  if (facts.retention_limited) issues.add("requested_window_precedes_retained_evidence");
  return {
    coverage: {
      scan: facts.truncated ? "partial" : "complete",
      population: facts.truncated || facts.retention_limited ? "incomplete" : "unverified",
      clock: "emitter_unaligned",
      issues: [...issues],
      retained_from_ms: facts.oldest_record_ms,
      retained_to_ms: null,
    },
    rows: facts.items.map(({ ts_ms, trace_id, ...row }) => ({
      ...row,
      type: "anomaly",
      at_ms: ts_ms,
      evidence_ref: "at:" + ts_ms,
      trace_id:
        trace_id !== undefined && /^[0-9a-f]{32}$/.test(trace_id) && trace_id !== "0".repeat(32)
          ? trace_id
          : null,
    })),
    omitted: facts.omitted_items,
    can_continue: !facts.truncated && facts.omitted_items === 0,
  };
}

export function journal(facts: T_Journal): unknown {
  const partial = facts.floor_inside_window;
  return {
    coverage: {
      scan: partial ? "partial" : "complete",
      population: "unverified",
      clock: "observation",
      issues: partial ? ["incident_ledger_window_truncated"] : [],
      retained_from_ms: null,
      retained_to_ms: null,
    },
    rows: facts.rows
      .filter(
        (row) =>
          row.at_ms >= facts.from_ms &&
          row.at_ms < facts.to_ms &&
          (facts.code === null || row.code === facts.code),
      )
      .map(({ severity, ...row }) => ({
        ...row,
        type: "incident",
        evidence_ref: "at:" + row.at_ms,
        level:
          severity === "warn" || severity === "warning"
            ? "warning"
            : severity === "critical" || severity === "error"
              ? severity
              : "unknown",
      })),
    omitted: 0,
    can_continue: !partial,
  };
}

// Rust supplies the opaque continuation for each authorized row. Only a
// complete scan has a safe frontier, even when the response has to shrink.
export function page(facts: T_Page): unknown {
  if (facts.items.length !== facts.cursors.length) return new Refusal();
  const { resolved_query, oldest_record_ms } = facts;
  const { from_ms, to_ms, window } = resolved_query.window;
  const items = [...facts.items];
  const issues = new Set<string>(facts.issues);
  for (;;) {
    const omitted_items = facts.omitted_items + facts.items.length - items.length;
    const next_cursor =
      !facts.truncated && omitted_items > 0 ? (facts.cursors[items.length - 1] ?? null) : null;
    const hint = facts.truncated
      ? "UI anomaly scan incomplete; narrow from_ms/to_ms; do not scan raw storage"
      : next_cursor !== null
        ? "repeat filters with next_cursor to continue"
        : null;
    const value = {
      schema: "cowboy.observability.ui-anomalies/v1",
      resolved_query,
      from_ms,
      to_ms,
      window,
      oldest_record_ms,
      retention_limited: oldest_record_ms !== null && oldest_record_ms > from_ms,
      items,
      omitted_items,
      issues: [...issues].sort(compare),
      truncated: facts.truncated || items.length < facts.items.length,
      next_cursor,
      ...(hint === null ? {} : { next_hint: hint }),
    };
    if (bytes(value) <= 12288 || items.length === 0) return value;
    items.pop();
    issues.add("response_budget_exhausted");
  }
}
