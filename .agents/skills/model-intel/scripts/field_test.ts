import { test } from "bun:test";
import { assertEquals, assertThrows } from "../../../../tools/test-assert.ts";
import { type CacheFactInputRow } from "./cache-telemetry.ts";
import { aggregate, type Call } from "./field.ts";

const call = (overrides: Partial<Call>): Call => ({
  provider: "codex",
  purpose: "review",
  model: "gpt-6.2-sol",
  effort: "max",
  risk: "routine",
  tokens: 100,
  uncached: 10,
  minutes: 1,
  verdict: "approve",
  findings: 0,
  ...overrides,
});

test("field groups by provider, purpose and resolved target and ignores missing usage", () => {
  const groups = aggregate([
    call({ tokens: 100, findings: 2 }),
    call({ tokens: 300, findings: 4, verdict: "needs-attention" }),
    call({ tokens: null, findings: null, verdict: null, risk: "undeclared" }),
    call({ model: "gpt-6.2-astra", tokens: 900 }),
  ]);
  assertEquals(
    groups.map((group) => [group.target, group.n]),
    [
      ["gpt-6.2-sol:max", 3],
      ["gpt-6.2-astra:max", 1],
    ],
  );
  const sol = groups[0]!;
  assertEquals(sol.with_usage, 2);
  assertEquals(sol.median_tokens, 200);
  assertEquals(sol.mean_findings, 3);
  assertEquals(sol.verdicts, { approve: 1, "needs-attention": 1, none: 1 });
  assertEquals(sol.risk, { routine: 2, undeclared: 1 });
});

import { detectCostDrifts, summarizeTelemetry } from "./field.ts";
import type { RoutingTable } from "./score.ts";

test("summarizeTelemetry splits review and analysis calls and detects cost drift", () => {
  const routing: RoutingTable = {
    schema: 1,
    evidence: "2026-11-21",
    providers: {},
    costs: {
      "gpt-6.2-sol:max": {
        field: { median_tokens: 1000, n: 10 },
      },
    },
  };
  const calls = [
    ...Array.from({ length: 5 }, () => call({ tokens: 1500, selection: "auto", risk: "routine" })),
    call({
      provider: "antigravity",
      purpose: "analysis",
      model: "gemini-4-hydrogen",
      effort: "high",
      tokens: 90,
      selection: "explicit",
      risk: "undeclared",
      verdict: null,
      findings: null,
    }),
  ];
  const summary = summarizeTelemetry(calls, routing, { minSamples: 5, threshold: 0.3 });
  assertEquals(summary.review_groups.length, 1);
  assertEquals(summary.analysis_groups.length, 1);
  assertEquals(summary.analysis_groups[0]?.target, "gemini-4-hydrogen:high");
  assertEquals(summary.review_selection, { auto: 5 });
  assertEquals(summary.cost_drifts, [
    {
      target: "gpt-6.2-sol:max",
      recorded_median_tokens: 1000,
      live_median_tokens: 1500,
      delta_ratio: 0.5,
      n: 5,
    },
  ]);
  // Below minSamples produces no drift alert.
  assertEquals(
    detectCostDrifts(summary.review_groups, routing, { minSamples: 10, threshold: 0.3 }),
    [],
  );
});

import { Database } from "bun:sqlite";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  computeQuotaBurn,
  pruneOlderSnapshots,
  readDeepSeekGatewayStats,
  readQuotaSnapshots,
} from "./field.ts";

test("readQuotaSnapshots anonymizes windows and computeQuotaBurn correlates calls", () => {
  const dir = mkdtempSync(join(tmpdir(), "matrix-quota-test-"));
  try {
    const usagePath = join(dir, "usage-named.json");
    const nowMs = Date.parse("2026-11-23T12:00:00Z");
    const resetSec = Math.floor(Date.parse("2026-11-28T00:00:00Z") / 1000);
    writeFileSync(
      usagePath,
      JSON.stringify({
        schema: 1,
        entries: [
          {
            owner: "secret-owner",
            account: "secret-uuid",
            usage: {
              provider: "openai",
              status: "available",
              observed_at_ms: nowMs - 5 * 60_000,
              rate_limits: {
                rateLimitsByLimitId: {
                  codex: {
                    primary: { usedPercent: 52, windowDurationMins: 10080, resetsAt: resetSec },
                  },
                },
              },
            },
          },
        ],
      }),
    );
    const current = readQuotaSnapshots(usagePath, nowMs);
    assertEquals(current.length, 1);
    assertEquals(current[0]?.provider, "openai");
    assertEquals(current[0]?.used_percent, 52);
    assertEquals(current[0]?.stale, false);
    const prev = [
      {
        ...current[0]!,
        used_percent: 40,
        observed_at_ms: current[0]!.observed_at_ms - 12 * 3_600_000,
      },
    ];
    const burns = computeQuotaBurn(prev, current, () => 24);
    assertEquals(burns, [
      {
        provider: "openai",
        limit_id: "codex",
        delta_used_percent: 12,
        elapsed_hours: 12,
        burn_percent_per_day: 24,
        calls_in_window: 24,
        estimated_percent_per_call: 0.5,
      },
    ]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("readDeepSeekGatewayStats aggregates DeepSeek requests and cache hit ratio", () => {
  const dir = mkdtempSync(join(tmpdir(), "matrix-ds-test-"));
  try {
    const dbPath = join(dir, "matrix.sqlite3");
    const db = new Database(dbPath);
    db.exec(`CREATE TABLE provider_usage_events (
      provider TEXT, agent TEXT, model_family TEXT, occurred_at_ms INTEGER,
      input_tokens INTEGER, output_tokens INTEGER, cache_hit_tokens INTEGER, cache_miss_tokens INTEGER
    )`);
    const now = Date.parse("2026-11-23T00:00:00Z");
    const ins = db.query("INSERT INTO provider_usage_events VALUES (?,?,?,?,?,?,?,?)");
    ins.run("deepseek", "claude", "flash", now - 1000, 900, 100, 800, 200);
    ins.run("deepseek", "claude", "flash", now - 2000, 1900, 100, 1600, 400);
    db.close();
    const stats = readDeepSeekGatewayStats(dbPath, now - 10_000);
    assertEquals(stats, [
      {
        agent: "claude",
        model_family: "flash",
        requests: 2,
        median_total_tokens: 1500,
        cache_hit_ratio: 0.8,
      },
    ]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("pruneOlderSnapshots removes older dated snapshots and keeps latest and non-dated files", () => {
  const dir = mkdtempSync(join(tmpdir(), "matrix-prune-test-"));
  try {
    writeFileSync(join(dir, "2026-11-21.json"), "{}");
    writeFileSync(join(dir, "2026-11-23.json"), "{}");
    writeFileSync(join(dir, "notes.txt"), "keep");
    const removed = pruneOlderSnapshots(join(dir, "2026-11-23.json"));
    assertEquals(removed, ["2026-11-21.json"]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

import { readdirSync, readFileSync } from "node:fs";
import { askController } from "./cache-telemetry.ts";
import { readCacheTelemetryAudit, summarizeCacheTelemetryRows } from "./field.ts";

test("summarizeCacheTelemetryRows detects version-cohort cache & cache-write drops even when an older healthy version dominates", () => {
  const nowMs = Date.parse("2026-11-27T00:00:00Z");
  const rows = [];
  // Healthy older v1.0.0 dominates the window (40 turns, 100% cache + write coverage).
  for (let i = 0; i < 40; i++) {
    rows.push({
      session_key: `sess-old-${i % 4}`,
      occurred_at_ms: nowMs - 8 * 86_400_000 + i * 60_000,
      provider: "claude-code",
      provider_version: "1.0.0",
      model: "claude-opus-4-6",
      stop_reason: "end_turn",
      prompt_origin: "human",
      idle_gap_ms: 12 * 60_000,
      renewed: false,
      usage_observed: true,
      inclusive_input_tokens: 100_000,
      cached_read_tokens: 80_000,
      cache_write_tokens: 18_000,
      uncached_input_tokens: 20_000,
    });
  }
  // Newly deployed v1.1.0 has only 12 turns (minority of volume) and loses cache_write_tokens while keeping cached_read.
  for (let i = 0; i < 12; i++) {
    rows.push({
      session_key: `sess-new-${i % 2}`,
      occurred_at_ms: nowMs - 1 * 86_400_000 + i * 60_000,
      provider: "claude-code",
      provider_version: "1.1.0",
      model: "claude-opus-4-6",
      stop_reason: "end_turn",
      prompt_origin: "human",
      idle_gap_ms: 45 * 60_000,
      renewed: true,
      usage_observed: true,
      inclusive_input_tokens: 50_000,
      cached_read_tokens: 40_000,
      cache_write_tokens: null,
      uncached_input_tokens: 10_000,
    });
  }
  const audit = summarizeCacheTelemetryRows(rows, nowMs, 14, "turn_cache_facts");
  assertEquals(audit.coverage_regressions.length, 1);
  assertEquals(audit.coverage_regressions[0]?.comparison_kind, "version_cohort");
  assertEquals(audit.coverage_regressions[0]?.metric, "cache_write_coverage");
  assertEquals(audit.coverage_regressions[0]?.previous_version, "1.0.0");
  assertEquals(audit.coverage_regressions[0]?.current_version, "1.1.0");
  assertEquals(audit.coverage_regressions[0]?.drop_ratio, 1);
  assertEquals(audit.shadow_ttl_curves.length, 2);
  assertEquals(audit.shadow_ttl_curves[0]?.gap_bucket, "10-20m");
  assertEquals(audit.shadow_ttl_curves[0]?.distinct_sessions, 4);
  assertEquals(audit.shadow_ttl_curves[1]?.gap_bucket, "30-60m");
  assertEquals(audit.shadow_ttl_curves[1]?.renewed, true);
});

test("readCacheTelemetryAudit falls back to events when backfill is incomplete and never treats a human steer as opener", () => {
  const dir = mkdtempSync(join(tmpdir(), "matrix-cache-audit-test-"));
  try {
    const dbPath = join(dir, "matrix.sqlite3");
    const db = new Database(dbPath);
    db.exec(`CREATE TABLE turn_cache_facts (
      session_id TEXT, turn_end_seq INTEGER, occurred_at_ms INTEGER,
      provider TEXT, provider_version TEXT, model TEXT, stop_reason TEXT,
      prompt_origin TEXT, idle_gap_ms INTEGER, renewed INTEGER, usage_observed INTEGER,
      inclusive_input_tokens INTEGER, cached_read_tokens INTEGER, cache_write_tokens INTEGER
    );
    CREATE TABLE turn_cache_backfill_state (
      slot INTEGER PRIMARY KEY, completed_at_ms INTEGER
    );
    INSERT INTO turn_cache_backfill_state VALUES (1, NULL);
    CREATE TABLE sessions (
      id TEXT PRIMARY KEY, provider TEXT, provider_version TEXT,
      last_usage TEXT, config_preferences TEXT
    );
    CREATE TABLE events (
      session_id TEXT, seq INTEGER, ts_ms INTEGER, payload TEXT
    );`);
    const now = Date.parse("2026-11-27T00:00:00Z");
    db.query("INSERT INTO sessions VALUES (?,?,?,?,?)").run(
      "s1", "codex", "3.6.32", null, JSON.stringify({ model: "gpt-6.2-sol" }),
    );
    const ins = db.query("INSERT INTO events VALUES (?,?,?,?)");
    // Turn 1
    ins.run("s1", 1, now - 600_000, JSON.stringify({ kind: "turn_end", stop_reason: "EndTurn", usage: { input_tokens: 1000, cached_input_tokens: 800, uncached_input_tokens: 200 } }));
    // Turn 2: opened by automation (agent), later steered by a human -> must NOT become a human TTL bucket!
    ins.run("s1", 2, now - 300_000, JSON.stringify({ kind: "update", update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor: "agent" }, content: { text: "notice" } } }));
    ins.run("s1", 3, now - 100_000, JSON.stringify({ kind: "update", update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor: "human" }, _meta: { cowboyDelivery: "current_turn" }, content: { text: "steer" } } }));
    ins.run("s1", 4, now - 50_000, JSON.stringify({ kind: "turn_end", stop_reason: "EndTurn", usage: { input_tokens: 2000, cached_input_tokens: 1800, uncached_input_tokens: 200 } }));
    db.close();

    const audit = readCacheTelemetryAudit(dbPath, 14, now);
    assertEquals(audit.source, "events_fallback");
    assertEquals(audit.projection_complete, false);
    assertEquals(audit.providers[0]?.turns, 2);
    // Automation-opened turn steered by human must not enter human shadow TTL curves.
    assertEquals(audit.shadow_ttl_curves.length, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("models/cache-and-telemetry.json covers every first-party agent provider", () => {
  const repoRoot = join(import.meta.dir, "../../../..");
  const inventory = JSON.parse(
    readFileSync(join(repoRoot, "models/cache-and-telemetry.json"), "utf8"),
  ) as { authority: string; providers: Record<string, unknown> };
  assertEquals(inventory.authority, "advisory");
  const pluginsDir = join(repoRoot, "plugins");
  for (const entry of readdirSync(pluginsDir, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const providerPath = join(pluginsDir, entry.name, "provider.json");
    try {
      const manifest = JSON.parse(readFileSync(providerPath, "utf8")) as { id: string };
      assertEquals(
        Object.hasOwn(inventory.providers, manifest.id),
        true,
        `models/cache-and-telemetry.json missing provider ${manifest.id}`,
      );
    } catch {
      // Non-agent plugin directory without provider.json.
    }
  }
});

test("summarizeCacheTelemetryRows orders overlapping rolling upgrades by semver and keeps write coverage independent of read coverage", () => {
  const now = Date.parse("2026-11-27T00:00:00Z");
  const rows: CacheFactInputRow[] = [];
  // Broken newer version 3.6.32 appears FIRST inside the window (rolling upgrade overlap),
  // while older healthy version 3.6.31 keeps emitting turns later in the window.
  // 3.6.32 drops cached_read_tokens ONLY while preserving cache_write_tokens.
  for (let i = 0; i < 12; i++) {
    rows.push({
      session_key: `new-${i}`,
      occurred_at_ms: now - 12 * 86_400_000 + i * 1000,
      provider: "claude-code",
      provider_version: "3.6.32",
      model: "claude-opus-4-6",
      stop_reason: "end_turn",
      prompt_origin: "human",
      idle_gap_ms: 600_000,
      renewed: false,
      usage_observed: true,
      inclusive_input_tokens: 100_000,
      cached_read_tokens: null,
      cache_write_tokens: 20_000,
      uncached_input_tokens: null,
    });
    rows.push({
      session_key: `old-${i}`,
      occurred_at_ms: now - 2 * 86_400_000 + i * 1000,
      provider: "claude-code",
      provider_version: "3.6.31",
      model: "claude-opus-4-6",
      stop_reason: "end_turn",
      prompt_origin: "human",
      idle_gap_ms: 600_000,
      renewed: false,
      usage_observed: true,
      inclusive_input_tokens: 100_000,
      cached_read_tokens: 80_000,
      cache_write_tokens: 15_000,
      uncached_input_tokens: 20_000,
    });
  }
  const audit = summarizeCacheTelemetryRows(rows, now, 14, "turn_cache_facts");
  // Must detect cache_coverage drop 3.6.31 -> 3.6.32 (NOT run backward)
  const readDrop = audit.coverage_regressions.find((r) => r.metric === "cache_coverage");
  assertEquals(readDrop?.previous_version, "3.6.31");
  assertEquals(readDrop?.current_version, "3.6.32");
  // Must NOT report a false cache_write_coverage drop because 3.6.32 still reported writes!
  const writeDrop = audit.coverage_regressions.find((r) => r.metric === "cache_write_coverage");
  assertEquals(writeDrop, undefined);
  assertEquals(audit.providers[0]?.cache_write_coverage, 1);
});

test("readCacheTelemetryAudit fallback uses predecessor outside window, honors context_cleared, and leaves historical model unknown", () => {
  const dir = mkdtempSync(join(tmpdir(), "matrix-cache-fallback-bounds-"));
  try {
    const dbPath = join(dir, "matrix.sqlite3");
    const db = new Database(dbPath);
    db.exec(`
      CREATE TABLE sessions (id TEXT PRIMARY KEY, provider TEXT, provider_version TEXT, last_usage TEXT, config_preferences TEXT);
      CREATE TABLE events (session_id TEXT, seq INTEGER, ts_ms INTEGER, payload TEXT);
    `);
    const now = Date.parse("2026-11-27T00:00:00Z");
    const beforeWindow = now - 20 * 86_400_000;
    const inWindow = now - 2 * 86_400_000;
    db.query("INSERT INTO sessions VALUES (?,?,?,?,?)").run(
      "s1",
      "codex",
      "3.6.32",
      null,
      JSON.stringify({ model: "gpt-6.2-sol" }),
    );
    const ins = db.query("INSERT INTO events VALUES (?,?,?,?)");
    // Pre-window turn opened by automation + renewed -> must NOT leak into in-window human turn!
    ins.run("s1", 1, beforeWindow - 20_000, JSON.stringify({ kind: "update", update: { sessionUpdate: "context_rolled_over" } }));
    ins.run("s1", 2, beforeWindow - 10_000, JSON.stringify({ kind: "update", update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor: "agent" }, content: { text: "old notice" } } }));
    ins.run("s1", 3, beforeWindow, JSON.stringify({ kind: "turn_end", stop_reason: "EndTurn", usage: { input_tokens: 1000, cached_input_tokens: 500, uncached_input_tokens: 500 } }));
    // In-window turn opened by human -> must be human, renewed=false, model="unknown"!
    ins.run("s1", 4, inWindow - 300_000, JSON.stringify({ kind: "update", update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor: "human" }, content: { text: "real question" } } }));
    ins.run("s1", 5, inWindow, JSON.stringify({ kind: "turn_end", stop_reason: "EndTurn", usage: { input_tokens: 2000, cached_input_tokens: 1800, uncached_input_tokens: 200 } }));
    db.close();

    const audit = readCacheTelemetryAudit(dbPath, 14, now);
    assertEquals(audit.source, "events_fallback");
    assertEquals(audit.projection_complete, false);
    assertEquals(audit.providers[0]?.turns, 1);
    assertEquals(audit.providers[0]?.renewed_turns, 0);
    assertEquals(audit.shadow_ttl_curves.length, 1);
    assertEquals(audit.shadow_ttl_curves[0]?.model, "unknown");
    assertEquals(audit.shadow_ttl_curves[0]?.renewed, false);

    const moved = new Database(dbPath);
    moved.exec("CREATE TABLE settings (key TEXT, value TEXT)");
    moved.exec("INSERT INTO settings VALUES ('transcript_ledger:session:s1', '\"moved\"')");
    moved.close();
    // Its new turns are not in `events`: the report says that it is incomplete.
    const partial = readCacheTelemetryAudit(dbPath, 14, now);
    assertEquals([partial.projection, partial.moved_sessions], ["incomplete", 1]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("summarizeCacheTelemetryRows orders numeric SemVer prereleases rc.2 < rc.10", () => {
  const now = Date.parse("2026-11-27T00:00:00Z");
  const rows: CacheFactInputRow[] = [];
  for (let i = 0; i < 12; i++) {
    rows.push({
      session_key: `rc10-${i}`,
      occurred_at_ms: now - 10 * 86_400_000 + i * 1000,
      provider: "deepseek-harness",
      provider_version: "1.0.0-rc.10",
      model: "deepseek-flash",
      stop_reason: "end_turn",
      prompt_origin: "human",
      idle_gap_ms: 600_000,
      renewed: false,
      usage_observed: true,
      inclusive_input_tokens: 100_000,
      cached_read_tokens: null,
      cache_write_tokens: null,
      uncached_input_tokens: null,
    });
    rows.push({
      session_key: `rc2-${i}`,
      occurred_at_ms: now - 2 * 86_400_000 + i * 1000,
      provider: "deepseek-harness",
      provider_version: "1.0.0-rc.2",
      model: "deepseek-flash",
      stop_reason: "end_turn",
      prompt_origin: "human",
      idle_gap_ms: 600_000,
      renewed: false,
      usage_observed: true,
      inclusive_input_tokens: 100_000,
      cached_read_tokens: 80_000,
      cache_write_tokens: null,
      uncached_input_tokens: 20_000,
    });
  }
  const audit = summarizeCacheTelemetryRows(rows, now, 14, "turn_cache_facts");
  const drop = audit.coverage_regressions.find((r) => r.metric === "cache_coverage");
  assertEquals(drop?.previous_version, "1.0.0-rc.2");
  assertEquals(drop?.current_version, "1.0.0-rc.10");
});

test("readCacheTelemetryAudit detects unprojected rollback turns despite stale completed_at_ms and honors context_cleared before rollover", () => {
  const dir = mkdtempSync(join(tmpdir(), "matrix-cache-r3-"));
  try {
    const dbPath = join(dir, "matrix.sqlite3");
    const db = new Database(dbPath);
    db.exec(`
      CREATE TABLE sessions (id TEXT PRIMARY KEY, provider TEXT, provider_version TEXT, created_at_ms INTEGER, last_usage TEXT, config_preferences TEXT);
      CREATE TABLE events (session_id TEXT, seq INTEGER, ts_ms INTEGER, payload TEXT);
      CREATE TABLE turn_cache_facts (
        session_id TEXT, session_created_at_ms INTEGER, turn_end_seq INTEGER, occurred_at_ms INTEGER,
        provider TEXT, provider_version TEXT, model TEXT, stop_reason TEXT,
        prompt_origin TEXT, idle_gap_ms INTEGER, renewed INTEGER, usage_observed INTEGER,
        inclusive_input_tokens INTEGER, cached_read_tokens INTEGER, cache_write_tokens INTEGER
      );
      CREATE TABLE turn_cache_backfill_state (slot INTEGER PRIMARY KEY, cursor_session_id TEXT, cursor_seq INTEGER, completed_at_ms INTEGER);
      INSERT INTO turn_cache_backfill_state VALUES (1, '', -1, 1795700000000);
    `);
    const now = Date.parse("2026-11-27T00:00:00Z");
    const inWindow = now - 2 * 86_400_000;
    db.query("INSERT INTO sessions VALUES (?,?,?,?,?,?)").run("s1", "codex", "3.6.32", 1000, null, null);
    const ins = db.query("INSERT INTO events VALUES (?,?,?,?)");
    ins.run("s1", 1, inWindow - 600_000, JSON.stringify({ kind: "turn_end", stop_reason: "EndTurn", usage: { input_tokens: 1000, cached_input_tokens: 900, uncached_input_tokens: 100 } }));
    db.query("INSERT INTO turn_cache_facts VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)").run(
      "s1", 1000, 1, inWindow - 600_000, "codex", "3.6.32", "gpt-6.2-sol", "end_turn", "human", null, 0, 1, 1000, 900, null,
    );
    ins.run("s1", 2, inWindow - 400_000, JSON.stringify({ kind: "update", update: { sessionUpdate: "context_rolled_over" } }));
    ins.run("s1", 3, inWindow - 300_000, JSON.stringify({ kind: "update", update: { sessionUpdate: "context_cleared" } }));
    ins.run("s1", 4, inWindow - 100_000, JSON.stringify({ kind: "update", update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor: "human" }, content: { text: "after clear" } } }));
    ins.run("s1", 5, inWindow, JSON.stringify({ kind: "turn_end", stop_reason: "EndTurn", usage: { input_tokens: 2000, cached_input_tokens: 1800, uncached_input_tokens: 200 } }));
    db.exec("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT)");

    const audit = readCacheTelemetryAudit(dbPath, 14, now);
    assertEquals(audit.source, "events_fallback");
    assertEquals(audit.projection, "incomplete");
    assertEquals(audit.projection_complete, false);

    // With both facts it is complete, until a session moves: its new turns are
    // not in `events`, so nobody can say here whether their facts are missing.
    db.query("INSERT INTO turn_cache_facts VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)").run(
      "s1", 1000, 5, inWindow, "codex", "3.6.32", "gpt-6.2-sol", "end_turn", "human", null, 0, 1, 2000, 1800, null,
    );
    const mark = db.query("INSERT INTO settings VALUES (?, ?)");
    mark.run("transcript_ledger:in_use", "true");
    const whole = readCacheTelemetryAudit(dbPath, 14, now);
    assertEquals([whole.projection, whole.projection_complete, whole.moved_sessions], ["complete", true, 0]);
    mark.run("transcript_ledger:session:s1", '"moved"');
    const moved = readCacheTelemetryAudit(dbPath, 14, now);
    assertEquals(moved.source, "turn_cache_facts");
    assertEquals([moved.projection, moved.projection_complete, moved.moved_sessions], ["unknown", false, 1]);
    assertEquals(moved.providers[0]?.turns, 2);
    // The Store can say it, for the same window.
    for (const [answer, projection] of [
      [0, "complete"],
      [2, "incomplete"],
      [null, "unknown"],
    ] as const) {
      const asked: number[] = [];
      const told = readCacheTelemetryAudit(dbPath, 14, now, (since) => {
        asked.push(since);
        return answer;
      });
      assertEquals(asked, [now - 14 * 86_400_000]);
      assertEquals([told.projection, told.moved_turns_without_facts], [projection, answer]);
      assertEquals(told.source, "turn_cache_facts");
    }
    const projection = { schema: 1, sessions: [{ id: "s1", rows: [
      [6, now - 1, { kind: "turn_end" }],
    ] }] };
    // The Controller has already allowed for the newest turn's pending fact.
    const settled = readCacheTelemetryAudit(dbPath, 14, now, () => 0, projection);
    assertEquals([settled.projection, settled.providers[0]?.turns], ["complete", 2]);
    db.query("DELETE FROM turn_cache_facts WHERE turn_end_seq = 5").run();
    const missing = readCacheTelemetryAudit(dbPath, 14, now);
    assertEquals([missing.projection, missing.moved_sessions], ["incomplete", 1]);
    // The service writes new facts beside the database, and copies old ones there.
    db.query("ATTACH ? AS evals").run(join(dir, "evals.sqlite"));
    db.exec("CREATE TABLE evals.turn_cache_facts AS SELECT * FROM main.turn_cache_facts");
    db.query("INSERT INTO evals.turn_cache_facts VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)").run(
      "s1", 1000, 5, inWindow, "codex", "3.6.32", "gpt-6.2-sol", "end_turn", "human", null, 0, 1, 2000, 1800, null,
    );
    const both = readCacheTelemetryAudit(dbPath, 14, now, () => 0);
    assertEquals([both.projection, both.source], ["complete", "turn_cache_facts"]);
    assertEquals(both.providers[0]?.turns, 2);
    db.close();
    assertEquals(audit.providers[0]?.turns, 2);
    assertEquals(audit.providers[0]?.renewed_turns, 0);
    assertEquals(audit.shadow_ttl_curves.length, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("summarizeCacheTelemetryRows normalizes pre-0070 synthetic zero cache_write_tokens while preserving claude-code and third-party zeros", () => {
  const now = 1_795_000_000_000;
  const rows = [
    {
      session_key: "s1",
      occurred_at_ms: now - 10_000,
      provider: "codex",
      provider_version: "3.6.42",
      model: "gpt-6.2-sol",
      stop_reason: "EndTurn",
      prompt_origin: "human" as const,
      idle_gap_ms: null,
      renewed: false,
      usage_observed: true,
      inclusive_input_tokens: 1000,
      cached_read_tokens: 800,
      cache_write_tokens: 0,
      uncached_input_tokens: 200,
    },
    {
      session_key: "s2",
      occurred_at_ms: now - 10_000,
      provider: "claude-code",
      provider_version: "3.20.84",
      model: "opus",
      stop_reason: "EndTurn",
      prompt_origin: "human" as const,
      idle_gap_ms: null,
      renewed: false,
      usage_observed: true,
      inclusive_input_tokens: 1000,
      cached_read_tokens: 900,
      cache_write_tokens: 0,
      uncached_input_tokens: 100,
    },
    {
      session_key: "s3",
      occurred_at_ms: now - 10_000,
      provider: "third-party-acp",
      provider_version: "1.0.0",
      model: "custom",
      stop_reason: "EndTurn",
      prompt_origin: "human" as const,
      idle_gap_ms: null,
      renewed: false,
      usage_observed: true,
      inclusive_input_tokens: 1000,
      cached_read_tokens: 900,
      cache_write_tokens: 0,
      uncached_input_tokens: 100,
    },
  ];
  const audit = summarizeCacheTelemetryRows(rows, now, 14, "turn_cache_facts");
  const byProv = new Map(audit.providers.map((p) => [p.provider, p]));
  assertEquals(byProv.get("codex")?.observed_cache_write_turns, 0);
  assertEquals(byProv.get("codex")?.cache_write_tokens, null);
  assertEquals(byProv.get("claude-code")?.observed_cache_write_turns, 1);
  assertEquals(byProv.get("claude-code")?.cache_write_tokens, 0);
  assertEquals(byProv.get("third-party-acp")?.observed_cache_write_turns, 1);
  assertEquals(byProv.get("third-party-acp")?.cache_write_tokens, 0);
});

test("askController reports only a number that answers this question", () => {
  const dir = mkdtempSync(join(tmpdir(), "model-audit-"));
  try {
    const binary = join(dir, "controller");
    const ask = (body: string, home: string | undefined = "/home-ledger") => {
      writeFileSync(binary, `#!/bin/sh\n${body}\n`, { mode: 0o755 });
      return askController(binary, home, "/main.sqlite3")(1000);
    };
    const line = (count: string, since = 1000) =>
      `echo '{"moved_turns_without_facts":${count},"since_ms":${since},"until_ms":2000}'`;
    const expected =
      "model-audit cache-facts --database-url sqlite:///main.sqlite3 --home /home-ledger --since-ms 1000";
    assertEquals(ask(`[ "$*" = "${expected}" ] || exit 1\n${line("3")}`), 3);
    assertEquals(ask(line("0")), 0);
    const unknown = [line("null"), line("-1"), line("0", 999), "echo '{}'", "echo no", "exit 2"];
    for (const body of [...unknown, `${line("0")}; exit 1`]) assertEquals(ask(body), null);
    assertEquals(askController(binary, undefined, "/main.sqlite3")(1000), null);
    assertEquals(askController(undefined, "/home-ledger", "/main.sqlite3")(1000), null);
    assertEquals(askController(join(dir, "none"), "/home-ledger", "/main.sqlite3")(1000), null);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

import { askCompletedCalls, readCompletedCallCounts, readLedgerCalls } from "./field.ts";

test("direct call reports refuse a calls move before counting stale rows", () => {
  const dir = mkdtempSync(join(tmpdir(), "audit-move-"));
  const path = join(dir, "main.sqlite");
  const db = new Database(path);
  try {
    db.exec(`CREATE TABLE managed_agent_calls (state, document, request_document);
      INSERT INTO managed_agent_calls VALUES ('completed',
        '{"provider":"example","purpose":"review","configuration":{"model":"m"},"created_at_ms":1}', '{}');
      CREATE TABLE agent_api_operations(owner_user_id, operation_id, request_hash);
      INSERT INTO agent_api_operations VALUES ('matrix.moved','tasks','moved:g');`);
    assertEquals(readLedgerCalls(path, 0).length, 1);
    assertEquals(readCompletedCallCounts(path, 0, 2), { example: 1 });
    db.exec("INSERT INTO agent_api_operations VALUES ('matrix.moved','calls','moving:g')");
    for (const step of ["moving:g", "moved:g"]) {
      db.query("UPDATE agent_api_operations SET request_hash=? WHERE operation_id='calls'").run(
        step,
      );
      assertThrows(() => readLedgerCalls(path, 0), Error, "--controller");
      assertThrows(() => readCompletedCallCounts(path, 0, 2), Error, "--home");
    }
    assertEquals(
      readLedgerCalls(path, 0, ["review"], () => []),
      [],
    );
    assertEquals(
      readCompletedCallCounts(path, 0, 2, () => []),
      {},
    );
  } finally {
    db.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test("completed calls come from the Controller by page, or not at all", () => {
  const dir = mkdtempSync(join(tmpdir(), "model-audit-"));
  try {
    const binary = join(dir, "controller");
    const asks = (body: string) => {
      writeFileSync(binary, `#!/bin/sh\necho "$*" >> ${dir}/asked\n${body}\n`, { mode: 0o755 });
      return askCompletedCalls(binary, "/home-ledger", "/main.sqlite3")!;
    };
    const entry = (overrides: object) => ({
      created_at_ms: 1500,
      provider: "codex",
      purpose: "review",
      model: "m",
      effort: "high",
      risk: "routine",
      selection: null,
      tokens: 5,
      uncached: 1,
      ran_ms: 90_000,
      verdict: "approve",
      findings: 0,
      reused: false,
      ...overrides,
    });
    const page = (calls: object[], next: string | null, since = 1000) =>
      `echo '${JSON.stringify({ since_ms: since, calls, next })}'`;
    const first = page([entry({}), entry({ reused: true }), entry({ model: null })], "7");
    const second = page([entry({ created_at_ms: 2500, purpose: "analysis", ran_ms: null })], null);
    const ask = asks(`case "$*" in *"--after 7") ${second};; *) ${first};; esac`);
    const { created_at_ms: _, ran_ms: __, reused: ___, ...expected } = entry({});
    assertEquals(readLedgerCalls("/none", 1000, ["review"], ask), [{ ...expected, minutes: 1.5 }]);
    assertEquals(readLedgerCalls("/none", 1000, ["analysis"], ask)[0]?.minutes, null);
    assertEquals(readCompletedCallCounts("/none", 1000, 2000, ask), { codex: 2 });
    assertEquals(readCompletedCallCounts("/none", 1000, 3000, ask), { codex: 3 });
    const question =
      "model-audit completed-calls --database-url sqlite:///main.sqlite3 --home /home-ledger --since-ms 1000";
    // The window was read once, in two pages.
    assertEquals(
      readFileSync(join(dir, "asked"), "utf8"),
      `${question}\n${question} --after 7\n`,
    );
    const fails = (run: () => unknown) => {
      try {
        run();
        return false;
      } catch {
        return true;
      }
    };
    const wrong = ["exit 2", "echo no", "echo '{}'", page([], null, 999), page([], "7")];
    for (const body of wrong) assertEquals(fails(() => asks(body)(1000)), true);
    assertEquals(askCompletedCalls(undefined, undefined, "/main.sqlite3"), undefined);
    assertEquals(fails(() => askCompletedCalls(binary, undefined, "/main.sqlite3")), true);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("Controller measurements replace stale gateway and transcript rows", () => {
  const dir = mkdtempSync(join(tmpdir(), "audit-moved-"));
  try {
    const path = join(dir, "main.sqlite3");
    const db = new Database(path);
    db.exec(`CREATE TABLE settings(key TEXT);
      CREATE TABLE sessions(id TEXT,provider TEXT);
      CREATE TABLE events(session_id TEXT,seq INTEGER,ts_ms INTEGER,payload TEXT);
      INSERT INTO sessions VALUES ('s','fixture');
      INSERT INTO events VALUES ('s',1,1,'{"kind":"turn_end"}');`);
    db.close();
    const moved = {schema:1,sessions:[{id:"s",rows:[
      [0,1,{kind:"turn_end",usage:{input_tokens:4}}],
      [1,2,{kind:"turn_end",usage:{input_tokens:7}}],
    ]}]};
    const cache = readCacheTelemetryAudit(path,1,86400000,()=>2,moved);
    assertEquals([cache.moved_sessions,cache.providers[0]?.turns,cache.projection],[1,2,"incomplete"]);
    const stats = readDeepSeekGatewayStats(path,0,{provider:"deepseek",since_ms:0,
      rows:[{agent:"fixture",model_family:"sample",total_tokens:20,cache_hit:4,cache_miss:1}]});
    assertEquals([stats[0]?.median_total_tokens,stats[0]?.cache_hit_ratio],[20,0.8]);
  } finally { rmSync(dir,{recursive:true,force:true}); }
});
