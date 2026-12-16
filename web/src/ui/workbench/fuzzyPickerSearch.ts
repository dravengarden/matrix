import { recordUse, type FrecencyStore } from "./fuzzyFrecency";
import { parseFuzzyQuery, type FuzzyQuery, type FuzzyTerm } from "./fuzzyQuery";
import {
  countByScope,
  createFuzzySearcher,
  type FuzzySearchItem,
  type FuzzySearchResult,
} from "./fuzzyScore";

/** The searchable shape of a picker row (a subset of `FuzzyPickerItem`). */
export interface PickerSearchSource {
  readonly id: string;
  readonly scope: string;
  readonly title: string;
  readonly subtitle?: string | undefined;
  readonly category?: string | undefined;
  readonly keywords?: readonly string[] | undefined;
  readonly lastUsedAt: number;
  readonly badge?: string | undefined;
  readonly running?: boolean | undefined;
  readonly statusTone?: string | undefined;
  readonly shortcut?: string | undefined;
  readonly previewMeta?: readonly { readonly label: string; readonly value: string }[] | undefined;
  readonly previewBody?: string | undefined;
  /** Extra searchable fields (branch, worktree, session id, headings…). */
  readonly searchFields?:
    | readonly { name: string; label: string; text: string; weight: number }[]
    | undefined;
  /** Facets for `p:` `m:` `a:` `f:` `is:` `k:` filters. */
  readonly facets?: Readonly<Record<string, string | readonly string[]>> | undefined;
}

/** Picker tabs are plural (`sessions`); engine scopes are singular (`session`). */
export function engineScope(tab: string): string | undefined {
  if (tab === "all") return undefined;
  return tab.endsWith("s") ? tab.slice(0, -1) : tab;
}

export function tabForEngineScope(scope: string): string {
  return scope.endsWith("s") ? scope : `${scope}s`;
}

const META_FACETS: Readonly<Record<string, string>> = {
  account: "account",
  machine: "machine",
  provider: "provider",
  folder: "folder",
  workspace: "folder",
  project: "folder",
  model: "model",
};

function bareShortcut(shortcut: string): string {
  return shortcut.replace(/[␣⌘⇧⌥↵\s]/g, "").toLowerCase();
}

/** `␣TR` is also findable as `tr`, `space tr` and `leader tr`. */
function shortcutAliases(shortcut: string): string {
  const bare = bareShortcut(shortcut);
  return `${shortcut} ${bare} space ${bare} leader ${bare}`;
}

/** Large enough to outrank any text score: typing a slot is a deliberate jump. */
const EXACT_SLOT_BOOST = 10_000;

function statusFacets(source: PickerSearchSource): string[] {
  const status: string[] = [];
  if (source.running) status.push("running");
  const badge = source.badge?.toLowerCase() ?? "";
  if (badge.includes("approval")) status.push("approval");
  if (badge.includes("pinned")) status.push("pinned");
  if (source.statusTone === "error" || badge.includes("fail")) status.push("failed");
  if (source.statusTone === "success") status.push("done");
  if (!source.running && status.length === 0) status.push("idle");
  return status;
}

export function toSearchItem<T extends PickerSearchSource>(source: T): FuzzySearchItem<T> {
  const facets: Record<string, string | string[]> = {
    kind: source.category ?? source.scope,
    status: statusFacets(source),
  };
  const fields: { name: string; label: string; text: string; weight: number }[] = [];
  if (source.subtitle)
    fields.push({ name: "subtitle", label: "Details", text: source.subtitle, weight: 1.2 });
  for (const meta of source.previewMeta ?? []) {
    const key = meta.label.toLowerCase();
    fields.push({ name: `meta:${key}`, label: meta.label, text: meta.value, weight: 0.9 });
    const facet = META_FACETS[key];
    if (facet) facets[facet] = meta.value;
  }
  for (const extra of source.searchFields ?? []) fields.push(extra);
  if (source.shortcut) {
    fields.push({
      name: "shortcut",
      label: "Shortcut",
      text: shortcutAliases(source.shortcut),
      weight: 0.9,
    });
  }
  const keywords = [source.category ?? "", ...(source.keywords ?? [])].join(" ").trim();
  if (keywords) fields.push({ name: "keywords", label: "Keywords", text: keywords, weight: 0.6 });
  if (source.previewBody) {
    fields.push({
      name: "body",
      label: "Content",
      text: source.previewBody.slice(0, 512),
      weight: 0.4,
    });
  }
  for (const [key, value] of Object.entries(source.facets ?? {})) {
    facets[key] = typeof value === "string" ? value : [...value];
  }
  return {
    id: source.id,
    scope: engineScope(source.scope) ?? source.scope,
    title: source.title,
    fields,
    facets,
    ...(source.shortcut ? { shortcut: source.shortcut } : {}),
    lastUsedAt: source.lastUsedAt,
    payload: source,
  };
}

export interface PickerSearchState<T extends PickerSearchSource> {
  readonly query: FuzzyQuery;
  /** Rows for the active tab (or the query's scope prefix). */
  readonly results: readonly FuzzySearchResult<T>[];
  /** Result count per picker tab id for the current query, `all` included. */
  readonly counts: Readonly<Record<string, number>>;
  /** Tab the query's `>` `@` `#` `:` `/` prefix selects, if any. */
  readonly prefixTab: string | undefined;
}

/**
 * Builds a stateful searcher for one picker session: a full unscoped search
 * feeds the per-tab counts, and the visible list is that result filtered to
 * the active tab, so typing narrows incrementally (`createFuzzySearcher`).
 */
export function createPickerSearch<T extends PickerSearchSource>(
  sources: readonly T[],
  options: { now: number; frecency?: FrecencyStore | undefined },
): (input: string, tab: string) => PickerSearchState<T> {
  // The boost reads the live query: an input that spells an item's leader
  // slot exactly (`tr`, `␣TR`, `space tr`) puts that command first.
  let typedSlot = "";
  const searcher = createFuzzySearcher(sources.map(toSearchItem), {
    now: options.now,
    ...(options.frecency ? { frecency: options.frecency } : {}),
    boosts: (item) =>
      typedSlot && item.shortcut && bareShortcut(item.shortcut) === typedSlot
        ? EXACT_SLOT_BOOST
        : 0,
  });
  return (input, tab) => {
    const query = parseFuzzyQuery(input);
    typedSlot = bareShortcut(input.replace(/^(space|leader)\s+/i, ""));
    const all = searcher.search(query);
    const byScope = countByScope(all);
    const counts: Record<string, number> = { all: all.length };
    for (const [scope, count] of Object.entries(byScope)) {
      const id = tabForEngineScope(scope);
      counts[id] = (counts[id] ?? 0) + count;
    }
    const prefixTab = query.scope ? tabForEngineScope(query.scope) : undefined;
    const scope = query.scope ?? engineScope(tab);
    const results = scope
      ? all.filter((r) => r.item.scope === scope || (scope === "doc" && r.item.scope === "draft"))
      : all;
    return { query, results, counts, prefixTab };
  };
}

/** Visible chips for a parsed query (skips OR separators and empty values). */
export function queryChips(query: FuzzyQuery): readonly FuzzyTerm[] {
  return query.terms.filter((t) => t.kind !== "or" && t.value.length > 0);
}

const FRECENCY_KEY = "matrix:picker-frecency";
const LEGACY_FRECENCY_KEY = "cowboy:picker-frecency";

export function loadFrecency(): FrecencyStore {
  try {
    const raw =
      globalThis.localStorage?.getItem(FRECENCY_KEY) ??
      globalThis.localStorage?.getItem(LEGACY_FRECENCY_KEY);
    return raw ? (JSON.parse(raw) as FrecencyStore) : {};
  } catch {
    return {};
  }
}

export function rememberUse(id: string, now: number): void {
  try {
    const next = recordUse(loadFrecency(), id, now);
    globalThis.localStorage?.setItem(FRECENCY_KEY, JSON.stringify(next));
  } catch {
    // Storage unavailable: ranking falls back to lastUsedAt.
  }
}
