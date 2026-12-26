import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { SOURCES } from "./check-claude-boundary.ts";
import { LISTS, nameDifferences, named, rows, vendorNames } from "./check-account-protection.ts";

const TABLE = "components/store/src/account_protection.rs";

test("the table is recorded in the boundary check", () => {
  assert.deepEqual(SOURCES["account-protection"], { files: [TABLE] });
});

test("rows are read from the table alone", async () => {
  assert.ok(rows(await readFile(TABLE, "utf8")).includes("claude-code"));
  assert.throws(() => rows('const OTHER: &[Row] = &["codex"];'), /no rows/);
});

test("a name that a list gains or loses is seen", async () => {
  const { path, item, names } = LISTS[0]!;
  const source = await readFile(path, "utf8");
  assert.deepEqual(vendorNames(source, item), [...names].sort());
  const without = source.replace('    "matrix-pi-anthropic",\n', "");
  assert.notDeepEqual(vendorNames(without, item), [...names].sort());
});

test("a name counts in code, not in comments, other text or tests", () => {
  const source = `
    // "claude-code"
    fn rule(meta: &Meta) -> bool { meta.provider == "claude-code" || native_only(&meta.provider) }
    fn native_only(provider: &str) -> bool { false }
    fn text() -> &'static str { "say \\"claude-code\\"" }
    #[cfg(test)]
    mod tests { fn one() { rule("claude-code"); } }
  `;
  assert.equal(named("a.rs", source), 2);
});

test("a new place fails, one that is gone does not", () => {
  const recorded = { "a.rs": { count: 2, why: "a reason" }, "b.rs": { count: 1, why: " " } };
  assert.equal(nameDifferences({ "a.rs": 3, "b.rs": 1, "c.rs": 1 }, recorded).length, 3);
  assert.deepEqual(nameDifferences({ "a.rs": 1 }, { "a.rs": recorded["a.rs"] }), []);
});
