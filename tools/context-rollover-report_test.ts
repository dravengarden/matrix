import { expect, test } from "bun:test";
import { Database } from "bun:sqlite";
import { assertEquals } from "./test-assert.ts";
import {
  aggregateRolloverReport,
  normalizeTurnCacheUsage,
  readRolloverTurns,
} from "./context-rollover-report.ts";

test("normalizeTurnCacheUsage does not double-count Claude cache writes inside uncached input", () => {
  const normalized = normalizeTurnCacheUsage({
    input: 100_000,
    cached: 80_000,
    written: 18_000,
    uncached: 20_000,
  });
  assertEquals(normalized, {
    inclusive_input: 100_000,
    cached_read: 80_000,
    cache_write: 18_000,
    uncached_total: 20_000,
    other_uncached: 2_000,
  });
});

test("normalizeTurnCacheUsage preserves unknown cache breakdown as null", () => {
  const normalized = normalizeTurnCacheUsage({
    input: 50_000,
    cached: null,
    written: null,
    uncached: null,
  });
  assertEquals(normalized, {
    inclusive_input: 50_000,
    cached_read: null,
    cache_write: null,
    uncached_total: null,
    other_uncached: null,
  });
});

test("normalizeTurnCacheUsage rejects inconsistent, negative, fractional, and impossible partial counts", () => {
  assertEquals(
    normalizeTurnCacheUsage({ input: 100, cached: 120, written: null, uncached: 0 }),
    null,
  );
  assertEquals(
    normalizeTurnCacheUsage({ input: 100, cached: 80, written: 25, uncached: 20 }),
    null,
  );
  assertEquals(normalizeTurnCacheUsage({ input: 100, cached: 80, written: 5, uncached: 30 }), null);
  // Impossible partial count: write > inclusive input when cached/uncached absent.
  assertEquals(
    normalizeTurnCacheUsage({ input: 100, cached: null, written: 150, uncached: null }),
    null,
  );
  // Negative or fractional optional counters are rejected, never coerced to null.
  assertEquals(
    normalizeTurnCacheUsage({ input: 100, cached: -5, written: null, uncached: null }),
    null,
  );
  assertEquals(
    normalizeTurnCacheUsage({ input: 100, cached: 50.5, written: null, uncached: null }),
    null,
  );
});

test("aggregateRolloverReport computes cached_share, uncached_share, and fresh_ratio compatibility alias", () => {
  const report = aggregateRolloverReport([
    {
      provider: "claude-code",
      input: 100_000,
      cached: 80_000,
      written: 18_000,
      uncached: 20_000,
      gap_ms: 10 * 60_000,
      renewed: 0,
    },
    {
      provider: "claude-code",
      input: 100_000,
      cached: null,
      written: null,
      uncached: null,
      gap_ms: 10 * 60_000,
      renewed: 0,
    },
  ]);
  assertEquals(report.length, 1);
  assertEquals(report[0]?.turns, 2);
  assertEquals(report[0]?.observed_cache_turns, 1);
  assertEquals(report[0]?.mean_uncached_total, 20_000);
  assertEquals(report[0]?.cached_share, 0.8);
  assertEquals(report[0]?.uncached_share, 0.2);
  assertEquals(report[0]?.fresh_ratio, 0.2);
});

test("aggregateRolloverReport includes write-only observations in mean_cache_write independently of cached_read", () => {
  const rows = aggregateRolloverReport([
    {
      provider: "claude-code",
      renewed: 0,
      gap_ms: 10 * 60_000,
      input: 100_000,
      cached: null,
      written: 40_000,
      uncached: null,
    },
    {
      provider: "claude-code",
      renewed: 0,
      gap_ms: 10 * 60_000,
      input: 100_000,
      cached: 80_000,
      written: 20_000,
      uncached: 20_000,
    },
  ]);
  assertEquals(rows.length, 1);
  assertEquals(rows[0]?.observed_cache_turns, 1);
  assertEquals(rows[0]?.mean_cache_write, 30_000);
});

test("break segments count only substantial prefix misses within idle groups", () => {
  const base = {
    provider: "codex",
    input: 30_000,
    has_prior_turn: 1,
    cached: 0,
    written: null,
    uncached: null,
    gap_ms: 10 * 60_000,
    renewed: 0,
  };
  const rows = aggregateRolloverReport([
    base,
    { ...base, cached: 511 },
    { ...base, cached: 512 },
    { ...base, cached: 16_383 },
    { ...base, cached: 16_384 },
    { ...base, cached: 21_000 },
    { ...base, cached: null },
    { ...base, has_prior_turn: 0 },
    { ...base, input: 4095 },
    { ...base, input: 4096, cached: 2049 },
    { ...base, compacted: 1 },
    { ...base, prev_compacted: 1 },
    { ...base, renewed: 1 },
    { ...base, gap_ms: 0 },
  ]);
  assertEquals(rows[0]?.break_segments, { tools: 1 });
  assertEquals(rows[1]?.break_segments, { tools: 2, instructions: 2, history: 1 });
  assertEquals(rows[2]?.break_segments, {});
});

test("report query keeps prior-turn gates across the date cutoff and non-human turns", () => {
  const db = new Database(":memory:");
  try {
    db.exec(
      "CREATE TABLE sessions (id TEXT, provider TEXT); CREATE TABLE events (session_id TEXT, seq INTEGER, ts_ms INTEGER, payload TEXT); INSERT INTO sessions VALUES ('a', 'codex'), ('b', 'codex')",
    );
    const event = db.query("INSERT INTO events VALUES (?, ?, ?, ?)");
    const turn = (session: string, seq: number, at: number, input: number, cached: number) =>
      event.run(
        session,
        seq,
        at,
        JSON.stringify({
          kind: "turn_end",
          usage: { input_tokens: input, cached_input_tokens: cached },
        }),
      );
    const prompt = (session: string, seq: number, at: number, actor = "human") =>
      event.run(
        session,
        seq,
        at,
        JSON.stringify({
          kind: "update",
          update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor } },
        }),
      );
    turn("a", 1, 10, 10_000_000, 0);
    turn("b", 1, 11, 100, 0);
    prompt("a", 2, 20);
    turn("a", 3, 30, 500_000, 498_000);
    prompt("b", 2, 22);
    turn("b", 3, 31, 100, 0);
    prompt("a", 4, 40, "agent");
    turn("a", 5, 50, 100, 0);
    prompt("a", 6, 60);
    turn("a", 7, 70, 30_000, 0);
    prompt("a", 8, 80);
    event.run(
      "a",
      9,
      81,
      JSON.stringify({
        kind: "update",
        update: { sessionUpdate: "compaction_update", status: "completed" },
      }),
    );
    turn("a", 10, 90, 30_000, 0);
    prompt("a", 11, 100);
    turn("a", 12, 110, 30_000, 0);
    const rows = aggregateRolloverReport(readRolloverTurns(db, 20));
    assertEquals(rows[0]?.turns, 5);
    assertEquals(rows[0]?.break_segments, { tools: 1 });
    db.exec("CREATE TABLE settings (key TEXT, value TEXT)");
    db.exec("INSERT INTO settings VALUES ('transcript_ledger:session:a', '\"moved\"')");
    expect(() => readRolloverTurns(db, 20)).toThrow("transcript_unavailable");
  } finally {
    db.close();
  }
});
