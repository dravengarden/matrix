import { parseFuzzyQuery, type FuzzyQuery, type FuzzyTerm } from "./fuzzyQuery";
import { frecencyScore, type FrecencyStore } from "./fuzzyFrecency";
import { pinyinFields } from "./fuzzyPinyin";

export interface FuzzyRankableItem {
  readonly id: string;
  readonly scope?: string | undefined;
  readonly title: string;
  readonly subtitle?: string | undefined;
  readonly category?: string | undefined;
  readonly keywords?: readonly string[] | undefined;
  /** Epoch milliseconds of most recent open/use (higher = more recent). */
  readonly lastUsedAt: number;
}

export interface FuzzyRankedResult<T extends FuzzyRankableItem> {
  readonly item: T;
  readonly mode: "recent" | "fuzzy";
  /** Raw similarity score (`0` in recent mode). */
  readonly score: number;
  /** Normalized 0..100 confidence score for display in fuzzy mode. */
  readonly confidence: number;
  /** Sorted character indices inside `item.title` that matched the query. */
  readonly titleMatches: readonly number[];
}

/** Format compact MRU age (`now`, `4m`, `2h`, `3d`). */
export function formatRecentAge(lastUsedAt: number, now: number): string {
  const mins = Math.floor(Math.max(0, now - lastUsedAt) / 60_000);
  if (mins < 1) return "now";
  if (mins < 60) return `${String(mins)}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${String(hours)}h`;
  return `${String(Math.floor(hours / 24))}d`;
}

export interface FuzzySearchItem<T> {
  id: string;
  scope: string;
  title: string;
  fields: readonly { name: string; label: string; text: string; weight: number }[];
  facets?: Record<string, string | string[]>;
  shortcut?: string;
  lastUsedAt?: number;
  payload: T;
}

export interface FuzzySearchResult<T> {
  item: FuzzySearchItem<T>;
  score: number;
  matches: { field: string; indices: number[] }[];
  reason: { field: string; label: string };
}
export interface FuzzySearchOptions<T> {
  now: number;
  frecency?: FrecencyStore;
  limit?: number;
  scope?: string;
  boosts?: (item: FuzzySearchItem<T>) => number;
}

type Hit = { score: number; indices: number[]; typo?: boolean };
type Field = FuzzySearchItem<unknown>["fields"][number];

interface PreparedField {
  readonly field: Field;
  readonly lower: string;
  readonly boundaries: Uint8Array;
  readonly hasNonAscii: boolean;
  pinyin?: readonly PreparedPinyin[] | undefined;
}

interface PreparedPinyin {
  readonly text: string;
  readonly lower: string;
  readonly boundaries: Uint8Array;
  readonly indices: readonly number[];
}

interface PreparedItem {
  readonly fields: readonly PreparedField[];
  readonly facets: ReadonlyMap<string, readonly PreparedField[]> | null;
}

function isBoundarySep(code: number): boolean {
  return (
    code <= 32 ||
    code === 45 || // -
    code === 95 || // _
    code === 47 || // /
    code === 46 || // .
    code === 58 || // :
    code === 183 || // ·
    (code > 127 && /\s/.test(String.fromCharCode(code)))
  );
}

function boundary(text: string, i: number): number {
  if (!i) return 24;
  const prev = text.charCodeAt(i - 1);
  if (isBoundarySep(prev)) return 12;
  const curr = text.charCodeAt(i);
  if (prev >= 97 && prev <= 122 && curr >= 65 && curr <= 90) return 12;
  const prevDigit = prev >= 48 && prev <= 57;
  const currDigit = curr >= 48 && curr <= 57;
  return prevDigit !== currDigit ? 12 : 0;
}

function computeBoundaries(text: string): Uint8Array {
  const n = text.length;
  const out = new Uint8Array(n);
  if (!n) return out;
  out[0] = 24;
  for (let i = 1; i < n; i++) out[i] = boundary(text, i);
  return out;
}

function hasNonAsciiChars(text: string): boolean {
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) > 127) return true;
  }
  return false;
}

function prepareField(field: Field): PreparedField {
  return {
    field,
    lower: field.text.toLowerCase(),
    boundaries: computeBoundaries(field.text),
    hasNonAscii: hasNonAsciiChars(field.text),
  };
}

function preparedPinyin(id: string, field: PreparedField): readonly PreparedPinyin[] {
  if (!field.hasNonAscii) return EMPTY_PINYIN;
  if (field.pinyin !== undefined) return field.pinyin;
  const mapped = pinyinFields(id, field.field.text);
  const prepared =
    mapped.length === 0
      ? EMPTY_PINYIN
      : mapped.map((entry) => ({
          text: entry.text,
          lower: entry.text.toLowerCase(),
          boundaries: computeBoundaries(entry.text),
          indices: entry.indices,
        }));
  field.pinyin = prepared;
  return prepared;
}

const EMPTY_PINYIN: readonly PreparedPinyin[] = [];
const preparedCache = new WeakMap<FuzzySearchItem<unknown>, PreparedItem>();

function prepareItem<T>(item: FuzzySearchItem<T>): PreparedItem {
  const cached = preparedCache.get(item as FuzzySearchItem<unknown>);
  if (cached) return cached;
  const fields = fieldsFor(item).map(prepareField);
  let facets: Map<string, readonly PreparedField[]> | null = null;
  if (item.facets) {
    facets = new Map();
    for (const [key, value] of Object.entries(item.facets)) {
      const values = typeof value === "string" ? [value] : value;
      facets.set(
        key,
        values.map((text) => prepareField({ name: key, label: key, weight: 1, text })),
      );
    }
  }
  const prepared: PreparedItem = { fields, facets };
  preparedCache.set(item as FuzzySearchItem<unknown>, prepared);
  return prepared;
}

function span(start: number, length: number): number[] {
  const out = Array.from<number>({ length });
  for (let i = 0; i < length; i++) out[i] = start + i;
  return out;
}

// Reusable scratch buffers for `align`: avoids per-field TypedArray GC churn.
let alignPaths = new Int32Array(2048);
let alignPrev = new Float64Array(512);
let alignCurr = new Float64Array(512);

// Optimal alignment: each cell keeps the best path ending at this character.
// A running maximum of prior nonadjacent endpoints gives affine gap costs.
function align(
  text: string,
  hay: string,
  boundaries: Uint8Array,
  needle: string,
  original: string,
): Hit | null {
  const m = needle.length;
  let cursor = 0;
  for (let i = 0; i < m; i++) {
    const next = hay.indexOf(needle[i]!, cursor);
    if (next < 0) return null;
    cursor = next + 1;
  }
  const n = hay.length;
  const neededPaths = n * m;
  if (alignPaths.length < neededPaths) alignPaths = new Int32Array(neededPaths * 2);
  if (alignPrev.length < n) {
    const cap = Math.max(n * 2, 512);
    alignPrev = new Float64Array(cap);
    alignCurr = new Float64Array(cap);
  }
  let prev = alignPrev;
  let row = alignCurr;
  for (let i = 0; i < n; i++) prev[i] = -Infinity;
  for (let q = 0; q < m; q++) {
    for (let i = 0; i < n; i++) row[i] = -Infinity;
    let gap = -Infinity;
    let gapIndex = -1;
    const ch = needle.charCodeAt(q);
    const orig = original.charCodeAt(q);
    const baseOffset = q * n;
    for (let i = 0; i < n; i++) {
      if (i >= 2) {
        const candidateGap = prev[i - 2]! + 4 * (i - 2);
        if (candidateGap > gap) {
          gap = candidateGap;
          gapIndex = i - 2;
        }
      }
      if (hay.charCodeAt(i) !== ch) continue;
      const reward = 16 + boundaries[i]! + (text.charCodeAt(i) === orig ? 2 : 0);
      if (!q) row[i] = reward;
      else {
        const adjacent = i ? prev[i - 1]! + 14 : -Infinity;
        const distant = gap - 4 * i - 3;
        if (adjacent >= distant) {
          row[i] = reward + adjacent;
          alignPaths[baseOffset + i] = i - 1;
        } else {
          row[i] = reward + distant;
          alignPaths[baseOffset + i] = gapIndex;
        }
      }
    }
    const tmp = prev;
    prev = row;
    row = tmp;
  }
  let end = 0;
  for (let i = 1; i < n; i++) if (prev[i]! > prev[end]!) end = i;
  const score = Math.max(1, prev[end]! + Math.max(0, 12 - n));
  const indices = Array.from<number>({ length: m });
  for (let q = m - 1; q >= 0; q--) {
    indices[q] = end;
    end = alignPaths[q * n + end]!;
  }
  return { score, indices };
}

function matchesSuffix(hay: string, hayPos: number, needle: string, needlePos: number): boolean {
  const rem = needle.length - needlePos;
  if (hayPos + rem > hay.length) return false;
  for (let k = 0; k < rem; k++) {
    if (hay.charCodeAt(hayPos + k) !== needle.charCodeAt(needlePos + k)) return false;
  }
  return true;
}

// One edit against a contiguous window; exact/subsequence matches take precedence.
function typo(hay: string, needle: string): Hit | null {
  const n = needle.length;
  const hayLen = hay.length;
  for (let start = 0; start <= hayLen - n + 1; start++) {
    let i = 0;
    while (i < n && hay.charCodeAt(start + i) === needle.charCodeAt(i)) i++;
    if (i === n) continue;
    const at = start + i;
    let length = 0;
    if (matchesSuffix(hay, at, needle, i + 1)) length = n - 1;
    else if (at < hayLen && matchesSuffix(hay, at + 1, needle, i + 1)) length = n;
    else if (at < hayLen && matchesSuffix(hay, at + 1, needle, i)) length = n + 1;
    else if (
      i + 1 < n &&
      hay.charCodeAt(at) === needle.charCodeAt(i + 1) &&
      hay.charCodeAt(at + 1) === needle.charCodeAt(i) &&
      matchesSuffix(hay, at + 2, needle, i + 2)
    )
      length = n;
    if (length && start + length <= hayLen)
      return { score: 0.25, indices: span(start, length), typo: true };
  }
  return null;
}

function matchPreparedText(
  text: string,
  lower: string,
  boundaries: Uint8Array,
  term: FuzzyTerm,
  needle: string,
): Hit | null {
  const hay = term.caseSensitive ? text : lower;
  const op = term.operator ?? term.kind;
  if (op !== "term" || hay.length > 512) {
    const start =
      op === "prefix"
        ? hay.startsWith(needle)
          ? 0
          : -1
        : op === "suffix"
          ? hay.endsWith(needle)
            ? hay.length - needle.length
            : -1
          : hay.indexOf(needle);
    return start < 0
      ? null
      : { score: needle.length * 32 + boundaries[start]!, indices: span(start, needle.length) };
  }
  const aligned = align(text, hay, boundaries, needle, term.value);
  return aligned ?? (needle.length >= 4 ? typo(hay, needle) : null);
}

function matchPreparedField(id: string, prepared: PreparedField, term: FuzzyTerm, needle: string): Hit | null {
  let hit = matchPreparedText(
    prepared.field.text,
    prepared.lower,
    prepared.boundaries,
    term,
    needle,
  );
  if (prepared.hasNonAscii) {
    for (const mapped of preparedPinyin(id, prepared)) {
      const candidate = matchPreparedText(
        mapped.text,
        mapped.lower,
        mapped.boundaries,
        term,
        needle,
      );
      if (candidate && (!hit || candidate.score * 0.9 > hit.score)) {
        hit = {
          ...candidate,
          score: candidate.score * 0.9,
          indices: [...new Set(candidate.indices.map((i) => mapped.indices[i]!))],
        };
      }
    }
  }
  return hit;
}

function fieldsFor<T>(item: FuzzySearchItem<T>): Field[] {
  return [
    {
      name: "title",
      label: "Title",
      text: item.title,
      weight: Math.max(1.6, ...item.fields.map((f) => f.weight + 0.1)),
    },
    ...item.fields.filter((f) => f.name !== "title"),
    ...(item.shortcut
      ? [{ name: "shortcut", label: "Shortcut", text: item.shortcut, weight: 1 }]
      : []),
  ];
}

function bestTerm<T>(
  item: FuzzySearchItem<T>,
  prepared: PreparedItem,
  term: FuzzyTerm,
  needle: string,
) {
  const candidates = term.key ? (prepared.facets?.get(term.key) ?? EMPTY_FIELDS) : prepared.fields;
  let best: { field: Field; hit: Hit; score: number } | undefined;
  for (let i = 0; i < candidates.length; i++) {
    const candidate = candidates[i]!;
    const hit = matchPreparedField(item.id, candidate, term, needle);
    if (!hit) continue;
    const score = hit.typo ? hit.score : hit.score * candidate.field.weight;
    if (!best || score > best.score) best = { field: candidate.field, hit, score };
  }
  if (term.kind === "negate")
    return best
      ? undefined
      : { field: prepared.fields[0]!.field, hit: { score: 0, indices: [] }, score: 0 };
  return best;
}

const EMPTY_FIELDS: readonly PreparedField[] = [];

function scopeMatches(scope: string | undefined, actual: string): boolean {
  return !scope || scope === actual || (scope === "doc" && actual === "draft");
}

function evaluate<T>(
  item: FuzzySearchItem<T>,
  query: FuzzyQuery,
  needles: readonly (readonly string[])[],
  options: FuzzySearchOptions<T>,
) {
  if (!scopeMatches(query.scope, item.scope) || !scopeMatches(options.scope, item.scope))
    return null;
  let score = 0;
  let reason = { field: "title", label: "Title" };
  let reasonScore = 0;
  let typos = 0;
  let matches: Map<string, number[]> | undefined;
  if (query.groups.length > 0) {
    const prepared = prepareItem(item);
    for (let g = 0; g < query.groups.length; g++) {
      const group = query.groups[g]!;
      const groupNeedles = needles[g]!;
      let winner: ReturnType<typeof bestTerm<T>>;
      for (let t = 0; t < group.length; t++) {
        const hit = bestTerm(item, prepared, group[t]!, groupNeedles[t]!);
        if (hit && (!winner || hit.score > winner.score)) winner = hit;
      }
      if (!winner) return null;
      score += winner.score;
      if (winner.hit.typo) typos++;
      const { name, label } = winner.field;
      if (winner.hit.indices.length) {
        matches ??= new Map();
        const prior = matches.get(name);
        matches.set(
          name,
          prior
            ? [...new Set([...prior, ...winner.hit.indices])].sort((a, b) => a - b)
            : winner.hit.indices,
        );
        if (name !== "title" && winner.score > reasonScore) {
          reason = { field: name, label };
          reasonScore = winner.score;
        }
      }
    }
  }
  const frequency = frecencyScore(options.frecency, item.id, options.now, item.lastUsedAt);
  score = query.groups.length
    ? score + Math.min(1, frequency) * 5 + (options.boosts?.(item) ?? 0)
    : frequency;
  return {
    item,
    score,
    reason,
    matches: matches ? [...matches].map(([field, indices]) => ({ field, indices })) : EMPTY_MATCHES,
    frequency,
    typos,
  };
}

const EMPTY_MATCHES: { field: string; indices: number[] }[] = [];

export function searchFuzzy<T>(
  items: readonly FuzzySearchItem<T>[],
  query: FuzzyQuery | string,
  options: FuzzySearchOptions<T> = { now: Date.now() },
): FuzzySearchResult<T>[] {
  const parsed = typeof query === "string" ? parseFuzzyQuery(query) : query;
  const needles = parsed.groups.map((group) =>
    group.map((term) => (term.caseSensitive ? term.value : term.value.toLowerCase())),
  );
  const results = items
    .map((item) => evaluate(item, parsed, needles, options))
    .filter((result) => result !== null);
  results.sort(
    (a, b) =>
      a.typos - b.typos ||
      b.score - a.score ||
      b.frequency - a.frequency ||
      a.item.title.localeCompare(b.item.title) ||
      a.item.id.localeCompare(b.item.id),
  );
  return results
    .slice(0, options.limit)
    .map(({ frequency: _frequency, typos: _typos, ...result }) => result);
}

export function countByScope<T>(results: readonly FuzzySearchResult<T>[]): Record<string, number> {
  const counts: Record<string, number> = Object.create(null);
  for (const { item } of results) counts[item.scope] = (counts[item.scope] ?? 0) + 1;
  return counts;
}

// Narrow only monotone positive groups. Crossing the typo threshold or changing
// operators can introduce new candidates, so those edits require a full scan.
function canNarrow(previous: FuzzyQuery, next: FuzzyQuery): boolean {
  return (
    previous.scope === next.scope &&
    previous.groups.length === next.groups.length &&
    previous.groups.every(
      (group, i) =>
        group.length === 1 &&
        next.groups[i]?.length === 1 &&
        group.every((term) => {
          const other = next.groups[i]![0]!;
          return (
            term.raw === other.raw ||
            (term.kind === other.kind &&
              ["term", "exact", "prefix"].includes(term.kind) &&
              other.value.startsWith(term.value) &&
              (term.kind !== "term" || term.value.length >= 4 || other.value.length < 4))
          );
        }),
    )
  );
}

export function createFuzzySearcher<T>(
  items: readonly FuzzySearchItem<T>[],
  options: FuzzySearchOptions<T> = { now: Date.now() },
) {
  let previous: FuzzyQuery | undefined;
  let candidates = items;
  const { limit, ...unlimited } = options;
  return {
    search(query: string | FuzzyQuery) {
      const parsed = typeof query === "string" ? parseFuzzyQuery(query) : query;
      const results = searchFuzzy(
        previous && canNarrow(previous, parsed) ? candidates : items,
        parsed,
        unlimited,
      );
      previous = parsed;
      candidates = results.map((r) => r.item);
      return results.slice(0, limit);
    },
  };
}

export function rankFuzzyItems<T extends FuzzyRankableItem>(
  items: readonly T[],
  query: string,
): FuzzyRankedResult<T>[] {
  if (!query.trim())
    return [...items]
      .sort(
        (a, b) =>
          b.lastUsedAt - a.lastUsedAt || a.title.localeCompare(b.title) || a.id.localeCompare(b.id),
      )
      .map((item) => ({
        item,
        mode: "recent",
        score: 0,
        confidence: 100,
        titleMatches: [],
      }));
  const mapped = items.map((item) => ({
    id: item.id,
    title: item.title,
    scope: item.scope ?? item.category?.toLowerCase().replace(/s$/, "") ?? "",
    lastUsedAt: item.lastUsedAt,
    payload: item,
    fields: [
      { name: "subtitle", label: "Subtitle", text: item.subtitle ?? "", weight: 1 },
      {
        name: "keywords",
        label: "Keywords",
        text: [item.category ?? "", ...(item.keywords ?? [])].join(" "),
        weight: 0.85,
      },
    ],
  }));
  const results = searchFuzzy(mapped, query);
  const top = results[0]?.score ?? 1;
  return results.map((result) => ({
    item: result.item.payload,
    mode: "fuzzy",
    score: result.score,
    confidence: Math.max(12, Math.min(99, Math.round((result.score / Math.max(1, top)) * 99))),
    titleMatches: result.matches.find((m) => m.field === "title")?.indices ?? [],
  }));
}
