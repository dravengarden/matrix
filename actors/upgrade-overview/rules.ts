import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Command,
  type T_Component,
  type T_Fact,
  type T_Filter,
  type T_Id,
  type T_MachineFact,
  type T_Operation,
  type T_Session,
} from "./contract.generated.ts";
import { catalog, compare, plugins, priority, type Plugin } from "./plugins.ts";

function same(a: T_Id, b: T_Id): boolean {
  return a.kind === b.kind && (a.slot ?? "") === (b.slot ?? "");
}

type ComponentStatus = Pick<T_Component, "state" | "attention"> & {
  readonly convergence?: Pick<NonNullable<T_Component["convergence"]>, "state">;
};
function urgency(c: ComponentStatus): number {
  const state = c.convergence?.state;
  if (state !== undefined) return state === "blocked" || state === "frozen" ? 3 : 2;
  return c.state === "failed" ? 3 : c.attention ? 1 : 0;
}

function short(value: string, max: number): string {
  const chars = Array.from(value);
  return chars.length > max ? chars.slice(0, max).join("") + "…" : value;
}
function digest(value: string): string {
  return Array.from(value.replace(/^sha256:/, ""))
    .slice(0, 12)
    .join("");
}

function components(m: T_MachineFact, f: T_Fact) {
  const reported = m.components.flatMap(({ superseded, ...row }) => (superseded ? [] : [row]));
  const missing = f.desired
    .filter((d) => !m.components.some((c) => same(c.id, d.id)))
    .map((d) => ({
      id: d.id,
      state: "missing" as const,
      version: "",
      generation: "",
      digest: "",
      active_leases: 0,
      update: {
        latest_version: d.version,
        available: true,
        source: "signed Matrix manifest",
        checked_at_ms: f.loaded_at_ms,
        installable: true,
      },
    }));
  return [...reported, ...missing]
    .map((c) => {
      const convergence = m.convergence.find((x) => same(c.id, x.id));
      const attention =
        c.state !== "active" ||
        convergence !== undefined ||
        c.update?.available === true ||
        m.pending_updates.some((id) => same(c.id, id));
      return { ...c, ...(convergence === undefined ? {} : { convergence }), attention };
    })
    .sort((a, b) =>
      a.id.kind === b.id.kind
        ? compare(a.id.slot ?? "", b.id.slot ?? "")
        : compare(a.id.kind, b.id.kind),
    );
}

function zero() {
  return {
    plugins_outdated: 0,
    plugins_missing: 0,
    plugins_extra: 0,
    components_attention: 0,
    blocked: 0,
    draining: 0,
    requires_reconciliation: 0,
  };
}

function counts(rows: readonly Plugin[], parts: readonly ComponentStatus[]) {
  const result = zero();
  for (const p of rows) {
    if (priority(p) >= 3) result.blocked++;
    if (p.requires_reconciliation) {
      result.requires_reconciliation++;
      continue;
    }
    if (p.drift_status === "update_available") result.plugins_outdated++;
    if (p.drift_status === "missing_desired") result.plugins_missing++;
    if (p.drift_status === "extra_undesired") result.plugins_extra++;
    if (p.drift_status === "draining_leases") result.draining++;
  }
  for (const c of parts) {
    if (c.attention) result.components_attention++;
    if (urgency(c) === 3) result.blocked++;
    if (c.convergence?.state === "draining") result.draining++;
  }
  return result;
}

function matches(filter: T_Filter, value: string): boolean {
  return filter === null || filter.some((id) => id === value);
}
function compactPlugin(p: Plugin): Plugin {
  return {
    ...p,
    ...(p.generation_digest === undefined
      ? {}
      : { generation_digest: digest(p.generation_digest) }),
    ...(p.rollback_generation_digest === undefined
      ? {}
      : { rollback_generation_digest: digest(p.rollback_generation_digest) }),
    ...(p.latest_ready_digest === undefined
      ? {}
      : { latest_ready_digest: digest(p.latest_ready_digest) }),
  };
}

function machine(m: T_MachineFact, f: T_Fact) {
  const parts = components(m, f);
  const rows = plugins(
    m,
    f.catalog,
    f.fences.filter((x) => x.machine_id === m.id),
  );
  const { compact, status, filters } = f.query;
  const all = status === "all";
  return {
    id: m.id,
    display_name: compact ? short(m.display_name, 80) : m.display_name,
    platform: m.platform,
    architecture: m.architecture,
    local: m.local,
    status: m.status,
    connected: m.connected,
    plugin_lifecycle: m.plugin_lifecycle,
    plugin_sdk: m.plugin_sdk,
    active_sessions: m.active_sessions,
    active_acp_generation:
      parts.find((c) => c.id.kind === "acp_runtime" && c.state === "active")?.generation ?? null,
    summary: counts(rows, parts),
    components: parts
      .filter((c) => matches(filters.layers, "components") && (all || c.attention))
      .map((c) =>
        compact
          ? {
              ...c,
              digest: digest(c.digest),
              ...(c.convergence?.detail === undefined
                ? {}
                : { convergence: { ...c.convergence, detail: short(c.convergence.detail, 96) } }),
            }
          : c,
      ),
    plugins: rows
      .filter(
        (p) =>
          matches(filters.layers, "plugins") &&
          matches(filters.plugins, p.plugin_id) &&
          matches(filters.drift_status, p.drift_status) &&
          (all || priority(p) !== 0),
      )
      .map((p) => (compact ? compactPlugin(p) : p)),
  };
}

function order(a: T_Operation, b: T_Operation): number {
  if (a.created_at_ms !== b.created_at_ms) return b.created_at_ms - a.created_at_ms;
  return a.operation_id === b.operation_id
    ? compare(b.kind, a.kind)
    : compare(b.operation_id, a.operation_id);
}
function trailing(items: readonly T_Session[], compact: boolean) {
  const rows = [...items].sort((a, b) => {
    if (a.machine_id !== b.machine_id) return compare(a.machine_id, b.machine_id);
    return a.provider === b.provider
      ? compare(a.session_id, b.session_id)
      : compare(a.provider, b.provider);
  });
  return {
    total: items.length,
    busy: items.filter((x) => x.status === "busy" || x.status === "starting").length,
    idle: items.filter((x) => x.status === "running").length,
    exited: items.filter((x) => x.status === "exited").length,
    other: items.filter((x) => x.status === "crashed" || x.status === "interrupted").length,
    when_idle: items.filter((x) => x.when_idle).length,
    items: rows.slice(0, compact ? 5 : rows.length).map((r) =>
      compact
        ? {
            ...r,
            title: short(r.title, 96),
            from_digest: digest(r.from_digest),
            to_digest: digest(r.to_digest),
          }
        : r,
    ),
  };
}

function project(f: T_Fact) {
  const { compact, filters, include_operations, operations_limit } = f.query;
  const layer = (name: string) => matches(filters.layers, name);
  const visible = (row: T_Operation) =>
    matches(filters.machines, row.machine_id) && matches(filters.plugins, row.plugin_id);
  const operation = (row: T_Operation) =>
    compact ? { ...row, generation_digest: digest(row.generation_digest) } : row;
  const fleet = f.machines.map((m) => machine(m, f)).sort((a, b) => compare(a.id, b.id));
  const drift = zero();
  for (const m of fleet) {
    drift.plugins_outdated += m.summary.plugins_outdated;
    drift.plugins_missing += m.summary.plugins_missing;
    drift.plugins_extra += m.summary.plugins_extra;
    drift.components_attention += m.summary.components_attention;
    drift.blocked += m.summary.blocked;
    drift.draining += m.summary.draining;
  }
  drift.requires_reconciliation = f.fences.filter((s) => s.state === "needs_reconcile").length;
  const total = Math.max(f.unresolved_total, f.unresolved.length);
  const summary = {
    ...drift,
    machines_total: fleet.length,
    machines_online: fleet.filter((m) => m.connected).length,
    operations_attention: total + drift.requires_reconciliation,
    unresolved_operations: total,
    trailing_sessions: f.trailing.length,
  };
  const { plugins: catalogRows, coverage } = catalog(f);
  const trim = (s: string | null) => (s === null || !compact ? s : short(s, 160));
  const service = {
    component_release: f.component_release,
    controller_version: f.controller_version,
    convergence_freeze: { ...f.convergence_freeze, reason: trim(f.convergence_freeze.reason) },
    desired_manifest_errors: {
      components: trim(f.desired_manifest_errors.components),
      plugins: trim(f.desired_manifest_errors.plugins),
    },
    catalog_coverage: { ...coverage, missing_plugin_ids: [...coverage.missing_plugin_ids] },
  };
  const limit = Math.min(50, Math.max(1, operations_limit ?? 1));
  const history = include_operations
    ? [...f.history]
        .sort((a, b) => order(a.row, b.row))
        .slice(0, limit)
        .filter((x) => visible(x.row))
    : [];
  const more = include_operations && f.history.length > limit;
  const unresolved = f.unresolved
    .filter((row) => layer("operations") && visible(row))
    .sort((a, b) => {
      if (compact && a.needs_attention !== b.needs_attention) return a.needs_attention ? -1 : 1;
      return a.updated_at_ms === b.updated_at_ms ? order(a, b) : b.updated_at_ms - a.updated_at_ms;
    });
  const sessions = trailing(
    f.trailing.filter(
      (s) =>
        layer("sessions") &&
        matches(filters.machines, s.machine_id) &&
        matches(filters.plugins, s.provider),
    ),
    compact,
  );
  const omitted = {
    plugins: 0,
    components: 0,
    machines: 0,
    catalog_plugins: 0,
    operations:
      (layer("operations") ? total - f.unresolved.length : 0) +
      Number(more) +
      (compact ? Math.max(0, unresolved.length - 10) : 0),
    trailing_sessions: sessions.total - sessions.items.length,
  };
  const result = {
    schema: "cowboy.upgrade-overview/v1",
    generated_at_ms: f.generated_at_ms,
    service,
    summary,
    machines: fleet.filter(
      (m) =>
        matches(filters.machines, m.id) &&
        (layer("fleet") || layer("plugins") || layer("components")),
    ),
    ...(!compact && layer("plugins")
      ? { catalog_plugins: catalogRows.filter((p) => matches(filters.plugins, p.plugin_id)) }
      : {}),
    ...(include_operations ? { operations: history.map((x) => operation(x.row)) } : {}),
    unresolved_operations: unresolved.slice(0, compact ? 10 : unresolved.length).map(operation),
    trailing_sessions: sessions,
    resolved_query: f.query,
    operations_next_cursor: null,
    truncated: omitted.operations > 0 || omitted.trailing_sessions > 0,
    omitted,
  };
  return { result, history, more };
}

function bytes(value: unknown): number {
  return new TextEncoder().encode(JSON.stringify(value)).length;
}

// Keep the same deterministic removal order and cursor reserve as the Rust view.
function fit(draft: ReturnType<typeof project>): boolean {
  const { result: v } = draft;
  const excess = () => {
    const size = bytes(v);
    const cap = 10240 - (v.operations === undefined ? 160 : 640);
    return size > cap ? size - cap + 64 : 0;
  };
  let left = excess();
  if (left === 0) return true;
  v.truncated = true;
  function trim<T>(
    rows: readonly T[],
    key: keyof typeof v.omitted,
    eligible: (row: NoInfer<T>) => boolean,
  ) {
    const keep = rows.slice();
    for (let i = rows.length - 1; i >= 0 && left > 0; i--) {
      const row = rows[i];
      if (row !== undefined && eligible(row)) {
        keep.splice(i, 1);
        left -= bytes(row);
        v.omitted[key]++;
      }
    }
    return keep;
  }
  function fleet(p: (row: Plugin) => boolean, c: (row: ComponentStatus) => boolean): void {
    for (let i = v.machines.length - 1; i >= 0 && left > 0; i--) {
      const m = v.machines[i];
      if (m === undefined) continue;
      m.plugins = trim(m.plugins, "plugins", p);
      m.components = trim(m.components, "components", c);
    }
  }
  function ops(
    eligible: (row: Pick<T_Operation, "terminal" | "needs_attention">) => boolean,
  ): void {
    const rows = v.operations;
    if (rows !== undefined) {
      while (left > 0) {
        const last = rows.at(-1);
        if (last === undefined || !eligible(last)) break;
        rows.pop();
        v.omitted.operations++;
        draft.more = true;
        left -= bytes(last);
      }
    }
    v.unresolved_operations = trim(v.unresolved_operations, "operations", eligible);
  }
  fleet(
    (p) => priority(p) === 0,
    (c) => !c.attention,
  );
  v.trailing_sessions.items = trim(v.trailing_sessions.items, "trailing_sessions", () => true);
  ops((o) => o.terminal);
  fleet(
    (p) => !p.requires_reconciliation && p.drift_status === "update_available",
    () => false,
  );
  for (let level = 1; level <= 4 && left > 0; level++) {
    if (level === 3) ops((o) => !o.needs_attention);
    fleet(
      (p) => priority(p) === level,
      (c) => urgency(c) === level,
    );
  }
  ops(() => true);
  left = excess();
  while (left > 0) {
    const m = v.machines.pop();
    if (m === undefined) break;
    v.omitted.machines++;
    v.omitted.plugins += m.plugins.length;
    v.omitted.components += m.components.length;
    left -= bytes(m);
  }
  left = excess();
  v.service.catalog_coverage.missing_plugin_ids = trim(
    v.service.catalog_coverage.missing_plugin_ids,
    "catalog_plugins",
    () => true,
  );
  return excess() === 0;
}

export function view(command: T_Command): T_Answer | Refusal {
  const [f] = command.facts;
  if (f === undefined || command.facts.length !== 1) return new Refusal();
  const draft = project(f);
  if (f.query.compact && !fit(draft)) return new Refusal();
  const { result, history, more } = draft;
  const retained = result.operations?.length ?? 0;
  const answer = decodeAnswer({
    ...result,
    operations_next_cursor: more && retained > 0 ? (history[retained - 1]?.cursor ?? null) : null,
    ...(result.truncated
      ? {
          next_hint:
            "narrow machines/plugins/layers or use compact=false; repeat history filters with operations_next_cursor",
        }
      : {}),
  });
  return f.query.compact && bytes(answer) > 10240 ? new Refusal() : answer;
}
