import { fittedGroups } from "../../ui/workbench/QuotaStrip";
import { test } from "bun:test";
import assert from "node:assert/strict";
import { compactQuotaAccountName, quotaReadings } from "../useDesktopShellChromeController";
import { applyUsageHostPlugins } from "../../usageHostMap";
import { testFirstPartyHostPlugins } from "../../testFirstPartyHostInventory.test";
import type { ProviderUsage } from "../../usageLimits";
applyUsageHostPlugins(testFirstPartyHostPlugins());

function card(usage: ProviderUsage) {
  return { id: "account-1", title: "Work", group: usage.provider, usage };
}
test("quota readings preserve actual account windows and vendor identity", () => {
  const usage: ProviderUsage = {
    provider: "openai",
    status: "available",
    source: "test",
    observed_at_ms: 1,
    rate_limits: {
      rateLimitsByLimitId: {
        account: {
          primary: {
            usedPercent: 6,
            windowDurationMins: 10080,
            resetsAt: Math.floor(Date.now() / 1000) + 3600,
          },
        },
      },
    },
  };
  const [reading] = quotaReadings([{ ...card(usage), title: "OpenAI · Pika" }]);
  assert.equal(reading?.id, "account-1");
  assert.equal(reading?.accountName, "Pika");
  assert.equal(reading?.tooltipName, "OpenAI · Pika");
  assert.equal(reading?.groups?.[0]?.windows[0]?.remaining, 94);
  assert.ok(reading?.groups?.[0]?.windows[0]?.resetIn);
});
test("metered balances are not invented percentages and unknown data remains absent", () => {
  const usage: ProviderUsage = {
    provider: "deepseek",
    status: "available",
    source: "test",
    observed_at_ms: 1,
    account: { balanceInfos: [{ currency: "USD", total_balance: "0" }] },
  };
  const [reading] = quotaReadings([card(usage)]);
  assert.equal(reading?.balance, "USD 0.000");
  assert.equal(reading?.groups, undefined);
  assert.deepEqual(quotaReadings([card({ ...usage, status: "unavailable" })]), []);
});

test("compact quota names retain only distinctive segments", () => {
  for (const [title, provider, expected] of [
    ["Claude · Lark", "Anthropic", "Lark"],
    ["Anthropic · Claude · Lark", "Anthropic", "Lark"],
    ["OpenAI · Pika", "OpenAI", "Pika"],
    ["Antigravity · Husky", "Antigravity", "Husky"],
    ["DeepSeek · Work", "DeepSeek", "Work"],
    ["CLAUDE CODE - Google / Gemini — Team · West", "Anthropic", "Team · West"],
    ["Custom · Work", "Custom", "Work"],
    ["Work", "OpenAI", "Work"],
    ["Anthropic · Claude", "Anthropic", "Claude"],
    ["DeepSeek", "DeepSeek", "DeepSeek"],
    ["", "OpenAI", "OpenAI"],
  ] as const) {
    assert.equal(compactQuotaAccountName(title, provider), expected);
  }
});

test("Antigravity quota readings show only the Gemini pool without a Gemini label", () => {
  const resetsAt = Math.floor(Date.now() / 1000) + 7200;
  const usage: ProviderUsage = {
    provider: "antigravity",
    status: "available",
    source: "test",
    observed_at_ms: 1,
    rate_limits: {
      rateLimitsByLimitId: {
        "0000-gemini-models": {
          limitName: "Gemini Models",
          primary: { usedPercent: 11, windowDurationMins: 300, resetsAt },
          secondary: { usedPercent: 26, windowDurationMins: 10080, resetsAt: resetsAt + 86400 },
        },
        "0100-claude-gpt": {
          limitName: "Claude and GPT models",
          primary: { usedPercent: 0, windowDurationMins: 300, resetsAt },
          secondary: { usedPercent: 50, windowDurationMins: 10080, resetsAt: resetsAt + 86400 },
        },
      },
    },
  };
  const [reading] = quotaReadings([{ ...card(usage), title: "Antigravity · Husky" }]);
  assert.equal(reading?.accountName, "Husky");
  assert.equal(reading?.groups?.length, 1);
  assert.equal(reading?.groups?.[0]?.label, "");
  assert.deepEqual(
    reading?.groups?.[0]?.windows.map((w) => [w.windowLabel, w.remaining]),
    [
      ["5h", 89],
      ["Weekly", 74],
    ],
  );
});

test("expired zero is stale detail while weekly remains the tightest fresh quota", () => {
  const now = 1800000000000;
  const account = card({
    provider: "openai",
    status: "available",
    source: "test",
    observed_at_ms: now - 1000,
    rate_limits: {
      rateLimitsByLimitId: {
        account: {
          primary: { usedPercent: 100, windowDurationMins: 300, resetsAt: now / 1000 },
          secondary: { usedPercent: 30, windowDurationMins: 10080, resetsAt: now / 1000 + 5000 },
        },
      },
    },
  });
  const read = (at: number) => quotaReadings([account], at)[0]!;
  assert.deepEqual(
    fittedGroups(read(now - 1), 2)[0]!.windows.map((w) => w.remaining),
    [0],
  );
  assert.equal(read(now).groups![0]!.windows[0]!.expired, true);
  for (const fit of [0, 2, 3])
    assert.deepEqual(
      fittedGroups(read(now), fit)[0]!.windows.map((w) => w.remaining),
      [70],
    );
  assert.deepEqual(fittedGroups(read(now + 5000000), 2), []);
});
