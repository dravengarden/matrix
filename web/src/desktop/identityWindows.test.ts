import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert";
import { DEFAULT_ABOUT_VALUES as defaults } from "../aboutPreferences";
import { applyUsageHostPlugins } from "../usageHostMap";
import { testFirstPartyHostPlugins } from "../testFirstPartyHostInventory.test";
import { visibleIdentities } from "./identityWindows";
import { observedWindows } from "../settings/v4/IdentityUsage";
import { vendorBadge } from "../IdentityCards";
import type { UsageAccountCard } from "../usageAccounts";

applyUsageHostPlugins(testFirstPartyHostPlugins());
function card(name: string, observed = 1): UsageAccountCard {
  return {
    id: name,
    group: "openai",
    title: name,
    identity: { name, id: "idn-" + name, source: name, vendor: "openai" },
    usage: {
      provider: "openai",
      source: "test",
      status: "available",
      observed_at_ms: observed,
      rate_limits: {
        rateLimitsByLimitId: {
          account: {
            primary: { usedPercent: 100, windowDurationMins: 300 },
            secondary: { usedPercent: 20, windowDurationMins: 10080 },
          },
        },
      },
    },
  };
}
test("visible Status Bar identities preserve legacy exclusions, session order, zero, and saved semantics", () => {
  const cards = [card("Lark"), card("Pika"), card("Husky")];
  const rows = visibleIdentities(
    cards,
    { ...defaults, usage_top_bar_hidden: ["Lark"], usage_windows: ["idn-Pika::auto::W::5h"] },
    "Husky",
  );
  assertEquals(
    rows.map((r) => r.account.id),
    ["Husky", "Pika"],
  );
  assertEquals(
    rows.map((r) =>
      "windows" in r.provider ? r.provider.windows?.map((w) => [w.periodLabel, w.remaining]) : [],
    ),
    [
      [
        ["5h", 0],
        ["W", 80],
      ],
      [
        ["W", 80],
        ["5h", 0],
      ],
    ],
  );
  assertEquals(
    visibleIdentities(cards, { ...defaults, usage_top_bar_hidden: ["idn-Husky"] }, "Husky").map(
      (r) => r.account.id,
    ),
    ["Lark", "Pika"],
  );
  assertEquals(
    ["google", "openai", "anthropic", "other"].map((v) => vendorBadge(v).letter),
    ["G", "O", "A", "other"],
  );
});
test("only verified matching observed pools share a window and newest valid readings win", () => {
  const a = card("a"),
    b = card("b", 2);
  assertEquals(observedWindows([a, b]).length, 4);
  for (const c of [a, b])
    c.native = {
      account_id: c.id,
      provider_id: "openai",
      refreshing: false,
      verified_pools: { account: "verified" },
    };
  const rows = observedWindows([a, b]);
  assertEquals(rows.length, 2);
  assertEquals(
    rows.map((r) => r.at),
    [2, 2],
  );
  assertEquals(rows[0]?.credentials.length, 2);
  b.usage.rate_limits = {
    rateLimitsByLimitId: { account: { primary: { windowDurationMins: 300 } } },
  };
  assertEquals(
    observedWindows([a, b]).map((r) => r.at),
    [1, 1],
  );
});

test("saved Identity order and Gemini meter survive reload without rounded window aliases", () => {
  const husky = card("Husky");
  husky.usage.provider = "antigravity";
  husky.usage.rate_limits = {
    rateLimitsByLimitId: {
      "0000-gemini-models": {
        limitName: "Gemini Models",
        primary: { usedPercent: 19, windowDurationMins: 10080 },
      },
      "0001-gemini-models": {
        limitName: "Gemini Models",
        primary: { usedPercent: 66, windowDurationMins: 300 },
      },
      "0002-gemini-models": {
        limitName: "Gemini Models",
        primary: { usedPercent: 99, windowDurationMins: 301 },
      },
      "0003-gemini-models": {
        limitName: "Gemini Models",
        primary: { usedPercent: 1, windowDurationMins: 43200 },
      },
    },
  };
  const sibling = { ...card("Other", 2), identity: husky.identity };
  const accounts = [card("Pika"), sibling, husky];
  const saved = JSON.parse(
    JSON.stringify({
      ...defaults,
      usage_order: ["idn-Husky", "idn-Pika"],
      usage_windows: ["idn-Husky::gemini::W::5h"],
    }),
  );
  const rows = visibleIdentities(accounts, saved);
  assertEquals(
    rows.map((row) => row.account.id),
    ["Husky", "Pika"],
  );
  const provider = rows[0]!.provider;
  assertEquals(
    "windows" in provider && provider.windows?.map((w) => [w.periodLabel, w.remaining]),
    [
      ["W", 81],
      ["5h", 34],
    ],
  );
  assertEquals(
    visibleIdentities(accounts, { ...saved, usage_top_bar_hidden: ["Husky::gemini"] }).map(
      (row) => row.account.id,
    ),
    ["Pika"],
  );
});
