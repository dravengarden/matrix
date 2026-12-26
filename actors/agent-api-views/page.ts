import type { T_Predicate, T_Query, T_Row, T_Rows } from "./contract.generated";
import { index, bytes } from "./schema";

// Rust orders UTF-8 strings by scalar value. JS defaults to UTF-16 units.
export function compare(a: string, b: string): number {
  const right = b[Symbol.iterator]();
  for (const c of a) {
    const next = right.next();
    if (next.done === true) return 1;
    if (c !== next.value) return (c.codePointAt(0) ?? 0) - (next.value.codePointAt(0) ?? 0);
  }
  return right.next().done === true ? 0 : -1;
}
function field(row: T_Row, name: string): string | undefined {
  switch (name) {
    case "ref":
      return row.ref;
    case "rev":
      return row.rev;
    case "name":
      return row.name;
    case "summary":
      return row.summary;
    case "state":
      return row.state;
    case "kind":
      return row.kind;
    default:
      return undefined;
  }
}
function matches(row: T_Row, p: T_Predicate): boolean {
  const x = field(row, p.field);
  if (x === undefined) return false;
  if (p.values !== undefined) return p.values.some((v) => v === x);
  if (p.not !== undefined) return p.not !== x;
  return (
    x.startsWith(p.prefix ?? "") &&
    (p.gte === undefined || compare(x, p.gte) >= 0) &&
    (p.lte === undefined || compare(x, p.lte) <= 0)
  );
}
export function findPage(
  rows: T_Rows,
  q: T_Query,
  offset: number,
  take: number,
  budget: number,
): unknown {
  const linked = new Set(
    rows
      .filter((x) => x.kind === q.relation && (q.related ?? []).every((p) => matches(x, p)))
      .map((x) => x.ref),
  );
  const hits = rows
    .filter(
      (x) =>
        x.kind === q.from &&
        (q.filters ?? []).every((p) => matches(x, p)) &&
        (q.relation === undefined || x.links?.some((link) => linked.has(link)) === true),
    )
    .sort((a, b) => compare(a.ref, b.ref));
  const counts = new Map<string, number>();
  for (const x of hits)
    if (x.state !== undefined) counts.set(x.state, (counts.get(x.state) ?? 0) + 1);
  const states = [...counts]
    .sort(([a, n], [b, m]) => (m !== n ? m - n : compare(a, b)))
    .slice(0, 5)
    .map(([name, count]) => ({ name, count }));
  const page = [];
  const expensive = { error: "query_too_expensive" };
  let size = 2;
  for (const row of hits.slice(offset, offset + take)) {
    const projected = Object.fromEntries(
      ["ref", "rev", ...(q.select ?? index)].map((key) => [key, field(row, key)]),
    );
    if (Object.values(projected).includes(undefined)) return { error: "source_unavailable" };
    const length = bytes(JSON.stringify(projected));
    if (length > 320) return expensive;
    if (length + size > 7168) {
      if (page.length === 0) return expensive;
      break;
    }
    size += length + Number(page.length > 0);
    page.push(projected);
  }
  const end = offset + page.length;
  const result = {
    total: hits.length,
    take: end < hits.length ? page.length : take,
    ...(end < hits.length ? { next: end } : {}),
    rows: page,
    states,
  };
  return bytes(JSON.stringify(result)) > budget ? expensive : { page: result };
}
