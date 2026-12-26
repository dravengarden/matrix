import {
  makeRevision,
  Refusal,
  type T_Command,
  type T_Ids,
  type T_State,
  type T_Values,
} from "./contract.generated";

function unique(ids: T_Ids | undefined): boolean {
  return ids === undefined || new Set(ids).size === ids.length;
}

function valid(values: T_Values): boolean {
  const identities = new Set<string>();
  for (const row of values.usage_windows ?? []) {
    const identity = /^(idn-[0123456789abcdefghjkmnpqrstvwxyz]{8})::[^:]+::(?:5h::W|W::5h)$/.exec(row)?.[1];
    if (identity === undefined || identities.has(identity)) return false;
    identities.add(identity);
  }
  return unique(values.machine_order) && unique(values.usage_order) && unique(values.usage_top_bar_hidden);
}

// An absent document has all four defaults. Older documents may omit fields.
export function step(state: T_State | null, input: T_Command): T_State | Refusal {
  if (
    input.expected_revision !== (state?.revision ?? 0) ||
    Object.keys(input.changes).length === 0 ||
    !valid(input.changes) ||
    (state !== null && !valid(state.values))
  ) return new Refusal();
  const revision = makeRevision(input.expected_revision + 1);
  if (revision instanceof Refusal) return revision;
  const current = state?.values ?? {
    usage_order: [], machine_order: [], usage_windows: [], usage_top_bar_hidden: [],
  };
  return { scope: "about", revision, values: { ...current, ...input.changes } };
}
