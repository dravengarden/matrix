import {
  decodeAnswer,
  type Refusal,
  type T_Answer,
  type T_AccountCache,
  type T_SessionCache,
  type T_CacheRows,
  type T_CacheRow,
} from "./contract.generated.ts";

function ratio(n: number, d: number) {
  return d === 0 ? null : n / d;
}

function aggregate(rows: T_CacheRows) {
  let input = 0n,
    matched = 0n,
    read = 0n,
    write = 0n,
    other = 0n,
    output = 0n,
    reasoning = 0n;
  let eligible = 0,
    usage = 0,
    cache = 0,
    writes = 0,
    complete = 0,
    reasons = 0,
    renewed = 0,
    compacted = 0;
  for (const r of rows) {
    const n = r.inclusive_input_tokens,
      c = r.cached_read_tokens,
      w = r.cache_write_tokens,
      o = r.other_uncached_input_tokens;
    if (r.usage_observed || !(r.stop_reason === "cancelled" || r.stop_reason === "error"))
      eligible++;
    if (r.renewed) renewed++;
    if (r.compacted) compacted++;
    if (r.usage_observed) {
      usage++;
      input += BigInt(n ?? 0);
      output += BigInt(r.output_tokens ?? 0);
    }
    if (r.reasoning_tokens !== null) {
      reasons++;
      reasoning += BigInt(r.reasoning_tokens);
    }
    if (n !== null && w !== null && w <= n) {
      writes++;
      write += BigInt(w);
    }
    if (n !== null && c !== null && c <= n) {
      cache++;
      matched += BigInt(n);
      read += BigInt(c);
      if (w !== null && o !== null && BigInt(c) + BigInt(w) + BigInt(o) === BigInt(n)) {
        complete++;
        other += BigInt(o);
      }
    }
  }
  let saturated = false;
  function tokens(value: bigint, observed: number) {
    if (observed === 0) return null;
    if (value > Number.MAX_SAFE_INTEGER) {
      saturated = true;
      return Number.MAX_SAFE_INTEGER;
    }
    return Number(value);
  }
  // Shares use the full sums even when displayed totals have saturated.
  return {
    input,
    totals: {
      total_turns: rows.length,
      eligible_turns: eligible,
      observed_usage_turns: usage,
      observed_cache_turns: cache,
      observed_cache_write_turns: writes,
      renewed_turns: renewed,
      compacted_turns: compacted,
      inclusive_input_tokens: tokens(input, usage),
      observed_cache_input_tokens: tokens(matched, cache),
      cached_read_tokens: tokens(read, cache),
      cache_write_tokens: tokens(write, writes),
      uncached_input_tokens: tokens(matched - read, cache),
      other_uncached_input_tokens: tokens(
        other,
        complete === cache && writes === cache ? cache : 0,
      ),
      output_tokens: tokens(output, usage),
      reasoning_tokens: tokens(reasoning, reasons),
      cached_input_share: ratio(Number(read), Number(matched)),
      uncached_input_share: ratio(Number(matched - read), Number(matched)),
      totals_saturated: saturated,
    },
  };
}

function recent(r: T_CacheRow) {
  const n = r.inclusive_input_tokens,
    c = r.cached_read_tokens;
  if (n === null || c === null || c > n)
    return { ...r, uncached_input_tokens: null, cached_input_share: null };
  return { ...r, uncached_input_tokens: n - c, cached_input_share: ratio(c, n) };
}

function histogram(rows: T_CacheRows, key: "resume_cause" | "break_segment") {
  const counts = new Map<string, number>();
  for (const r of rows) {
    const label = r[key];
    if (label !== undefined) counts.set(label, (counts.get(label) ?? 0) + 1);
  }
  return counts.size === 0 ? {} : { [key + "s"]: Object.fromEntries(counts) };
}

// SQLite's binary ordering follows Unicode code points for UTF-8 text.
function compare(a: string, b: string) {
  const left = Array.from(a),
    right = Array.from(b);
  for (let i = 0; i < Math.min(left.length, right.length); i++) {
    const delta = (left[i]?.codePointAt(0) ?? 0) - (right[i]?.codePointAt(0) ?? 0);
    if (delta !== 0) return delta;
  }
  return left.length - right.length;
}
export function cache(f: T_SessionCache | T_AccountCache): T_Answer | Refusal {
  const rows =
    f.tag === "session_cache"
      ? f.turns
      : f.turns.filter((t) => t.occurred_at_ms >= f.from_ms && t.occurred_at_ms <= f.to_ms);
  const { totals } = aggregate(rows);
  const groups = Map.groupBy(rows, (r) =>
    r.model === null || r.model === "" ? "unknown" : r.model,
  );
  const by_model = Array.from(groups, ([model, group]) => ({ model, ...aggregate(group) }))
    .sort((a, b) => {
      const size = Number(b.input) - Number(a.input);
      if (size !== 0) return size;
      const count = b.totals.total_turns - a.totals.total_turns;
      return count === 0 ? compare(a.model, b.model) : count;
    })
    .slice(0, 16)
    .map(({ model, totals }) => ({ model, totals }));
  const times = rows.map((t) => t.occurred_at_ms);
  const coverage = {
    accounting_source: "turn_end",
    granularity: "turn_total",
    backfill_complete: f.backfill_complete,
    oldest_fact_ms: times.length === 0 ? null : Math.min(...times),
    newest_fact_ms: times.length === 0 ? null : Math.max(...times),
    usage_coverage_ratio: ratio(totals.observed_usage_turns, totals.eligible_turns),
    cache_coverage_ratio: ratio(totals.observed_cache_turns, totals.eligible_turns),
  };
  const base = {
    tag: f.tag,
    provider: f.provider,
    provider_account_id: f.provider_account_id,
    totals,
    by_model,
    coverage,
    ...histogram(rows, "resume_cause"),
  };
  if (f.tag === "account_cache")
    return decodeAnswer({ ...base, window: f.window, from_ms: f.from_ms, to_ms: f.to_ms });
  const recent_turns = rows
    .toSorted((a, b) => b.turn_end_seq - a.turn_end_seq)
    .slice(0, Math.min(100, f.recent_turn_limit))
    .map(recent);
  return decodeAnswer({
    ...base,
    session_id: f.session_id,
    recent_turns,
    ...histogram(rows, "break_segment"),
  });
}
