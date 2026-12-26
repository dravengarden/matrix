import { test } from "bun:test";
import { Database } from "bun:sqlite";
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { assert, assertEquals, assertThrows } from "./test-assert.ts";
import { extractHawkQuotaWindows, runOfflineReplay } from "./replay-supervisor-strategy.ts";

test("offline replay extracts deduplicated quota windows from a read-only SQLite copy and enforces R0 gates", () => {
  const dir = mkdtempSync(join(tmpdir(), "sup-replay-test-"));
  const dbPath = join(dir, "hawk-copy.sqlite3");
  try {
    const db = new Database(dbPath);
    db.run(
      `CREATE TABLE _sqlx_migrations(version INTEGER, success INTEGER);
       INSERT INTO _sqlx_migrations VALUES (123,1);
       CREATE TABLE agent_api_operations(owner_user_id TEXT);
       CREATE TABLE settings(key TEXT);
       CREATE TABLE sessions (id TEXT PRIMARY KEY, provider TEXT, last_usage TEXT);
       CREATE TABLE runtime_incidents (
         id TEXT PRIMARY KEY, occurred_at_ms INTEGER, recovered_at_ms INTEGER,
         classification TEXT, summary TEXT, session_id TEXT
       );
       CREATE TABLE provider_account_controls (
         provider_id TEXT, state TEXT, reason TEXT, until_ms INTEGER, updated_at_ms INTEGER
       );`,
    );
    const t0 = 1_797_700_000_000;
    db.run(`INSERT INTO sessions VALUES ('s1', 'antigravity', '{"context_used": 30000}')`);
    db.run(`INSERT INTO sessions VALUES ('s2', 'codex', '{"context_used": 120000}')`);
    // Paired session_command_error + runtime_failure 18ms apart -> must collapse to 1 window.
    db.run(
      `INSERT INTO runtime_incidents VALUES ('i1', ?, NULL, 'session_command_error', 'antigravity_backend_refusal:rate_limited', 's1')`,
      [t0],
    );
    db.run(
      `INSERT INTO runtime_incidents VALUES ('i2', ?, ?, 'runtime_failure', 'antigravity_backend_refusal:rate_limited', 's1')`,
      [t0 + 18, t0 + 620 * 60_000],
    );
    // Codex short 12m standstill window -> wait under default profile.
    db.run(
      `INSERT INTO runtime_incidents VALUES ('i3', ?, ?, 'runtime_failure', 'Internal error: {"codexErrorInfo":"usageLimitExceeded"}', 's2')`,
      [t0 + 100_000, t0 + 100_000 + 12 * 60_000],
    );
    // Auth 401 should NOT be treated as an ordinary quota window.
    db.run(
      `INSERT INTO runtime_incidents VALUES ('i4', ?, NULL, 'runtime_failure', 'Internal error: 401 {"type":"authentication_error","message":"invalid x-api-key"}', 's2')`,
      [t0 + 200_000],
    );
    db.close();

    const before = readFileSync(dbPath);
    const windows = extractHawkQuotaWindows(dbPath);
    assertEquals(windows.length, 2);
    assertEquals(windows[0]!.providerId, "antigravity");
    assertEquals(windows[0]!.observedStandstillMin, 620);
    assertEquals(windows[1]!.providerId, "codex");
    assertEquals(windows[1]!.observedStandstillMin, 12);

    const report = runOfflineReplay(dbPath);
    assert(report.labelledScenarioCount >= 50);
    assertEquals(report.hawkWindowsExtracted, 2);
    const defaultProfile = report.profiles.find((p) => p.profile === "default")!;
    assertEquals(defaultProfile.labelledMatched, defaultProfile.labelledTotal);
    assertEquals(defaultProfile.invariantViolations, 0);
    assert(defaultProfile.l1DeterministicPct >= 80);
    assertEquals(defaultProfile.hawkStandstillSavedMin, 620);
    assert(report.l3MaxPeakCostUsd <= 0.02);

    // Verify exported L3 requests contain zero real session/account identifiers.
    const wire = JSON.stringify(report.l3ExportedCases);
    assert(!wire.includes("sess-r0"));
    assert(!wire.includes("acct-ag-1"));
    assert(!wire.includes("acct-codex-1"));

    assertEquals(readFileSync(dbPath), before);
    const other = join(dir, "other.sqlite");
    for (const change of [
      "INSERT INTO agent_api_operations VALUES ('matrix.moved')",
      "INSERT INTO settings VALUES ('transcript_ledger:session:deleted')",
      "UPDATE _sqlx_migrations SET version=124",
      "DROP TABLE _sqlx_migrations",
    ]) {
      copyFileSync(dbPath, other);
      const fixture = new Database(other);
      try {
        fixture.run(change);
      } finally {
        fixture.close();
      }
      assertThrows(() => runOfflineReplay(other), Error, "pre-ledger snapshot");
    }
    assertThrows(() => runOfflineReplay(join(dir, "missing.sqlite")), Error, "pre-ledger snapshot");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
