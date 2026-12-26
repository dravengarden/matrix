import type { T_Kind, T_Query, T_Plan, T_Filters } from "./contract.generated";
import { index, leaf, facets, describe, bytes } from "./schema";
import { findPage, compare } from "./page";

const invalid = { error: "invalid_query" };
const expensive = { error: "query_too_expensive" };
const unknownField = { error: "unknown_field" };

function source(s: string): boolean {
  return (
    ["live", "main", "accepted"].includes(s) ||
    /^commit:(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(s) ||
    (s.length <= 73 && /^proposal\/[a-z0-9]+(?:-[a-z0-9]+)*$/.test(s))
  );
}
function filter(filters: T_Filters | undefined) {
  const seen = new Set<string>();
  for (const f of filters ?? []) {
    if (!index.includes(f.field)) return unknownField;
    const count =
      Number(f.values !== undefined) +
      Number(f.prefix !== undefined) +
      Number(f.not !== undefined) +
      Number(f.gte !== undefined || f.lte !== undefined);
    if (
      seen.has(f.field) ||
      count !== 1 ||
      f.prefix === "" ||
      f.values?.length === 0 ||
      (f.values?.length ?? 0) > 16 ||
      [...(f.values ?? []), f.prefix, f.not, f.gte, f.lte].some(
        (x) => x !== undefined && bytes(x) > 320,
      )
    )
      return invalid;
    seen.add(f.field);
  }
  return undefined;
}
function select(k: T_Kind, fields: readonly string[], card: boolean, facet?: string) {
  if (fields.length === 0) return invalid;
  const seen = new Set<string>();
  for (const field of fields) {
    if (seen.has(field)) return invalid;
    seen.add(field);
    if (
      facet !== undefined
        ? !leaf(k, facet, field)
        : !index.includes(field) && !(card && k.facts.some((x) => field === "facts." + x.name))
    )
      return unknownField;
  }
  return undefined;
}
function direct(q: T_Query, name: string, kinds: ReadonlySet<string>) {
  if (name === "agent" && kinds.has("runtime")) return {};
  const names = q.filters?.find((x) => x.field === "name")?.values;
  if (q.refs === undefined && names !== undefined && ["session", "route", "call"].includes(name))
    return { direct: names };
  const keys = q.refs ?? q.filters?.find((x) => x.field === "ref")?.values;
  return keys === undefined
    ? {}
    : {
        direct: [
          ...new Set(
            keys.filter((x) => x.startsWith(name + ":")).map((x) => x.slice(name.length + 1)),
          ),
        ].sort(compare),
      };
}

function root(q: T_Query) {
  if (
    [q.from, q.describe, q.refs, q.diff].filter((x) => x !== undefined).length !== 1 ||
    q.explain === false
  )
    return invalid;
  if (q.describe !== undefined) {
    if (
      Object.keys(q).some(
        (key) =>
          ![
            "describe",
            "explain",
            ...(q.describe === "domains" ? [] : ["facet", "pointer"]),
          ].includes(key),
      )
    )
      return invalid;
    return { mode: "describe", name: q.describe };
  }
  if (
    q.pointer !== undefined ||
    (q.kind !== undefined && q.diff === undefined) ||
    (q.bulk !== undefined && q.refs === undefined)
  )
    return invalid;
  if (q.refs !== undefined) {
    if (q.refs.length > 8) return expensive;
    const name = q.refs[0]?.split(":")[0];
    if (
      name === undefined ||
      q.refs.some(
        (x) => !x.startsWith(name + ":") || x.length === name.length + 1 || bytes(x) > 320,
      ) ||
      q.filters !== undefined ||
      q.relation !== undefined ||
      q.related !== undefined
    )
      return invalid;
    if (q.facet !== undefined) {
      if (
        q.bulk === true ||
        q.refs.length !== 1 ||
        q.expand !== undefined ||
        (q.since !== undefined && q.facet !== "stream")
      )
        return invalid;
      return { mode: "facet", name };
    }
    if (q.take !== undefined || q.page !== undefined || q.since !== undefined) return invalid;
    return { mode: q.bulk === true || q.refs.length > 1 ? "bulk" : "get", name };
  }
  if (q.facet !== undefined || q.since !== undefined) return invalid;
  if (q.diff !== undefined) {
    if (
      q.source !== undefined ||
      q.kind === undefined ||
      q.diff.length !== 2 ||
      q.expand !== undefined
    )
      return invalid;
    return { mode: "diff", name: q.kind };
  }
  return q.from === undefined ? invalid : { mode: "find", name: q.from };
}

export function plan(command: T_Plan): unknown {
  const { catalog, query: q, rows, offset } = command;
  const parsed = root(q);
  if ("error" in parsed) return parsed;
  const { name, mode } = parsed;
  const domains = q.describe === "domains";
  const k = domains ? catalog[0] : catalog.find((x) => x.name === name);
  if (domains && q.explain !== true) return { text: catalog.map((x) => x.name).join(" ") };
  if (k === undefined) return { error: "not_found" };
  const sources = q.diff ?? (q.describe === undefined ? [q.source ?? "live"] : []);
  if (!sources.every(source)) return invalid;
  if (q.facet !== undefined && !facets(k).includes(q.facet)) return unknownField;
  if (sources.some((x) => x !== "live") && !["agent", "route"].includes(name))
    return { error: "source_unavailable" };
  const kinds = new Set<string>(domains ? [] : [name]);
  if ((q.related === undefined) !== (q.relation === undefined)) return invalid;
  if (q.relation !== undefined) {
    if (!catalog.some((x) => x.name === q.relation) || !k.links.some((l) => l.name === q.relation))
      return unknownField;
    kinds.add(q.relation);
  }
  const card = q.refs !== undefined && q.facet === undefined;
  const error =
    filter(q.filters) ??
    filter(q.related) ??
    (q.select === undefined ? undefined : select(k, q.select, card, q.facet));
  if (error !== undefined) return error;
  let leaves = q.select?.length ?? index.length + (card ? k.facts.length : 0);
  const description = mode === "describe";
  let take: number = card ? (q.refs?.length ?? 0) : description ? 0 : (q.take ?? 8);
  if ((!description && take === 0) || q.expand?.length === 0) return invalid;
  if (take > 32 || (q.expand?.length ?? 0) > 2) return expensive;
  let fan = 0;
  const expandedKinds = new Set<string>();
  for (const l of q.expand ?? []) {
    const target = catalog.find((x) => x.name === l.name);
    const link = k.links.find((x) => x.name === l.name);
    if (target === undefined || link === undefined) return unknownField;
    if (l.take === 0 || l.select === undefined || expandedKinds.has(l.name)) return invalid;
    if (l.take > link.take || l.take > 32) return expensive;
    const issue = select(target, l.select, true);
    if (issue !== undefined) return issue;
    fan += l.take;
    leaves += l.select.length;
    kinds.add(l.name);
    expandedKinds.add(l.name);
  }
  if (leaves > 32 || take * fan > 32) return expensive;
  const unit =
    (card
      ? q.select !== undefined
        ? 640
        : ["service", "route", "machine"].includes(name)
          ? 2048
          : 1000
      : mode === "diff"
        ? 960
        : 320) +
    fan * 640;
  if (!card && !description && q.facet === undefined)
    take = Math.min(take, Math.floor(6144 / (unit + 1)));
  const size = description
    ? 2048
    : q.facet !== undefined
      ? 8192
      : (card ? 2 : 2048) + take * (unit + 1);
  if (size > 8192 || (!description && take === 0)) return expensive;
  const sides = mode === "diff" ? 2 : 1;
  const expanded = take * fan;
  const heavy = Number(mode === "facet");
  const matched = Math.max(take, q.filters?.find((x) => x.field === "ref")?.values?.length ?? 0);
  const cost = {
    kinds: [...kinds].sort(),
    bytes: size,
    nodes: matched * sides + expanded + heavy,
    rows: q.refs === undefined ? take * sides : 0,
    cards: card ? take : 0,
    expanded,
    heavy,
    page: q.page === true,
  };
  if (description && q.explain !== true) return describe(k, q);
  if (rows !== undefined) {
    if (mode !== "find" || q.expand !== undefined || q.explain === true) return invalid;
    return findPage(rows, q, offset ?? 0, take, size);
  }
  if (offset !== undefined) return invalid;
  return { proposal: { mode, kind: name, take, sources, cost, ...direct(q, name, kinds) } };
}
