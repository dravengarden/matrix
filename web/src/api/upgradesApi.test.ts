import { test } from "bun:test";
import assert from "node:assert/strict";
import { fetchUpgradeOverview } from "./upgradesApi";
import { upgradeOverviewFixture } from "../upgrades/upgradeFixture";

test("upgrade overview accepts review extension plugin rows", async () => {
  const fixture = upgradeOverviewFixture();
  fixture.machines[0]!.plugins[0]!.plugin_kind = "review_extension";
  fixture.catalog_plugins[0]!.plugin_kind = "review_extension";
  const original = globalThis.fetch;
  try {
    globalThis.fetch = async () => Response.json(fixture);
    assert.equal((await fetchUpgradeOverview()).status, "ready");
  } finally {
    globalThis.fetch = original;
  }
});

test("upgrade overview checks rule metadata before displaying it", async () => {
  const report = upgradeOverviewFixture();
  const rules = {
    number: 7,
    commit: "a".repeat(40),
    generation: 9,
    switched_at_ms: 100,
    age_ms: 42123,
  };
  const original = globalThis.fetch;
  try {
    for (const change of [
      {},
      { commit: "invalid" },
      { age_ms: -1 },
      { number: 1.2 },
      { generation: 0 },
      { switched_at_ms: null },
    ]) {
      globalThis.fetch = async () => Response.json({ ...report, rules: { ...rules, ...change } });
      assert.equal(
        (await fetchUpgradeOverview()).status,
        Object.keys(change).length ? "error" : "ready",
      );
    }
  } finally {
    globalThis.fetch = original;
  }
});
