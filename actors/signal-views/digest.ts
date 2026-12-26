import {
  Refusal,
  decodeFinding,
  type T_Day,
  type T_Digest,
  type T_Finding,
  type T_Signal,
} from "./contract.generated";
import { bytes, compare } from "./common";

const dayMs = 86_400_000;

function settled(day: T_Day): boolean {
  return day.settled_at_ms !== null && day.settled_at_ms >= (day.day + 1) * dayMs + 300_000;
}

function complete(day: T_Day): boolean {
  return (
    settled(day) &&
    day.expected_sources.length > 0 &&
    day.coverage.every((c) => c.complete) &&
    day.expected_sources.every((name) => day.coverage.filter((c) => c.source === name).length === 1)
  );
}

function baseline(days: readonly T_Day[], today: T_Day) {
  const previous = days.filter((d) => d.day >= today.day - 7 && d.day < today.day);
  const sources = new Set(today.expected_sources);
  const comparable =
    complete(today) &&
    previous.length === 7 &&
    previous.every(
      (d, i) =>
        d.day === today.day - 7 + i &&
        complete(d) &&
        new Set(d.expected_sources).size === sources.size &&
        d.expected_sources.every((s) => sources.has(s)),
    );
  const counts = new Map<string, number>();
  for (const d of previous) {
    for (const row of d.rows) {
      counts.set(row.key, (counts.get(row.key) ?? 0) + row.count);
    }
  }
  return { comparable, counts };
}

function findings(facts: T_Digest, today: T_Day) {
  const { comparable, counts } = baseline(facts.days, today);
  const policies = new Map(facts.policies.map((p) => [p.code, p]));
  const triage = new Map<string, T_Digest["triage"][number]>(facts.triage.map((t) => [t.key, t]));
  if (triage.size !== facts.triage.length || policies.size !== facts.policies.length)
    return new Refusal();
  const groups = new Map<
    string,
    { readonly row: T_Signal; readonly count: number; readonly failures: number }
  >();
  for (const row of today.rows) {
    const prior = groups.get(row.key);
    groups.set(row.key, {
      row: prior?.row ?? row,
      count: (prior?.count ?? 0) + row.count,
      failures: (prior?.failures ?? 0) + row.failures,
    });
  }
  const result = new Map<string, T_Finding>();
  for (const [key, { row, count, failures }] of groups) {
    const t = triage.get(key);
    if (t?.status.state === "acknowledged") continue;
    const policy = policies.get(row.code);
    if (policy === undefined) return new Refusal();
    const old = counts.get(key) ?? 0;
    const flags = new Array<string>();
    if (row.submitted_code !== null) flags.push("unknown_code");
    if (old === 0) flags.push(comparable ? "new_code" : "new_in_retained_evidence");
    if (policy.assigned_to === "unassigned") flags.push("unassigned");
    if (policy.disposition === "budget" && policy.budget !== null && failures > policy.budget)
      flags.push("over_budget");
    if (
      policy.disposition === "fix" &&
      failures > 0 &&
      (t === undefined || t.status.state === "open")
    )
      flags.push("open_fix");
    if (t?.reopened === true) flags.push("reopened");
    if (flags.length === 0) continue;
    const item = decodeFinding({
      key,
      code: row.code,
      submitted_code: row.submitted_code,
      assigned_to: policy.assigned_to,
      count,
      failures,
      previous_7d: comparable ? old : null,
      flags,
      triage: t?.status ?? null,
    });
    if (item instanceof Refusal) return item;
    result.set(key, item);
  }
  for (const { key, code, submitted_code, status } of facts.triage) {
    if (result.has(key) || (status.state !== "open" && status.state !== "fixed_pending_confirm"))
      continue;
    const item = decodeFinding({
      key,
      code,
      submitted_code,
      assigned_to: policies.get(code)?.assigned_to,
      count: 0,
      failures: 0,
      previous_7d: comparable ? (counts.get(key) ?? 0) : null,
      flags: [status.state],
      triage: status,
    });
    if (item instanceof Refusal) return item;
    result.set(key, item);
  }
  return [...result.values()].sort((a, b) =>
    b.failures === a.failures ? compare(a.key, b.key) : b.failures - a.failures,
  );
}

export function digest(facts: T_Digest): unknown {
  const schema = "matrix.signal-digest/v1";
  const day = facts.days.findLast((d) => facts.day === undefined || facts.day === d.day);
  if (day === undefined)
    return { schema, status: "no_digest", coverage_complete: false, findings: [] };
  const all = findings(facts, day);
  if (all instanceof Refusal) return all;
  const traffic = new Map<string, number>();
  const losses = new Map<string, number>();
  let unknown = 0;
  let dropped = 0;
  let lost = 0;
  for (const row of day.rows) {
    traffic.set(row.source, (traffic.get(row.source) ?? 0) + row.count);
    if (row.submitted_code !== null) unknown += row.count;
    if (row.code === "signals.client_dropped") {
      dropped += row.count;
      lost += row.lost;
      losses.set(row.path, (losses.get(row.path) ?? 0) + row.lost);
    }
  }
  const coverage = day.coverage.map((c) => ({
    ...c,
    traffic: facts.scoped && c.source.startsWith("ui") ? (traffic.get(c.source) ?? 0) : c.traffic,
  }));
  const proof = complete(day) && coverage.every((c) => c.traffic > 0);
  const sources =
    settled(day) && day.expected_sources.length > 0
      ? coverage
      : [
          ...coverage,
          {
            source: "settlement",
            complete: false,
            traffic: 0,
            issues: ["settled_inventory_unproven"],
          },
        ];
  const offset = facts.offset ?? 0;
  const limit = Math.max(1, Math.min(50, facts.limit ?? 40));
  const page = all.slice(offset, offset + limit);
  const base = {
    schema,
    day: day.day,
    from_ms: day.day * dayMs,
    to_ms: (day.day + 1) * dayMs,
    status: proof ? "observed" : "incomplete_evidence",
    coverage_complete: proof,
    coverage: sources,
    unknown_code: unknown,
    client_dropped_records: dropped,
    client_dropped_total: lost,
    client_drop_causes: Object.fromEntries(losses),
    notice: day.notice,
    retained_days: facts.days.length,
    builds: facts.builds,
    finding_count: all.length,
  };
  for (;;) {
    const next = offset + page.length;
    const value = { ...base, findings: page, next_offset: next < all.length ? next : null };
    if (page.length <= 1 || bytes(value) <= 12 * 1024) return value;
    page.pop();
  }
}
