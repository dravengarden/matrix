import { test } from "bun:test";
import assert from "node:assert/strict";
import {
  aggregatePassiveSpend,
  DEFAULT_USAGE_GROUP_BY,
  formatGroupApiCost,
  formatToolCharges,
  type PassiveSpendEntry,
} from "./passiveSpendModel";

const fixtureEntries: PassiveSpendEntry[] = [
  {
    receiptId: "rcpt-1",
    contributionKey: "turn:1",
    accountId: "acc-or",
    accountLabel: "OpenRouter API",
    providerKey: "openrouter",
    providerLabel: "OpenRouter",
    modelId: "claude-opus",
    modelLabel: "Claude Opus",
    agentId: "agt-1",
    agentLabel: "Primary Agent",
    downstreamHost: "anthropic",
    costProvenance: "reported",
    costUsdMicros: 125_000,
    billingMode: "api_usd",
    chargeKind: "turn",
    recordedAtMs: 1_000,
  },
  // Duplicate retry of rcpt-1/turn:1 must be deduplicated
  {
    receiptId: "rcpt-1",
    contributionKey: "turn:1",
    accountId: "acc-or",
    accountLabel: "OpenRouter API",
    providerKey: "openrouter",
    providerLabel: "OpenRouter",
    modelId: "claude-opus",
    modelLabel: "Claude Opus",
    agentId: "agt-1",
    agentLabel: "Primary Agent",
    downstreamHost: "anthropic",
    costProvenance: "reported",
    costUsdMicros: 125_000,
    billingMode: "api_usd",
    chargeKind: "turn",
    recordedAtMs: 1_001,
  },
  // Specialized Relace tool charge reconciled separately from turn count
  {
    receiptId: "rcpt-2",
    contributionKey: "tool:embed-1",
    accountId: "acc-relace",
    accountLabel: "Relace API",
    providerKey: "relace",
    providerLabel: "Relace",
    modelId: "relace-embed-v1",
    modelLabel: "Relace Embed v1",
    agentId: "agt-1",
    agentLabel: "Primary Agent",
    costProvenance: "estimated",
    costUsdMicros: 50_000,
    billingMode: "api_usd",
    chargeKind: "tool",
    recordedAtMs: 2_000,
  },
  // Unknown cost must never display as $0
  {
    receiptId: "rcpt-3",
    contributionKey: "turn:2",
    accountId: "acc-custom",
    accountLabel: "Custom Endpoint",
    costProvenance: "unknown",
    costUsdMicros: null,
    billingMode: "api_usd",
    chargeKind: "turn",
    recordedAtMs: 3_000,
  },
  // Subscription window stays separate from API USD
  {
    receiptId: "rcpt-4",
    contributionKey: "turn:3",
    accountId: "acc-sub",
    accountLabel: "Codex Subscription",
    providerKey: "openai",
    providerLabel: "OpenAI",
    modelId: "gpt-6.3-astra",
    modelLabel: "GPT-6.3-Astra",
    agentId: "agt-1",
    agentLabel: "Primary Agent",
    costProvenance: "unknown",
    costUsdMicros: null,
    billingMode: "subscription",
    chargeKind: "turn",
    recordedAtMs: 4_000,
  },
];

test("passive spend defaults to billing Account, deduplicates retries, and separates subscription from API USD", () => {
  assert.equal(DEFAULT_USAGE_GROUP_BY, "accounts");
  const rollup = aggregatePassiveSpend(fixtureEntries);
  assert.equal(rollup.deduplicatedCount, 4);
  assert.equal(rollup.duplicateDroppedCount, 1);

  const orGroup = rollup.groups.find((g) => g.key === "acc-or")!;
  assert.equal(orGroup.turns, 1);
  assert.equal(orGroup.toolCalls, 0);
  assert.equal(formatGroupApiCost(orGroup), "reported $0.13");
  assert.deepEqual(orGroup.servingHosts, [{ host: "anthropic", count: 1 }]);

  const relaceGroup = rollup.groups.find((g) => g.key === "acc-relace")!;
  assert.equal(relaceGroup.turns, 0);
  assert.equal(relaceGroup.toolCalls, 1);
  assert.equal(formatToolCharges(relaceGroup), "1 tool call · $0.05");

  const customGroup = rollup.groups.find((g) => g.key === "acc-custom")!;
  assert.equal(formatGroupApiCost(customGroup), "Unknown");
  assert.doesNotMatch(formatGroupApiCost(customGroup), /\$0/);

  const subGroup = rollup.groups.find((g) => g.key === "acc-sub")!;
  assert.equal(subGroup.subscriptionTurns, 1);
  assert.equal(subGroup.turns, 0);
  assert.equal(subGroup.apiReportedUsdMicros, 0);
});

test("passive spend switches across Providers, Models, and Agents while preserving missing historical dimensions", () => {
  const byProvider = aggregatePassiveSpend(fixtureEntries, "providers");
  assert.ok(
    byProvider.groups.some(
      (g) => g.key === "__unattributed__" && g.label === "Unattributed Provider",
    ),
  );
  assert.ok(byProvider.groups.some((g) => g.key === "openrouter"));

  const byModel = aggregatePassiveSpend(fixtureEntries, "models");
  assert.ok(
    byModel.groups.some((g) => g.key === "__unattributed__" && g.label === "Unattributed Model"),
  );
  assert.ok(byModel.groups.some((g) => g.key === "claude-opus"));

  const byAgent = aggregatePassiveSpend(fixtureEntries, "agents");
  assert.ok(
    byAgent.groups.some((g) => g.key === "__unattributed__" && g.label === "Unattributed Agent"),
  );
  const primary = byAgent.groups.find((g) => g.key === "agt-1")!;
  assert.equal(primary.turns, 1);
  assert.equal(primary.toolCalls, 1);
  assert.equal(primary.subscriptionTurns, 1);
});

test("passive spend renders reported $0.00 cost as reported $0.00 rather than Unknown", () => {
  const zeroEntries: PassiveSpendEntry[] = [
    {
      receiptId: "rcpt-zero-1",
      contributionKey: "turn:free",
      accountId: "acc-free",
      accountLabel: "Free Tier API",
      providerKey: "openrouter",
      providerLabel: "OpenRouter",
      modelId: "free-model",
      modelLabel: "Free Model",
      costProvenance: "reported",
      costUsdMicros: 0,
      billingMode: "api_usd",
      chargeKind: "turn",
      recordedAtMs: 5_000,
    },
    {
      receiptId: "rcpt-zero-2",
      contributionKey: "tool:free",
      accountId: "acc-free-tool",
      accountLabel: "Free Tool API",
      providerKey: "relace",
      providerLabel: "Relace",
      costProvenance: "reported",
      costUsdMicros: 0,
      billingMode: "api_usd",
      chargeKind: "tool",
      recordedAtMs: 5_001,
    },
  ];
  const rollup = aggregatePassiveSpend(zeroEntries);
  const turnGroup = rollup.groups.find((g) => g.key === "acc-free")!;
  assert.equal(turnGroup.apiReportedCount, 1);
  assert.equal(formatGroupApiCost(turnGroup), "reported $0.00");

  const toolGroup = rollup.groups.find((g) => g.key === "acc-free-tool")!;
  assert.equal(toolGroup.toolKnownCount, 1);
  assert.equal(formatGroupApiCost(toolGroup), "reported $0.00");
  assert.equal(formatToolCharges(toolGroup), "1 tool call · $0.00");
});
