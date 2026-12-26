import { test } from "bun:test";
import assert from "node:assert/strict";
import { growth, inventorySource, writerNames } from "./check-session-mutation-inventory.ts";

test("records legacy mutation calls, scope locks, settings and raw backend SQL but not test writes", () => {
  const source = `
    fn update_pending() {
      let mut sessions = self.inner.sessions.lock();
      db.update_pending();
      hub.set_setting(SESSION_CONTEXT_PREFIX, value);
      let stmt = "UPDATE sessions SET queue = $1";
      let alternate = "INSERT INTO session_widget_interactions ...";
      tx.send(StoreWrite::UpdatePending { session_id });
    }
    #[cfg(test)]
    mod tests {
      fn test_only() { db.update_pending(); "DELETE FROM sessions"; }
    }
  `;
  const names = writerNames("fn update_pending() {} fn set_setting() {} fn list() {}");
  const counts = inventorySource(source, names);
  assert.deepEqual(counts, {
    "call:set_setting": 1,
    "call:update_pending": 1,
    "ordering:sessions": 1,
    "setting:SESSION_CONTEXT_PREFIX": 1,
    "sql:insert_into:session_widget_interactions": 1,
    "sql:update:sessions": 1,
    "store_write:UpdatePending": 1,
  });
});

test("existing legacy edges may disappear but new or growing edges fail", () => {
  const baseline = { "src/core.rs": { "call:update_pending": 1 } };
  assert.deepEqual(growth({}, baseline), []);
  assert.equal(growth({ "src/core.rs": { "call:update_pending": 2 } }, baseline).length, 1);
  assert.equal(growth({ "src/new.rs": { "call:update_pending": 1 } }, baseline).length, 1);
});

import { key, mainAccess, migrationAccess, report, scriptAccess } from "./main-store.ts";
import { rustCode, stripRustTests } from "./check-structure.ts";

function scan(source: string) {
  return mainAccess(
    "components/store/src/store/sample.rs",
    source,
    stripRustTests(rustCode(source)).code,
  );
}

test("Main groups reads, joins, quoted writes and macros by their enclosing Rust item", () => {
  const edges = scan(`
    // UPDATE machines SET status = 'ignore'
    const OLD: &str = "DELETE FROM sessions";
    macro_rules! save { () => { "INSERT OR IGNORE INTO provider_usage_producers VALUES (1)" } }
    impl SqliteStorage {
      fn load() { r#"SELECT * FROM users u JOIN "machines" m ON 1"#; }
      fn save() { save!(); run(OLD); "UPDATE main.\\\"machines\\\" SET status = ?"; }
      #[cfg(test)] fn seed() { "DELETE FROM users"; }
    }
    impl PostgresStorage {fn update() {"DELETE FROM sessions";}}
  `);
  assert.deepEqual(
    edges.filter((e) => !e.write).map((e) => [e.fn, e.table]),
    [
      ["SqliteStorage::load", "users"],
      ["SqliteStorage::load", "machines"],
    ],
  );
  assert.deepEqual(
    edges
      .filter((e) => e.fn === "SqliteStorage::save")
      .map((e) => e.table)
      .sort(),
    ["machines", "provider_usage_producers", "sessions"],
  );
  assert.equal(edges.filter((e) => e.write).length, 5);
  assert.match(report(edges), /Usage \(C\)\tdark\tmatrix\/usage-home/);
  assert.match(report(edges), /sample.rs:6\tSqliteStorage::load/);
});

test("a replacement write in the same file, a second call or a dynamic target cannot hide behind an old count", () => {
  const writes = (source: string) => {
    const counts: Record<string, number> = {};
    for (const edge of scan(source))
      if (edge.write) counts[key(edge)] = (counts[key(edge)] ?? 0) + 1;
    return { "sample.rs": counts };
  };
  const before = 'const PUT: &str = "UPDATE machines SET status=?"; fn work(){ query(PUT); }';
  const baseline = writes(before);
  for (const added of [
    before.replace("work", "other"),
    before.replace("status", "platform"),
    before.replace("query(PUT);", "query(PUT); query(PUT);"),
    'fn f(){format!("DELETE FROM {name}");}',
    'fn f(){concat!("INSERT INTO ", "users");}',
  ]) {
    assert.ok(growth(writes(added), baseline).length > 0, added);
    assert.ok(growth(writes(added), baseline, true).length > 0, added);
  }
  assert.deepEqual(growth(writes("\n" + before), baseline), []);
  assert.deepEqual(growth(writes('fn f(){"SELECT * FROM settings";}'), baseline), []);
});

test("Main shows the writer seam separately and identifies offline readers", () => {
  const source = "fn read(){Store::connect_read_only(url); let op=StoreWrite::AppendEvent(x);}";
  assert.deepEqual(
    scan(source).map((e) => [e.operation, e.write]),
    [
      ["open", false],
      ["StoreWrite", false],
    ],
  );
  const readers = scriptAccess(
    "tools/report.ts",
    'import { Database } from "bun:sqlite"; function read(){ db.query("SELECT id FROM sessions"); }',
  );
  assert.deepEqual(
    readers.map((e) => [e.fn, e.table]),
    [["read", "sessions"]],
  );
});

test("the SQLite schema has owners and its implicit purge is in the same inventory", async () => {
  const rows = await migrationAccess();
  assert.ok(
    rows.some((e) => e.write && e.table === "session_purges" && e.fn === "sessions_purged"),
  );
});

test("Main separates backend macro arguments and finds array return types", () => {
  const edges = scan(`
    archive!(archive_pg, sqlx::Postgres, "DELETE FROM users");
    archive!(archive_sqlite, sqlx::Sqlite, "DELETE FROM 'users'");
    fn digest() -> Result<[u8; 32]> { "SELECT * FROM sessions"; }
  `);
  assert.deepEqual(
    edges.map((e) => e.fn),
    ["archive_sqlite", "digest"],
  );
});

test("only the two moved-table updates on the ledger transaction stay out of Main", async () => {
  for (const [file, column, variable] of [
    ["ledger_place.rs", "restored", "query"],
    ["ledger_place/settle.rs", "generation", "moved"],
  ] as const) {
    const path = "components/store/src/store/" + file;
    const source = await Bun.file(path).text();
    const sql = "UPDATE {} SET " + column + "=?";
    const statement = `format!("${sql}", moved_table(D::NAME));`;
    const execute = `tx.execute(&${variable},`;
    const start = source.indexOf(statement);
    assert.ok(start >= 0 && source.indexOf(execute, start) > start);
    const writes = (text: string) =>
      mainAccess(path, text, stripRustTests(rustCode(text)).code).filter(
        (e) => e.write && e.sql === sql,
      ).length;
    assert.equal(writes(source), 0);
    assert.equal(
      writes(source.replace(statement, statement.replace("moved_table", "other_table"))),
      1,
    );
    const changed =
      source.slice(0, start) + source.slice(start).replace(execute, `db.execute(&${variable},`);
    assert.equal(writes(changed), 1);
    assert.equal(
      writes(source + `\nfn unrelated() { let ${variable} = ${statement} ${execute} [1]); }`),
      1,
    );
  }
});

test("only the ledger session purge loop stays out of Main", async () => {
  const path = "components/store/src/session_rows/purge.rs";
  const source = await Bun.file(path).text();
  const sql = "DELETE FROM {table} WHERE session_id=?";
  const writes = (text: string) =>
    mainAccess(path, text, stripRustTests(rustCode(text)).code).filter(
      (edge) => edge.write && edge.sql === sql,
    ).length;
  assert.equal(writes(source), 0);
  for (const changed of [
    source.replace("core_session_prompts", "sessions"),
    source.replace("tx: &Tx", "tx: &MainTx"),
    source.replace("super::{Tx,", "super::{MainTx as Tx,"),
    source.replace('session_id=?"),', 'session_id=?", table="sessions"),'),
    source.replace("tx.execute(", "db.execute("),
    source.replace("in TABLES", "in OTHER"),
    source + `\nfn another() { tx.execute(&format!("${sql}"), [session])?; }`,
  ]) {
    assert.equal(writes(changed), 1);
  }
});
