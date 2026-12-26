import {
  decodeCounts,
  makeNum,
  makeTake,
  Refusal,
  type T_Answer,
  type T_Card,
  type T_Cause,
  type T_Command,
  type T_Delta,
  type T_Fact,
  type T_Field,
  type T_Filters,
  type T_Label,
  type T_Projection,
  type T_Snapshot,
} from "./contract.generated.ts";

const fields: readonly T_Field[] = ["ref", "kind", "name", "summary", "state", "rev"];

// Rust orders UTF-8 strings by scalar value. UTF-16 order puts supplementary
// characters before the upper end of the BMP.
function compare(a: string, b: string): number {
  let i = 0;
  while (i < a.length && i < b.length) {
    const x = a.codePointAt(i) ?? 0;
    const y = b.codePointAt(i) ?? 0;
    if (x !== y) return x - y;
    i += x > 65535 ? 2 : 1;
  }
  return a.length - b.length;
}

function valid(filters: T_Filters): boolean {
  if (new Set(filters.map((f) => f.field)).size !== filters.length) return false;
  return filters.every((f) => {
    const bounds = f.gte !== undefined || f.lte !== undefined;
    const count =
      Number(bounds) +
      Number(f.values !== undefined) +
      Number(f.not !== undefined) +
      Number(f.prefix !== undefined);
    return count === 1 && f.values?.length !== 0 && f.prefix !== "";
  });
}

function matches(card: T_Card, filters: T_Filters): boolean {
  return filters.every((f) => {
    const v = card[f.field];
    if (f.values !== undefined) return f.values.includes(v);
    if (f.not !== undefined) return v !== f.not;
    if (f.prefix !== undefined) return v.startsWith(f.prefix);
    return (
      (f.gte === undefined || compare(v, f.gte) >= 0) &&
      (f.lte === undefined || compare(v, f.lte) <= 0)
    );
  });
}

function index(snapshot: T_Snapshot, query: T_Fact) {
  // Build links after replacement so duplicates leave no old reverse edges.
  const cards = new Map(snapshot.cards.map((card) => [card.ref, card]));
  const link = query.link;
  const targets = new Set<T_Label>();
  if (link !== undefined) {
    for (const card of cards.values())
      if (card.kind === link.rel && matches(card, link.filters)) targets.add(card.ref);
  }
  const ids = new Set<T_Label>();
  for (const card of cards.values()) {
    if (card.kind !== query.kind || !matches(card, query.filters)) continue;
    if (link === undefined || card.links.some((ref) => targets.has(ref))) ids.add(card.ref);
  }
  return {
    cards,
    ids,
    deleted: new Set(snapshot.tombstones),
    evidence: new Map(snapshot.evidence.map((row) => [row.ref, row])),
  };
}

type Index = ReturnType<typeof index>;

function refine(side: Index) {
  const counts = new Map<T_Label, number>();
  for (const card of side.cards.values())
    if (side.ids.has(card.ref)) counts.set(card.state, (counts.get(card.state) ?? 0) + 1);
  return decodeCounts(
    [...counts]
      .sort(([a, x], [b, y]) => (x === y ? compare(a, b) : y - x))
      .slice(0, 5)
      .map(([state, count]) => ({ state, count })),
  );
}

function project(card: T_Card, keys: readonly T_Field[]): T_Projection {
  // Rev is always present. Overwriting it preserves its original key position.
  return { ...Object.fromEntries(keys.map((field) => [field, card[field]])), rev: card.rev };
}

function cause(live: Index, id: T_Label): T_Cause {
  const row = live.evidence.get(id);
  if (row?.external_unavailability === true) return "external_unavailability";
  if (row?.policy_narrowing === true) return "policy_narrowing";
  if (row?.runtime_override === true) return "runtime_override";
  if (row?.pending_activation === true) return "pending_activation";
  return "definition_drift";
}

function difference(
  a: Index,
  b: Index,
  live: Index | undefined,
  id: T_Label,
  keys: readonly T_Field[],
): T_Delta | undefined {
  const x = a.cards.get(id);
  const y = b.cards.get(id);
  const reason = live === undefined ? {} : { cause: cause(live, id) };
  if (x === undefined) {
    if (y === undefined || !a.deleted.has(id)) return undefined;
    return { ref: id, change: "added", left: null, right: project(y, keys), ...reason };
  }
  if (y === undefined) {
    if (!b.deleted.has(id)) return undefined;
    return { ref: id, change: "removed", left: project(x, keys), right: null, ...reason };
  }
  if (keys.every((key) => x[key] === y[key])) return undefined;
  // serde_json with preserve_order uses swap_remove. Remove equal fields
  // in the original iteration order, retaining both revisions.
  const kept = [...keys];
  for (const key of keys) {
    if (key === "rev" || x[key] !== y[key]) continue;
    const i = kept.indexOf(key);
    const last = kept.pop();
    if (last !== undefined && i < kept.length) kept[i] = last;
  }
  return { ref: id, change: "changed", left: project(x, kept), right: project(y, kept), ...reason };
}

function size(item: T_Delta | T_Projection): number {
  return new TextEncoder().encode(JSON.stringify(item)).length;
}

function page<T extends T_Delta | T_Projection>(rows: readonly T[], query: T_Fact, find: boolean) {
  const candidates = rows.slice(query.start, query.start + query.take);
  let count = 0;
  let bytes = 2;
  for (const row of candidates) {
    const length = size(row);
    if (find && length > 320) return "query_too_expensive" as const;
    if (bytes + length > 7168) {
      if (count === 0) return "query_too_expensive" as const;
      break;
    }
    bytes += length + Number(count > 0);
    count++;
  }
  const end = query.start + count;
  const total = makeNum(rows.length);
  const take = makeTake(end < rows.length ? count : query.take);
  const next = makeNum(end);
  if (total instanceof Refusal || take instanceof Refusal || next instanceof Refusal)
    return new Refusal();
  return { total, ...(end < rows.length ? { next } : {}), take, items: candidates.slice(0, count) };
}

export function view(command: T_Command): T_Answer | Refusal {
  const query = command.facts[0];
  if (
    query === undefined ||
    !valid(query.filters) ||
    (query.link !== undefined && !valid(query.link.filters)) ||
    query.select?.length === 0 ||
    new Set(query.select).size !== (query.select?.length ?? 0)
  )
    return new Refusal();
  const keys = [...new Set<T_Field>(["ref", "rev", ...(query.select ?? fields)])];
  const left = index(query.left, query);
  if (query.diff === undefined) {
    const rows = [...left.cards.values()]
      .filter((row) => left.ids.has(row.ref))
      .sort((a, b) => compare(a.ref, b.ref))
      .map((row) => project(row, keys));
    const result = page(rows, query, true);
    if (result instanceof Refusal) return result;
    if (result === "query_too_expensive") return { tag: result };
    const counts = refine(left);
    if (counts instanceof Refusal) return counts;
    return { tag: "find", ...(left.cards.size === 0 ? {} : { refine: counts }), ...result };
  }
  const right = index(query.diff.right, query);
  const live =
    query.diff.pair === "accepted_live"
      ? right
      : query.diff.pair === "live_accepted"
        ? left
        : undefined;
  const changes = [];
  for (const id of [...new Set([...left.ids, ...right.ids])].sort(compare)) {
    const delta = difference(left, right, live, id, keys);
    if (delta !== undefined) changes.push(delta);
  }
  const result = page(changes, query, false);
  if (result instanceof Refusal) return result;
  if (result === "query_too_expensive") return { tag: result };
  return { tag: "diff", ...result };
}
