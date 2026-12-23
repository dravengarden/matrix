import { test } from "bun:test";
import assert from "node:assert/strict";
import {
  compare,
  fields,
  postgresTables,
  rows,
  settingsKeys,
  sqliteTables,
  variants,
} from "./check-legacy-inventory.ts";

const INVENTORY = `# Inventory

## Durable tables

| Tables | Target | Stage |
| --- | --- | --- |
| \`a\`, \`b\` (\`not_a_name\`) | \`session\` | 7, 10 |
| \`c\` | Core | — |

## Memory

| Fields | Target |
| --- | --- |
| \`d\` | \`session\` |

All retire with Stages 7 and 8. The rest is text.

## Keys

| Keys | What they are | Target | Stage |
| --- | --- | --- | --- |
| \`e:<id>\` | Receipts | \`session\` | 7 |
`;

test("complete sections pass", () => {
  assert.deepEqual(compare("table", rows(INVENTORY, "Durable tables"), ["a", "b", "c"]), []);
  assert.deepEqual(compare("field", rows(INVENTORY, "Memory"), ["d"]), []);
  // Keys without a constant are listed for the reader.
  assert.deepEqual(compare("key", rows(INVENTORY, "Keys"), []), []);
  assert.throws(() => rows(INVENTORY, "Renamed"));
});

test("a new, a removed and an undecided name fail", () => {
  assert.deepEqual(compare("table", rows(INVENTORY, "Durable tables"), ["a", "c", "new"]), [
    "table b: does not exist",
    "table new: not in the inventory",
  ]);
  const undecided = INVENTORY.replace("| Core | — |", "|  | later |").replace("`a`, `b`", "`a`");
  assert.deepEqual(compare("table", rows(undecided, "Durable tables"), ["a", "c"]), [
    "table c: no target",
    "table c: no stage",
  ]);
  const twice = INVENTORY.replace("| `c` |", "| `a` |");
  assert.deepEqual(compare("table", rows(twice, "Durable tables"), ["a", "b"]), [
    "table a: listed twice",
  ]);
});

test("names are read from the code", () => {
  const source = `
struct Session {
    // comment: not a field
    pub(crate) one: Mutex<Vec<u8>>,
    two: u8,
}
enum StoreWrite {
    First { session_id: String },
    Second(Box<u8>),
    Third,
}`;
  assert.deepEqual(fields(source, "Session"), ["one", "two"]);
  assert.deepEqual(variants(source, "StoreWrite"), ["First", "Second", "Third"]);
  assert.deepEqual(settingsKeys('pub const A_PREFIX: &str = "a_key:";'), ["a_key"]);
});

test("dropped and renamed tables do not count", () => {
  const scripts = [
    "CREATE TABLE kept(id TEXT); CREATE TABLE gone(id TEXT); CREATE TABLE kept_next(id TEXT);",
    "DROP TABLE gone; DROP TABLE kept; ALTER TABLE kept_next RENAME TO kept;",
  ];
  assert.deepEqual(sqliteTables(scripts).sort(), ["_sqlx_migrations", "kept"]);
  assert.deepEqual(postgresTables(scripts).sort(), ["_sqlx_migrations", "kept"]);
});
