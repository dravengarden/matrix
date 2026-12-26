import { Refusal, type T_Targets } from "./contract.generated";
import type { T_Catalog, T_Trace } from "./contract.generated";
import { compare } from "./common";

export const instruments: readonly string[] = [
  "session_switch",
  "ui_response",
  "transcript_scrollback",
  "prompt_input",
  "prompt_long_input",
  "transcript_stream",
  "main_thread_stall",
].map((name) => "cowboy.client.performance." + name + ".duration");
const locks = ["sqlite.lock.hold.duration", "sqlite.lock.wait.duration"];

export function catalog(query: T_Catalog): unknown {
  const ids = new Set<string>(query.metric_ids);
  const selected = (id: string) => ids.size === 0 || ids.has(id);
  const operational = query.population === "operational";
  const frontend =
    query.population === "frontend_latency" || (operational && query.source === "controller_logs");
  const sqlite = query.population === "sqlite" || operational;
  const common = { revision: "1", kind: "delta_histogram", unit: "s", clock: "observation" };
  return {
    kind: "catalog",
    rows: [
      ...(frontend
        ? instruments.filter(selected).map((id) => ({
            ...common,
            id,
            population: "frontend_latency",
            source: "frontend_latency",
            projection_unit: "ms",
            available: query.providers.frontend_latency,
            operations: ["find", "series", "top", "compare"],
            dimensions: ["cohort", "platform", "surface", "engine", "build"],
          }))
        : []),
      ...(sqlite
        ? locks.filter(selected).map((id) => ({
            ...common,
            id,
            population: "sqlite",
            source: "sqlite",
            available: query.providers.controller_logs,
            operations: ["top"],
            dimensions: ["pool", "fingerprint"],
            stats: ["sum", "count"],
          }))
        : []),
    ],
    facts: {
      ...query.providers,
      remote_read: "unsupported",
      source_clock_alignment: "unavailable",
    },
  };
}

// Binding is a per-query equivalence label for an already authorized session,
// correlation key, agent and context generation. Never return it to the caller.
export function spans(facts: T_Trace): unknown {
  const groups = new Map<string, number>();
  const ordered = [...facts.spans].sort(({ row: a }, { row: b }) =>
    b.observed_ms === a.observed_ms
      ? compare(b.evidence_ref, a.evidence_ref)
      : b.observed_ms - a.observed_ms,
  );
  return ordered.map(({ binding, row }, i) => {
    if (binding === null) return { ...row, group: i + 1 };
    const key = JSON.stringify([row.trace_id, binding, row.session_id, row.agent_no]);
    const group = groups.get(key) ?? i + 1;
    groups.set(key, group);
    return { ...row, group };
  });
}

export function targets(f: T_Targets): unknown {
  const known = new Set<string>([...f.known, ...f.connected]);
  known.delete("controller");
  const ids =
    f.machines.length > 0
      ? f.machines
      : ["controller", ...(f.catalog ? [...known].sort(compare) : [])];
  const selected = ids.slice(0, 8);
  const resource = f.population === "client_resource" || f.population === "server_resource";
  const unavailable = f.catalog
    ? null
    : !selected.some((id) => id === "controller")
      ? "remote_read_unsupported"
      : resource
        ? "resource_provider_not_installed"
        : null;
  const scan = unavailable === null ? f.scan : "unavailable";
  const reason = unavailable ?? f.reason;
  const connected = new Set<string>(f.connected);
  const rows = new Array<{
    readonly id: string;
    readonly availability: string;
    readonly scan: string;
    readonly reason?: string;
  }>();
  for (const id of selected) {
    if (id === "controller") {
      rows.push({
        id,
        availability: scan === "unavailable" ? "unavailable" : "available",
        scan,
        ...(scan === "unavailable" && reason !== null ? { reason } : {}),
      });
    } else if (connected.has(id)) {
      rows.push({
        id,
        availability: "unsupported",
        scan: "unavailable",
        reason: "negotiated_reader_unavailable",
      });
    } else if (known.has(id)) {
      rows.push({ id, availability: "offline", scan: "unavailable", reason: "machine_offline" });
    } else if (!f.inventory) {
      rows.push({
        id,
        availability: "unavailable",
        scan: "unavailable",
        reason: "machine_inventory_unavailable",
      });
    } else return new Refusal();
  }
  return {
    targets: rows,
    omitted_targets: ids.length - selected.length,
    providers: ["client_resource", "server_resource"].map((population) => ({
      population,
      acquisition: "not_installed",
      generation: null,
    })),
    allow_cursor: ids.length === 1 && f.can_continue && scan !== "unavailable",
    ...(unavailable === null
      ? {}
      : {
          coverage: {
            scan: "unavailable",
            population: "unavailable",
            clock: "unknown",
            retained_from_ms: null,
            retained_to_ms: null,
            issues: [unavailable],
          },
        }),
  };
}
