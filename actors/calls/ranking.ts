import {
  decodeOrdered,
  type T_Preferences,
  type T_Presets,
  type T_Names,
  decodeRanked,
  decodeRoutes,
  Refusal,
  type T_Binding,
  type T_Rank,
  type T_Routing,
  type T_Tier,
} from "./contract.generated.ts";

// These ranks compare already eligible bindings. No effort grants are inferred.
function strength(effort: string): number {
  const order = ["low", "medium", "high", "xhigh", "max", "ultra", "persistent"];
  return order.indexOf(effort === "default" ? "medium" : effort) + 1;
}

function escalation(from: T_Binding, to: T_Binding): number {
  if (from.family !== to.family) return 8;
  const next = strength(to.effort);
  return next > strength(from.effort) ? next : Infinity;
}

export function rank(input: T_Rank): ReturnType<typeof decodeRanked> {
  const pool = input.pool.map((item, index) => ({
    item,
    index,
    own: Number(!input.delegation && item.own),
    priority: input.delegation ? item.target : (item.priority ?? Infinity),
    preference: input.delegation ? (item.preference ?? Infinity) : 0,
    step: input.previous !== undefined ? escalation(input.previous, item) : 0,
  }));
  pool.sort((a, b) => {
    if (a.own !== b.own) return a.own - b.own;
    if (a.priority !== b.priority) return a.priority - b.priority;
    if (a.item.target !== b.item.target) return a.item.target - b.item.target;
    return a.preference === b.preference ? 0 : a.preference - b.preference;
  });
  const seen = new Set<string>();
  const choices = pool.filter(({ item, step }) => {
    const key = JSON.stringify([item.provider, item.preset]);
    if (seen.has(key)) return false;
    seen.add(key);
    return step !== Infinity;
  });
  choices.sort((a, b) => a.step - b.step);
  const first = choices[0];
  let next = null;
  let best = Infinity;
  if (first !== undefined) {
    for (const candidate of choices.slice(1)) {
      const value = escalation(first.item, candidate.item);
      if (value < best) {
        best = value;
        next = candidate.index;
      }
    }
  }
  return decodeRanked({
    tag: input.tag,
    order: choices.map((c) => c.index),
    binding: first?.index ?? null,
    escalate_to: next,
  });
}

function selected(tier: T_Tier) {
  if (tier.choice === undefined) return tier.priority === undefined ? null : new Refusal();
  const item = tier.pool.find((p) => p.preset === tier.choice);
  return item !== undefined
    ? { preset: item.preset, cost: item.cost ?? "unknown", priority: tier.priority ?? 6 }
    : new Refusal();
}

function legacy(pool: T_Presets, order: T_Names, standard: boolean) {
  const effort = standard
    ? ["medium", "default", "high", "xhigh", "max"]
    : ["max", "xhigh", "high", "default", "medium"];
  const families = new Map<string, number>();
  for (const [i, family] of order.entries()) if (!families.has(family)) families.set(family, i);
  const rows = [];
  for (const [index, item] of pool.entries()) {
    const family = families.get(item.family);
    if (family === undefined) continue;
    const strength = effort.indexOf(item.effort);
    rows.push({ index, item, family, effort: strength < 0 ? 5 : strength });
  }
  return rows.sort((a, b) => (a.family === b.family ? a.effort - b.effort : a.family - b.family));
}

// Choose which preferences Operations should match, never which models are allowed.
export function preferences(input: T_Preferences): ReturnType<typeof decodeOrdered> {
  const { purpose, complexity } = input;
  if (purpose === "analysis" || purpose === "delegation") {
    const strategy =
      purpose === "analysis"
        ? "analysis"
        : complexity === "simple" || complexity === "complex"
          ? complexity
          : "standard";
    return decodeOrdered({ tag: input.tag, strategy, order: input.pool.map((_, i) => i) });
  }
  const strategy =
    !input.high && input.conserve
      ? "conserve"
      : purpose === "design_review"
        ? "design"
        : input.high
          ? "high"
          : "routine";
  const order = legacy(input.pool, input.families, !input.high && input.standard).map(
    (row) => row.index,
  );
  return decodeOrdered({ tag: input.tag, strategy, order });
}

// The host supplies the scoped Operations pick for each purpose. Skill
// alternatives use strongest-first ordering, legacy economy uses standard.
export function routing(input: T_Routing): ReturnType<typeof decodeRoutes> {
  const { routine, high, design, design_high, analysis, context_ask } = input;
  const rows = legacy(routine.pool, input.families, input.standard).filter(
    (row) => row.item.preset !== routine.choice,
  );
  return decodeRoutes({
    tag: input.tag,
    ...(input.evidence === undefined ? {} : { evidence: input.evidence }),
    quota_mode: input.conserve ? "conserve" : "normal",
    routine: selected(routine),
    high: selected(high),
    design: selected(design),
    design_high: selected(design_high),
    automatic: selected(analysis),
    context_ask: selected(context_ask),
    cheaper: rows.map(({ item }) => ({ preset: item.preset, cost: item.cost ?? "unknown" })),
  });
}
