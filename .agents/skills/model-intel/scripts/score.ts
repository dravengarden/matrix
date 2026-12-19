// Deterministic model evidence scorer.
//
// Reads models/methodology.toml, models/targets.toml and observation JSONL
// files, then writes models/catalog.json and models/summary.md. `--audit`
// checks the committed catalog, routing table, field snapshots and current
// targets against the signed Provider presets without writing. Judgment (which
// sources to trust, what a disagreement means) belongs to the skill; every
// number here is a pure function of the versioned inputs.

import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";

export type Provenance = "independent" | "third_party" | "vendor" | "internal";
export type Rights = "redistributable" | "reference_only";
export type Observation = {
  id: string;
  target: string;
  benchmark: string;
  benchmark_version?: string;
  harness?: string;
  axis: "capability" | "cost" | "preference" | "adoption";
  metric: string;
  unit: string;
  ceiling?: number;
  higher_is_better?: boolean;
  value: number;
  n?: number;
  measured_at: string;
  lineage: string;
  provenance: Provenance;
  // Only `valid` (the default) feeds scores. `unverified` (for example an
  // unadjudicated pilot) and `superseded` rows stay as history.
  validity?: "valid" | "unverified" | "superseded";
  superseded_by?: string;
  source: { url: string; publisher: string; rights: Rights; retrieved_at?: string };
};
export type Target = {
  id: string;
  vendor: string;
  model: string;
  effort: string;
  released?: string;
  provider?: string;
  preset?: string;
  values?: Record<string, string>;
};
export type Workload = {
  weights: Record<string, number>;
  cost_metric: string;
  noninferiority_margin: number;
  value_floor: number;
  tie_margin: number;
};
export type Methodology = {
  schema: number;
  provenance: Record<Provenance, number>;
  freshness: { half_life_days: number; provisional_days: number };
  evidence: {
    min_lineages: number;
    min_workload_coverage: number;
    high_confidence_lineages: number;
    high_confidence_max_age_days: number;
    saturation_fraction: number;
    min_spread: number;
    uncertainty_floor: number;
  };
  tasks: Record<string, { benchmarks: string[] }>;
  workloads: Record<string, Workload>;
};
export type Cell = {
  status: "scored" | "insufficient";
  mean?: number;
  uncertainty?: number;
  lineages: number;
  max_age_days?: number;
  confidence?: "high" | "medium" | "low";
};
export type Candidate = {
  preset: string;
  cells: Record<string, Cell>;
  costs: Map<string, number>; // cost group -> value for the workload's metric
};
export type Tiers = {
  flagship?: string;
  tied_with_flagship: string[];
  strong?: string;
  workhorse?: string;
  value?: string;
  compared_tasks: string[];
  notes: string[];
};
export type ProviderPreset = { id: string; is_default?: boolean; values: Record<string, string> };
export type Manifest = {
  id?: string;
  version?: string;
  display?: { vendor?: string };
  configuration_presets?: ProviderPreset[];
  runtime?: {
    managed_profiles?: Record<string, { capabilities?: string[] }>;
    dependencies?: Array<{ id: string; version: string }>;
  };
};
export type RoutingRow = {
  family: string;
  model?: string;
  efforts?: string[];
};
export type QuotaAmpleTier = {
  min_remaining_percent: number;
  comfort_remaining_percent: number;
  auto: RoutingRow[];
};
export type RoutingTier = {
  auto: RoutingRow[];
  allow?: RoutingRow[];
  quota_ample?: QuotaAmpleTier;
};
export type AnalysisRoutingTier = {
  auto: RoutingRow[];
  context_ask?: RoutingRow[];
};
export type RoutingCostEntry = {
  median_tokens?: number | null;
  n?: number;
  serious_recall?: string;
  source?: string;
  field?: {
    purpose?: string;
    median_tokens?: number | null;
    median_minutes?: number | null;
    n?: number;
    source?: string;
  };
};
export type RoutingTable = {
  schema: number;
  evidence: string;
  note?: string;
  providers: Record<
    string,
    {
      high?: RoutingTier;
      routine?: RoutingTier;
      economy?: RoutingTier;
      analysis?: AnalysisRoutingTier;
    }
  >;
  costs: Record<string, RoutingCostEntry>;
};

const DAY_MS = 86_400_000;
const round = (x: number) => Math.round(x * 1000) / 1000;
export const days = (from: string, to: string) => (Date.parse(to) - Date.parse(from)) / DAY_MS;

// Rows measured under one protocol share a group; unit, bound and direction
// are part of the identity so incompatible scales never mix.
export function groupKey(o: Observation): string {
  return [
    o.benchmark,
    o.benchmark_version ?? "",
    o.harness ?? "",
    o.metric,
    o.unit,
    o.ceiling ?? "",
    o.higher_is_better === false ? "lower" : "higher",
  ].join("|");
}

// One row per (target, group, lineage): the most trusted, then the newest.
// Mirrors of a run therefore never influence extrema or weights twice.
export function canonical(obs: Observation[], m: Methodology): Observation[] {
  const best = new Map<string, Observation>();
  for (const o of obs) {
    if ((o.validity ?? "valid") !== "valid") continue;
    const k = `${o.target}#${groupKey(o)}#${o.lineage}`;
    const prev = best.get(k);
    const better =
      !prev ||
      m.provenance[o.provenance] > m.provenance[prev.provenance] ||
      (m.provenance[o.provenance] === m.provenance[prev.provenance] &&
        o.measured_at > prev.measured_at);
    if (better) best.set(k, o);
  }
  return [...best.values()].sort((a, b) => a.id.localeCompare(b.id));
}

function groupBy<T>(xs: T[], key: (x: T) => string): Map<string, T[]> {
  const out = new Map<string, T[]>();
  for (const x of xs) out.set(key(x), [...(out.get(key(x)) ?? []), x]);
  return new Map([...out].sort(([a], [b]) => a.localeCompare(b)));
}

// Normalize canonical capability rows to [0, 1], oriented so higher is
// better. Bounded metrics use the fraction of their ceiling; unbounded ones
// use min-max within the group and need three targets. Saturated or flat
// groups are dropped and reported.
export function normalize(
  rows: Observation[],
  m: Methodology,
): { values: Map<string, number>; dropped: string[] } {
  const values = new Map<string, number>();
  const dropped: string[] = [];
  for (const [k, group] of groupBy(
    rows.filter((o) => o.axis === "capability"),
    groupKey,
  )) {
    const lower = group[0].higher_is_better === false;
    const targets = new Set(group.map((o) => o.target)).size;
    const ceiling = group[0].ceiling;
    if (ceiling !== undefined) {
      const oriented = group.map((o) => (lower ? 1 - o.value / ceiling : o.value / ceiling));
      const hi = Math.max(...oriented);
      const lo = Math.min(...oriented);
      // Saturated means most targets sit near the ceiling, not that one does:
      // a discriminating benchmark may well have a perfect leader.
      const sorted = [...oriented].sort((a, b) => a - b);
      const median = sorted[Math.floor((sorted.length - 1) / 2)];
      if (
        median > m.evidence.saturation_fraction ||
        (targets > 1 && hi - lo < m.evidence.min_spread)
      ) {
        dropped.push(`${k}: saturated or flat`);
        continue;
      }
      group.forEach((o, i) => values.set(o.id, oriented[i]));
      continue;
    }
    const signed = group.map((o) => (lower ? -o.value : o.value));
    const hi = Math.max(...signed);
    const lo = Math.min(...signed);
    if (targets < 3 || hi === lo) {
      dropped.push(`${k}: fewer than 3 targets for relative scale`);
      continue;
    }
    group.forEach((o, i) => values.set(o.id, (signed[i] - lo) / (hi - lo)));
  }
  return { values, dropped };
}

// A lineage contributes one value per task: the mean of its normalized rows.
export function scoreCell(
  rows: Observation[],
  values: Map<string, number>,
  m: Methodology,
  asOf: string,
): Cell {
  const lineages = [
    ...groupBy(
      rows.filter((o) => values.has(o.id)),
      (o) => o.lineage,
    ).values(),
  ].map((ls) => {
    const value = ls.reduce((s, o) => s + (values.get(o.id) as number), 0) / ls.length;
    const age = Math.max(0, Math.min(...ls.map((o) => days(o.measured_at, asOf))));
    const trust = Math.max(...ls.map((o) => m.provenance[o.provenance]));
    return { value, age, weight: trust * 0.5 ** (age / m.freshness.half_life_days) };
  });
  if (lineages.length < m.evidence.min_lineages) {
    return { status: "insufficient", lineages: lineages.length };
  }
  const w = lineages.reduce((s, l) => s + l.weight, 0);
  const mean = lineages.reduce((s, l) => s + l.value * l.weight, 0) / w;
  const variance = lineages.reduce((s, l) => s + l.weight * (l.value - mean) ** 2, 0) / w;
  const uncertainty = Math.max(m.evidence.uncertainty_floor, Math.sqrt(variance / lineages.length));
  const newest = Math.min(...lineages.map((l) => l.age));
  const confidence =
    lineages.length >= m.evidence.high_confidence_lineages &&
    newest <= m.evidence.high_confidence_max_age_days
      ? "high"
      : "medium";
  return {
    status: "scored",
    mean: round(mean),
    uncertainty: round(uncertainty),
    lineages: lineages.length,
    max_age_days: Math.round(newest),
    confidence,
  };
}

function scoreOnTasks(candidates: Candidate[], tasks: string[], wl: Workload): Ranked[] {
  const covered = tasks.reduce((s, t) => s + wl.weights[t], 0);
  return candidates.map((c) => {
    const mean = tasks.reduce((s, t) => s + wl.weights[t] * (c.cells[t].mean as number), 0);
    const variance = tasks.reduce(
      (s, t) => s + wl.weights[t] ** 2 * (c.cells[t].uncertainty as number) ** 2,
      0,
    );
    return { c, mean: mean / covered, uncertainty: Math.sqrt(variance) / covered };
  });
}

// Score every candidate on the same task set: the weighted tasks all of them
// scored. Different task mixes are never ranked against each other.
export function commonScores(candidates: Candidate[], wl: Workload, minCoverage: number) {
  const tasks = Object.keys(wl.weights)
    .filter((t) => wl.weights[t] > 0)
    .filter((t) => candidates.every((c) => c.cells[t]?.status === "scored"))
    .sort();
  const covered = tasks.reduce((s, t) => s + wl.weights[t], 0);
  if (candidates.length === 0 || covered < minCoverage) return { tasks, scores: null };
  return { tasks, scores: scoreOnTasks(candidates, tasks, wl) };
}

// Choose the best common task subset achieving at least `minCoverage` across
// two or more candidates so a single unmeasured preset (for example an alias
// with zero observations) never vetoes every measured preset of that Provider.
// Every ranked candidate is still evaluated on the exact same task set.
function bestComparableCohort(candidates: Candidate[], wl: Workload, minCoverage: number) {
  const weighted = Object.keys(wl.weights)
    .filter((t) => wl.weights[t] > 0)
    .sort();
  let best: { tasks: string[]; covered: number; eligible: Candidate[] } | null = null;
  const totalMasks = 1 << weighted.length;
  for (let mask = 1; mask < totalMasks; mask++) {
    const tasks: string[] = [];
    let covered = 0;
    for (let i = 0; i < weighted.length; i++) {
      if ((mask & (1 << i)) !== 0) {
        tasks.push(weighted[i]);
        covered += wl.weights[weighted[i]];
      }
    }
    if (covered + 1e-9 < minCoverage) continue;
    const eligible = candidates.filter((c) => tasks.every((t) => c.cells[t]?.status === "scored"));
    if (eligible.length < 2) continue;
    const better =
      !best ||
      covered > best.covered + 1e-9 ||
      (Math.abs(covered - best.covered) <= 1e-9 && eligible.length > best.eligible.length) ||
      (Math.abs(covered - best.covered) <= 1e-9 &&
        eligible.length === best.eligible.length &&
        tasks.join(",") < best.tasks.join(","));
    if (better) best = { tasks, covered, eligible };
  }
  return best;
}

// Geometric mean of a/b over the cost groups both were measured in, or null.
export function costRatio(a: Candidate, b: Candidate): number | null {
  const shared = [...a.costs.keys()].filter((g) => b.costs.has(g));
  if (shared.length === 0) return null;
  const log = shared.reduce(
    (s, g) => s + Math.log((a.costs.get(g) as number) / (b.costs.get(g) as number)),
    0,
  );
  return Math.exp(log / shared.length);
}

type Ranked = { c: Candidate; mean: number; uncertainty: number };
// The cheapest candidate must be directly comparable with every other one.
function cheapest(pool: Ranked[]): Ranked | undefined {
  const winners = pool.filter(
    (x) =>
      x.c.costs.size > 0 &&
      pool.every((y) => {
        if (y === x) return true;
        const r = costRatio(x.c, y.c);
        return r !== null && r <= 1;
      }),
  );
  return winners.sort((a, b) => b.mean - a.mean || a.c.preset.localeCompare(b.c.preset))[0];
}

export function tiers(candidates: Candidate[], wl: Workload, minCoverage: number): Tiers {
  if (candidates.length === 0) {
    return {
      tied_with_flagship: [],
      compared_tasks: [],
      notes: ["no admissible executable targets"],
    };
  }
  const cohort = bestComparableCohort(candidates, wl, minCoverage);
  if (!cohort) {
    const solo = candidates.filter((c) => {
      const covered = Object.entries(wl.weights)
        .filter(([t, w]) => w > 0 && c.cells[t]?.status === "scored")
        .reduce((s, [, w]) => s + w, 0);
      return covered + 1e-9 >= minCoverage;
    });
    if (solo.length === 1) {
      const tasks = Object.keys(wl.weights)
        .filter((t) => wl.weights[t] > 0 && solo[0].cells[t]?.status === "scored")
        .sort();
      return {
        tied_with_flagship: [],
        compared_tasks: tasks,
        notes: [`only ${solo[0].preset} is rankable; tiers need two candidates`],
      };
    }
    const { tasks } = commonScores(candidates, wl, minCoverage);
    return {
      tied_with_flagship: [],
      compared_tasks: tasks,
      notes: ["candidates do not share enough scored tasks to be ranked"],
    };
  }
  const scores = scoreOnTasks(cohort.eligible, cohort.tasks, wl);
  const excluded = candidates
    .filter((c) => !cohort.eligible.includes(c))
    .map((c) => c.preset)
    .sort();
  const base: Tiers = { tied_with_flagship: [], compared_tasks: cohort.tasks, notes: [] };
  const conservative = (s: Ranked) => s.mean - s.uncertainty;
  const ranked = [...scores].sort(
    (a, b) => conservative(b) - conservative(a) || a.c.preset.localeCompare(b.c.preset),
  );
  const flagship = ranked[0];
  const gap = (s: Ranked) => conservative(flagship) - conservative(s);
  const tied = ranked.slice(1).filter((s) => gap(s) < wl.tie_margin);
  const strong = ranked.slice(1).find((s) => gap(s) >= wl.tie_margin);
  const workhorse = cheapest(
    scores.filter((s) => s.mean >= flagship.mean - wl.noninferiority_margin),
  );
  const value = cheapest(scores.filter((s) => s.mean >= wl.value_floor));
  const notes: string[] = [];
  if (tied.length)
    notes.push(
      `within the configured tie margin of flagship: ${tied.map((s) => s.c.preset).join(", ")}`,
    );
  if (!workhorse) notes.push(`no comparable ${wl.cost_metric} evidence among non-inferior targets`);
  if (!value)
    notes.push(`no comparable ${wl.cost_metric} evidence among targets above the value floor`);
  if (excluded.length) notes.push(`insufficient task coverage, not ranked: ${excluded.join(", ")}`);
  return {
    ...base,
    flagship: flagship.c.preset,
    tied_with_flagship: tied.map((s) => s.c.preset),
    strong: strong?.c.preset,
    workhorse: workhorse?.c.preset,
    value: value?.c.preset,
    notes,
  };
}

export function recommendation(t: Tiers): { order: string[]; default?: string } {
  const order = [t.flagship, t.strong, t.workhorse, t.value].filter((x): x is string => !!x);
  return { order: [...new Set(order)], default: t.workhorse };
}

export type Inputs = { rows: Observation[]; count: number; digest: string; present: boolean };

// Repository inputs must be redistributable; the local directory may hold
// reference-only rows. The digest covers the exact bytes read.
export function readObservations(dir: string, allowRestricted: boolean): Inputs {
  if (!existsSync(dir)) return { rows: [], count: 0, digest: digest(""), present: false };
  const hash = createHash("sha256");
  const rows: Observation[] = [];
  for (const f of readdirSync(dir)
    .filter((f) => f.endsWith(".jsonl"))
    .sort()) {
    const text = readFileSync(join(dir, f), "utf8");
    hash.update(`${f}\n${text}`);
    for (const line of text.split("\n")) {
      if (!line.trim()) continue;
      const o = JSON.parse(line) as Observation;
      if (!allowRestricted && o.source?.rights !== "redistributable") {
        throw new Error(`${dir}/${f}: ${o.id} is not redistributable; keep it in local state`);
      }
      rows.push(o);
    }
  }
  return { rows, count: rows.length, digest: `sha256:${hash.digest("hex")}`, present: true };
}

const binding = (t: Target) => ({
  id: t.id,
  provider: t.provider,
  preset: t.preset,
  values: sortKeys(t.values ?? {}),
});

export type ConfigDigests = { methodology: string; targets: string };

export function buildCatalog(
  m: Methodology,
  targets: Target[],
  repo: Inputs,
  local: Inputs,
  asOf: string,
  config: ConfigDigests = { methodology: "", targets: "" },
) {
  const all = [...repo.rows, ...local.rows];
  const ids = new Set<string>();
  for (const o of all) {
    if (ids.has(o.id)) throw new Error(`duplicate observation id ${o.id}`);
    ids.add(o.id);
  }
  const known = new Set(targets.map((t) => t.id));
  const unmapped = [
    ...new Set(all.filter((o) => !known.has(o.target)).map((o) => o.target)),
  ].sort();
  // Unmapped targets and evidence measured after the snapshot never shape
  // scales or weights for mapped targets.
  const future = all.filter((o) => o.measured_at > asOf).length;
  const rows = canonical(
    all.filter((o) => known.has(o.target) && o.measured_at <= asOf),
    m,
  );
  const { values, dropped } = normalize(rows, m);
  const taskOf = new Map(
    Object.entries(m.tasks).flatMap(([t, d]) => d.benchmarks.map((b) => [b, t] as const)),
  );
  const scored = targets.map((t) => {
    const mine = rows.filter((o) => o.target === t.id);
    const tasks = Object.fromEntries(
      Object.keys(m.tasks).map((task) => [
        task,
        scoreCell(
          mine.filter((o) => taskOf.get(o.benchmark) === task),
          values,
          m,
          asOf,
        ),
      ]),
    );
    const costGroups = groupBy(
      mine.filter((o) => o.axis === "cost" && o.value > 0),
      (o) => o.metric,
    );
    const cost = Object.fromEntries(
      [...costGroups].map(([metric, os]) => [metric, new Set(os.map(groupKey)).size]),
    );
    const provisional =
      t.released !== undefined && days(t.released, asOf) < m.freshness.provisional_days;
    return { ...t, executable: !!(t.provider && t.preset), provisional, tasks, cost_groups: cost };
  });
  const costOf = (t: Target, metric: string) => {
    const mine = rows.filter(
      (o) => o.target === t.id && o.axis === "cost" && o.metric === metric && o.value > 0,
    );
    // Several lineages in one group (for example repeated runs) average.
    return new Map(
      [...groupBy(mine, groupKey)].map(([g, os]) => [
        g,
        os.reduce((s, o) => s + o.value, 0) / os.length,
      ]),
    );
  };
  const providers = [
    ...new Set(scored.filter((r) => r.executable).map((r) => r.provider as string)),
  ].sort();
  const tierTable: Record<string, Record<string, Tiers>> = {};
  for (const p of providers) {
    tierTable[p] = {};
    for (const [k, wl] of Object.entries(m.workloads)) {
      const mine = scored.filter((r) => r.provider === p && r.executable);
      const pool = mine.filter((r) => !r.provisional);
      const candidates = pool.map((r) => ({
        preset: r.preset as string,
        cells: r.tasks,
        costs: costOf(r, wl.cost_metric),
      }));
      const t = tiers(candidates, wl, m.evidence.min_workload_coverage);
      const provisional = mine.filter((r) => r.provisional).map((r) => r.preset);
      if (provisional.length) t.notes.push(`provisional, not ranked: ${provisional.join(", ")}`);
      tierTable[p][k] = t;
    }
  }
  const recommendations = Object.fromEntries(
    providers.map((p) => [p, recommendation(tierTable[p].session_default)]),
  );
  return {
    schema: 2,
    as_of: asOf,
    inputs: {
      repository: { count: repo.count, digest: repo.digest },
      local: { count: local.count, digest: local.digest },
      canonical_rows: rows.length,
      normalized_capability_rows: values.size,
      excluded_after_snapshot: future,
      ...config,
    },
    bindings: targets.filter((t) => t.provider && t.preset).map(binding),
    dropped_groups: dropped,
    unmapped_targets: unmapped,
    targets: scored,
    tiers: tierTable,
    recommendations,
  };
}

export type Catalog = ReturnType<typeof buildCatalog>;

// Agent-facing summary read on demand through Matrix MCP (`help:"models"`).
// Keep it within 2 KiB; absent role/class bindings are not recommendations.
export function summary(c: Catalog, routing?: RoutingTable): string {
  const lines = [
    "# Model routing summary",
    `Evidence: ${routing?.evidence ?? "unset"}; catalog ${c.as_of}. Confidence: unassessed unless supported by catalog.`,
    "User choice and admission rules prevail. Escalate only on inconclusive evidence or higher risk; never silently upgrade.",
    "Avoid: security_topic_interruptions on security traits; openai for UI design.",
    "Bindings in routine/elevated/critical order; unset = no binding.",
  ];
  const roles = [
    "reviewer",
    "design-reviewer",
    "analyst",
    "context-asker",
    "implementer",
    "explorer",
    "ui-designer",
  ];
  const providers = new Set([
    ...Object.keys(routing?.providers ?? {}),
    ...c.bindings.flatMap((b) => (b.provider ? [b.provider] : [])),
  ]);
  for (const provider of providers) {
    const tiers = routing?.providers[provider] ?? {};
    lines.push(`- ${provider}:`);
    const groups = new Map<string, string[]>();
    for (const role of roles) {
      const rows = (tiers as Record<string, unknown>)[role] as
        | Record<
            string,
            {
              preset?: string;
              model?: string;
              effort?: string;
              auto?: RoutingRow[];
              escalate_to?: string;
              confidence?: string;
            }
          >
        | undefined;
      const label = ["routine", "elevated", "critical"]
        .map((level) => {
          const row = rows?.[level];
          const choice = row?.auto?.[0];
          const binding =
            row?.preset ??
            (row?.model
              ? `${row.model}:${row.effort ?? "default"}`
              : choice
                ? `${choice.model ?? choice.family}:${choice.efforts?.[0] ?? "default"}`
                : "unset");
          return row?.escalate_to ? `${binding}->${row.escalate_to}` : binding;
        })
        .join("/");
      groups.set(label, [...(groups.get(label) ?? []), role]);
    }
    for (const [label, names] of groups) lines.push(`  ${names.join(",")}: ${label}`);
  }
  const text = lines.join("\n") + "\n";
  if (Buffer.byteLength(text) > 2048) throw new Error("model routing summary exceeds 2048 bytes");
  return text;
}

// Mirror `selection.rs::family` and `routing.rs::model`/`effort` so the audit
// checks routing rows with the exact matching rules the Controller enforces.
function reviewerFamily(model: string): string | null {
  const base = model.includes("[") ? model.slice(0, model.indexOf("[")) : model;
  if (base === "opus" || base.startsWith("claude-opus-")) return "opus";
  if (base === "fable" || base.startsWith("claude-fable-")) return "fable";
  if (base.startsWith("gpt-") && base.endsWith("-astra")) return "astra";
  if (base.startsWith("gpt-") && base.endsWith("-sol")) return "sol";
  if (base.startsWith("gemini-") && base.endsWith("-neon")) return "gemini-neon";
  if (base === "gemini-helium" || (base.startsWith("gemini-") && base.endsWith("-helium"))) {
    return "gemini-helium";
  }
  if (base.startsWith("gemini-") && base.endsWith("-hydrogen")) return "gemini-hydrogen";
  return null;
}

function presetModel(preset: ProviderPreset): string | null {
  const raw = preset.values.model;
  if (!raw) return null;
  return raw.includes("[") ? raw.slice(0, raw.indexOf("[")) : raw;
}

function analysisFamily(model: string): string | null {
  const reviewer = reviewerFamily(model);
  if (reviewer) return reviewer;
  const base = model.includes("[") ? model.slice(0, model.indexOf("[")) : model;
  if (base === "sonnet" || base.startsWith("claude-sonnet-")) return "sonnet";
  if (base.startsWith("gpt-") && base.endsWith("-luna")) return "luna";
  if (base.startsWith("deepseek-")) return "deepseek";
  if (base.startsWith("grok-")) return "grok";
  return null;
}

function presetEffort(preset: ProviderPreset): string {
  return (
    preset.values.reasoning_effort ??
    preset.values.effort ??
    preset.values.thought_level ??
    "default"
  );
}

function routingRowMatches(
  row: RoutingRow,
  preset: ProviderPreset,
  familyOf: (model: string) => string | null = reviewerFamily,
): boolean {
  const model = presetModel(preset);
  if (!model) return false;
  if (familyOf(model) !== row.family) return false;
  if (row.model && row.model !== model) return false;
  if (row.efforts?.length && !row.efforts.includes(presetEffort(preset))) return false;
  return true;
}

export function auditRouting(
  routing: RoutingTable,
  manifests: Record<string, Manifest>,
  asOf: string,
  fieldSnapshots: string[] = [],
  options: { maxEvidenceAgeDays?: number; maxFieldAgeDays?: number } = {},
): string[] {
  const findings: string[] = [];
  const maxEvidenceAge = options.maxEvidenceAgeDays ?? 30;
  const maxFieldAge = options.maxFieldAgeDays ?? 14;
  if (routing.schema !== 1) {
    findings.push(`routing.json: unsupported schema ${routing.schema}`);
    return findings;
  }
  const age = Math.round(days(routing.evidence, asOf));
  if (!Number.isFinite(age)) {
    findings.push(`routing.json: invalid evidence date ${routing.evidence}`);
  } else if (age > maxEvidenceAge) {
    findings.push(`routing.json evidence is ${age} days old (${routing.evidence})`);
  }
  for (const [provider, tiersByLevel] of Object.entries(routing.providers).sort(([a], [b]) =>
    a.localeCompare(b),
  )) {
    const presets = manifests[provider]?.configuration_presets ?? [];
    if (presets.length === 0) {
      findings.push(`routing.json/${provider}: provider has no signed presets`);
      continue;
    }
    const levels: Array<[string, RoutingTier | undefined]> = [
      ["high", tiersByLevel.high],
      ["routine", tiersByLevel.routine],
      ["economy", tiersByLevel.economy],
    ];
    for (const [level, tier] of levels) {
      if (!tier) continue;
      if (tier.quota_ample) {
        const qa = tier.quota_ample;
        if (
          !(qa.min_remaining_percent >= 0 && qa.min_remaining_percent <= 100) ||
          !(
            qa.comfort_remaining_percent >= qa.min_remaining_percent &&
            qa.comfort_remaining_percent <= 100
          )
        ) {
          findings.push(
            `routing.json/${provider}.${level}.quota_ample: invalid thresholds (${qa.min_remaining_percent}, ${qa.comfort_remaining_percent})`,
          );
        }
      }
      for (const [kind, rows] of [
        ["auto", tier.auto ?? []],
        ["allow", tier.allow ?? []],
        ["quota_ample.auto", tier.quota_ample?.auto ?? []],
      ] as const) {
        for (const row of rows) {
          if (!presets.some((preset) => routingRowMatches(row, preset))) {
            const label = [
              row.family,
              row.model ? `model=${row.model}` : null,
              row.efforts?.length ? `efforts=${row.efforts.join("|")}` : null,
            ]
              .filter(Boolean)
              .join(" ");
            findings.push(
              `routing.json/${provider}.${level}.${kind}: row (${label}) matches no signed preset`,
            );
          }
        }
      }
    }
    if (tiersByLevel.analysis) {
      for (const [kind, rows] of [
        ["auto", tiersByLevel.analysis.auto ?? []],
        ["context_ask", tiersByLevel.analysis.context_ask ?? []],
      ] as const) {
        for (const row of rows) {
          if (!presets.some((preset) => routingRowMatches(row, preset, analysisFamily))) {
            const label = [
              row.family,
              row.model ? `model=${row.model}` : null,
              row.efforts?.length ? `efforts=${row.efforts.join("|")}` : null,
            ]
              .filter(Boolean)
              .join(" ");
            findings.push(
              `routing.json/${provider}.analysis.${kind}: row (${label}) matches no signed preset`,
            );
          }
        }
      }
    }
  }
  const dates = fieldSnapshots
    .map((name) => /^(\d{4}-\d{2}-\d{2})\.json$/.exec(basename(name))?.[1])
    .filter((d): d is string => !!d)
    .sort();
  const latestField = dates.at(-1);
  if (dates.length > 1) {
    const stale = dates.slice(0, -1).map((d) => `${d}.json`);
    findings.push(
      `models/field: keep only the latest cost snapshot (${latestField}.json); remove older snapshots: ${stale.join(", ")}`,
    );
  }
  if (latestField) {
    const fieldAge = Math.round(days(latestField, asOf));
    if (fieldAge > maxFieldAge) {
      findings.push(
        `models/field: latest cost snapshot (${latestField}) is ${fieldAge} days old; refresh with field.ts`,
      );
    }
    if (Number.isFinite(Date.parse(routing.evidence)) && latestField > routing.evidence) {
      findings.push(
        `routing.json evidence (${routing.evidence}) is older than latest field snapshot (${latestField})`,
      );
    }
  }
  const snapshotSet = new Set(fieldSnapshots.map((name) => basename(name)));
  for (const [target, entry] of Object.entries(routing.costs).sort(([a], [b]) =>
    a.localeCompare(b),
  )) {
    const source = entry.field?.source;
    if (!source) continue;
    const ref = /models\/field\/([^\s)]+\.json)/.exec(source)?.[1];
    if (ref && snapshotSet.size > 0 && !snapshotSet.has(ref)) {
      findings.push(`routing.json/costs/${target}: referenced field snapshot ${ref} is missing`);
    }
  }
  return findings;
}

export function audit(
  c: Catalog,
  targets: Target[],
  manifests: Record<string, Manifest>,
  current: { repository: string; local: string | null } & Partial<ConfigDigests>,
  asOf: string,
  provisionalDays = 14,
  routingCheck?: { routing: RoutingTable; fieldSnapshots?: string[] },
): string[] {
  const findings: string[] = [];
  const age = Math.round(days(c.as_of, asOf));
  if (age > 30) findings.push(`catalog is ${age} days old`);
  for (const key of ["methodology", "targets"] as const) {
    if (current[key] !== undefined && current[key] !== c.inputs[key]) {
      findings.push(`${key}.toml changed since the catalog was generated`);
    }
  }
  const matured = c.targets
    .filter((t) => t.provisional && t.released && days(t.released, asOf) >= provisionalDays)
    .map((t) => t.id);
  if (matured.length) findings.push(`provisional window ended for ${matured.join(", ")}; refresh`);
  if (current.repository !== c.inputs.repository.digest) {
    findings.push("repository observations changed since the catalog was generated");
  }
  if (current.local === null)
    findings.push("local reference-only observations unavailable; local inputs not verified");
  else if (current.local !== c.inputs.local.digest)
    findings.push("local observations differ from the catalog's inputs");
  const now = JSON.stringify(targets.filter((t) => t.provider && t.preset).map(binding));
  if (now !== JSON.stringify(c.bindings ?? []))
    findings.push("targets.toml bindings changed since the catalog was generated");
  const providers = [
    ...new Set([
      ...Object.keys(manifests),
      ...targets.flatMap((t) => (t.provider ? [t.provider] : [])),
    ]),
  ].sort();
  for (const p of providers) {
    const presets = manifests[p]?.configuration_presets ?? [];
    const mine = targets.filter((t) => t.provider === p);
    for (const pr of presets) {
      const t = mine.find((t) => t.preset === pr.id);
      if (!t) findings.push(`${p}/${pr.id}: signed preset has no evaluation target`);
      else if (JSON.stringify(sortKeys(t.values ?? {})) !== JSON.stringify(sortKeys(pr.values))) {
        findings.push(`${p}/${pr.id}: target values differ from the signed preset`);
      }
    }
    for (const t of mine) {
      if (!presets.some((pr) => pr.id === t.preset))
        findings.push(`${p}/${t.preset}: target has no signed preset`);
    }
    const rec = c.recommendations[p];
    if (!rec || rec.order.length === 0) continue;
    const leading = presets.slice(0, rec.order.length).map((pr) => pr.id);
    if (JSON.stringify(leading) !== JSON.stringify(rec.order)) {
      findings.push(
        `${p}: evidence order ${rec.order.join(" > ")} differs from signed leading cards ${leading.join(" > ")}`,
      );
    }
    const signedDefault = presets.find((pr) => pr.is_default)?.id;
    if (rec.default && rec.default !== signedDefault) {
      findings.push(
        `${p}: evidence default ${rec.default} differs from signed default ${signedDefault ?? "none"}`,
      );
    }
  }
  if (routingCheck) {
    findings.push(
      ...auditRouting(routingCheck.routing, manifests, asOf, routingCheck.fieldSnapshots ?? []),
    );
  }
  return findings;
}

const sortKeys = (o: Record<string, string>) =>
  Object.fromEntries(Object.entries(o).sort(([a], [b]) => a.localeCompare(b)));

export type ModelFacts = {
  models: Record<
    string,
    {
      vendor: string;
      family: string;
      generation: number | null;
      offered_by: Record<string, unknown>;
    }
  >;
  aliases: Record<string, string>;
};

export function auditFacts(
  facts: ModelFacts,
  manifests: Record<string, Manifest>,
  cards: Record<string, string>,
  routing: unknown,
  defaults: string,
  skills: Record<string, string>,
  field: { provider: string; target: string; n: number }[],
): { findings: string[]; warnings: string[] } {
  const findings: string[] = [];
  const warnings: string[] = [];
  const ids = new Set(Object.keys(facts.models));
  const namedModels =
    /\b(?:gpt-\d|claude-(?:opus|sonnet|fable)-\d|gemini-\d|grok-\d|deepseek-v\d|kimi-k\d)[\w.-]*/gi;
  const presets = Object.entries(manifests).flatMap(([provider, manifest]) =>
    (manifest.configuration_presets ?? []).map((preset) => ({
      provider,
      preset,
      model: facts.aliases[`${provider}/${preset.id}`] ?? presetModel(preset) ?? "",
    })),
  );
  const rows: { provider?: string; row: RoutingRow }[] = [];
  function walk(value: unknown, provider?: string) {
    if (!value || typeof value !== "object") return;
    const row = value as RoutingRow;
    if (typeof row.model === "string" && !ids.has(row.model))
      findings.push(`routing: unknown model ${row.model}`);
    if (typeof row.family === "string") rows.push({ provider, row });
    for (const [key, child] of Object.entries(value))
      walk(child, key in manifests ? key : provider);
  }
  walk(routing);
  for (const { provider, preset, model } of presets) {
    const key = `${provider}/${preset.id}`;
    const fact = facts.models[model];
    if (!fact) {
      findings.push(`${key}: missing model facts (${model})`);
      continue;
    }
    if (
      fact.generation !== null &&
      Object.values(facts.models).some(
        (other) =>
          other.family === fact.family &&
          other.vendor === fact.vendor &&
          other.generation !== null &&
          other.generation > fact.generation! &&
          Object.keys(other.offered_by).length,
      )
    )
      warnings.push(`${key}: older generation`);
    const vendor = manifests[provider]?.display?.vendor?.toLowerCase();
    if (
      vendor &&
      vendor !== fact.vendor &&
      Object.entries(manifests).some(
        ([p, m]) => p !== provider && m.display?.vendor?.toLowerCase() === fact.vendor,
      )
    )
      warnings.push(`${key}: cross-vendor resale`);
    const effort = presetEffort(preset);
    if (
      !rows.some(
        ({ provider: owner, row }) =>
          (!owner || owner === provider) &&
          row.family === fact.family &&
          (!row.model || row.model === model) &&
          (!row.efforts || row.efforts.includes(effort)),
      )
    )
      warnings.push(`${key}: unused routing effort`);
    if (
      !field.some(
        (row) =>
          row.provider === provider &&
          [`${model}:${effort}`, `${presetModel(preset)}:${effort}`].includes(row.target) &&
          row.n > 0,
      )
    )
      warnings.push(`${key}: zero use in latest field snapshot`);
  }
  for (const [role, card] of Object.entries(cards)) {
    const tokens = new Set(card.match(/[\w.\-]+/g) ?? []);
    for (const id of new Set([
      ...ids,
      ...presets.map(({ preset }) => preset.id),
      ...(card.match(namedModels) ?? []),
    ])) {
      if (tokens.has(id)) findings.push(`${role}: card names model or preset ${id}`);
    }
  }
  for (const block of defaults.matchAll(/impl Default for \w+ \{([\s\S]*?)(?=\n\})/g)) {
    for (const match of block[1].matchAll(
      /(?:c|candidate)\("([^"]+)",\s*"([^"]+)",\s*"([^"]+)"\)/g,
    )) {
      if (
        !Object.values(facts.models).some(
          (fact) => fact.family === match[2] && match[1] in fact.offered_by,
        )
      )
        findings.push(`Skill Config: unknown model family ${match[1]}/${match[2]}`);
    }
  }
  for (const [path, body] of Object.entries(skills)) {
    for (const id of body.match(namedModels) ?? []) {
      if (!ids.has(id.replace(/\.$/, ""))) findings.push(`${path}: unknown model ${id}`);
    }
  }
  return { findings, warnings };
}

function readSkillBodies(dir: string): Record<string, string> {
  if (!existsSync(dir)) return {};
  return Object.fromEntries(
    readdirSync(dir, { recursive: true, encoding: "utf8" })
      .filter((name) => name.endsWith("/SKILL.md"))
      .map((name) => [join(dir, name), readFileSync(join(dir, name), "utf8")]),
  );
}

export function digest(text: string): string {
  return `sha256:${createHash("sha256").update(text).digest("hex")}`;
}

export function agentManifests(pluginsDir = "plugins"): Record<string, Manifest> {
  const out: Record<string, Manifest> = {};
  if (!existsSync(pluginsDir)) return out;
  for (const id of readdirSync(pluginsDir).sort()) {
    const path = join(pluginsDir, id, "provider.json");
    if (!existsSync(path)) continue;
    const manifest = JSON.parse(readFileSync(path, "utf8")) as Manifest;
    if (manifest.configuration_presets?.length) out[id] = manifest;
  }
  return out;
}

export function fieldSnapshotFiles(modelsRoot = "models"): string[] {
  const dir = join(modelsRoot, "field");
  if (!existsSync(dir)) return [];
  return readdirSync(dir)
    .filter((name) => name.endsWith(".json"))
    .sort();
}

function main(argv: string[]) {
  const arg = (name: string) => {
    const i = argv.indexOf(name);
    return i >= 0 ? argv[i + 1] : undefined;
  };
  const root = arg("--models") ?? "models";
  const pluginsDir = arg("--plugins") ?? "plugins";
  const asOf = arg("--as-of") ?? new Date().toISOString().slice(0, 10);
  const state = process.env.XDG_STATE_HOME ?? join(process.env.HOME ?? "", ".local/state");
  const defaultMatrixLocalDir = join(state, "matrix/model-intel/observations");
  const defaultLegacyLocalDir = join(state, "cowboy/model-intel/observations");
  const localDir =
    arg("--local-observations") ??
    (existsSync(defaultMatrixLocalDir) ? defaultMatrixLocalDir : defaultLegacyLocalDir);
  const methodologyText = readFileSync(join(root, "methodology.toml"), "utf8");
  const targetsText = readFileSync(join(root, "targets.toml"), "utf8");
  const config = { methodology: digest(methodologyText), targets: digest(targetsText) };
  const m = Bun.TOML.parse(methodologyText) as unknown as Methodology;
  const targets = (Bun.TOML.parse(targetsText) as { targets: Target[] }).targets;
  const repositoryOnly = argv.includes("--repository-only");
  const repo = readObservations(join(root, "observations"), false);
  const empty: Inputs = { rows: [], count: 0, digest: digest(""), present: false };
  const local =
    repositoryOnly && !argv.includes("--audit") ? empty : readObservations(localDir, true);
  if (argv.includes("--audit")) {
    const committed = join(root, "catalog.json");
    const routingPath = join(root, "routing.json");
    const routingCheck = existsSync(routingPath)
      ? {
          routing: JSON.parse(readFileSync(routingPath, "utf8")) as RoutingTable,
          fieldSnapshots: fieldSnapshotFiles(root),
        }
      : undefined;
    const findings = existsSync(committed)
      ? audit(
          JSON.parse(readFileSync(committed, "utf8")) as Catalog,
          targets,
          agentManifests(pluginsDir),
          { repository: repo.digest, local: local.present ? local.digest : null, ...config },
          asOf,
          m.freshness.provisional_days,
          routingCheck,
        )
      : ["no committed models/catalog.json"];
    const factsPath = join(root, "models.json");
    const latest = fieldSnapshotFiles(root).at(-1);
    const cardDir = join(root, "agents");
    const matrixSkillsDir = "src/matrix_skills_catalog";
    const legacySkillsDir = "src/cowboy_skills_catalog";
    const result = auditFacts(
      JSON.parse(readFileSync(factsPath, "utf8")),
      agentManifests(pluginsDir),
      Object.fromEntries(
        readdirSync(cardDir)
          .filter((name) => name.endsWith(".json"))
          .map((name) => [name, readFileSync(join(cardDir, name), "utf8")]),
      ),
      routingCheck?.routing,
      readFileSync("components/store/src/store/preferences/skills.rs", "utf8"),
      {
        ...readSkillBodies(".agents/skills"),
        ...(existsSync(matrixSkillsDir) ? readSkillBodies(matrixSkillsDir) : {}),
        ...(existsSync(legacySkillsDir) ? readSkillBodies(legacySkillsDir) : {}),
      },
      latest ? JSON.parse(readFileSync(join(root, "field", latest), "utf8")).groups : [],
    );
    // Evidence freshness and benchmark coverage are refresh signals, not
    // repository-integrity failures. The periodic audit still reports them.
    console.log(
      JSON.stringify(
        { as_of: asOf, findings: result.findings, warnings: [...findings, ...result.warnings] },
        null,
        2,
      ),
    );
    if (argv.includes("--strict") && result.findings.length) process.exit(1);
    return;
  }
  // Refuse to replace the published catalog from a partial input set.
  const fail = (message: string) => {
    console.error(message);
    process.exit(2);
  };
  if (!repo.present || repo.count === 0)
    fail(`no repository observations under ${root}/observations`);
  if (!repositoryOnly && local.count === 0) {
    fail(
      `no local observations at ${localDir}; pass --repository-only to score repository rows alone`,
    );
  }
  const committed = join(root, "catalog.json");
  if (existsSync(committed) && !argv.includes("--allow-input-reduction")) {
    const previous = (JSON.parse(readFileSync(committed, "utf8")) as Catalog).inputs;
    const reduced =
      repo.count < previous.repository.count ||
      (!repositoryOnly && local.count < previous.local.count);
    if (reduced)
      fail(
        "fewer observations than the committed catalog; pass --allow-input-reduction if intended",
      );
  }
  const catalog = buildCatalog(m, targets, repo, local, asOf, config);
  const text = `${JSON.stringify(catalog, null, 2)}\n`;
  writeFileSync(join(root, "catalog.json"), text);
  const routingPath = join(root, "routing.json");
  const routing = existsSync(routingPath)
    ? (JSON.parse(readFileSync(routingPath, "utf8")) as RoutingTable)
    : undefined;
  writeFileSync(join(root, "summary.md"), summary(catalog, routing));
  console.log(
    JSON.stringify({
      catalog: digest(text),
      inputs: catalog.inputs,
      dropped: catalog.dropped_groups.length,
      unmapped: catalog.unmapped_targets,
    }),
  );
}

if (import.meta.main) main(process.argv.slice(2));
