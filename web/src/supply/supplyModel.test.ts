import { test } from "bun:test";
import assert from "node:assert/strict";
import {
  BUILTIN_ADD_ACCOUNT_CATALOG,
  canOfferQuickCreateAgent,
  filterAndPageOfferings,
  formatSupplyLabel,
  isFencedManualOnlyOffering,
  isOfferingEligibleForDefault,
  searchAddAccountCatalog,
  validateCustomEndpointDraft,
  validateRelaceGrantDraft,
  validateServingHostPin,
  type SupplyOffering,
} from "./supplyModel";

function sampleOfferings(): SupplyOffering[] {
  return [
    {
      offeringId: "off-or-claude",
      offeringRevision: 1,
      providerKey: "openrouter",
      providerLabel: "OpenRouter",
      modelId: "mdl-claude",
      modelName: "Claude Opus",
      makerKey: "anthropic",
      runtimeLabel: "Pi",
      remoteId: "anthropic/claude-opus-4.6",
      task: "agentic",
      lineage: "exact",
      contextWindow: 200_000,
      dataPolicy: "zdr",
      zdrSupported: true,
      servingHosts: ["anthropic", "bedrock"],
      capabilities: { agentic: "verified" },
      protocol: "openai_chat",
    },
    {
      offeringId: "off-or-auto",
      offeringRevision: 1,
      providerKey: "openrouter",
      providerLabel: "OpenRouter",
      modelId: "mdl-auto",
      modelName: "OpenRouter Auto",
      makerKey: "openrouter",
      runtimeLabel: "Pi",
      remoteId: "openrouter/auto",
      task: "agentic",
      lineage: "unknown",
      contextWindow: 128_000,
      dataPolicy: "standard",
      zdrSupported: false,
      servingHosts: [],
      capabilities: { agentic: "discovered" },
      protocol: "openai_chat",
    },
    {
      offeringId: "off-relace-apply",
      offeringRevision: 1,
      providerKey: "relace",
      providerLabel: "Relace",
      modelId: "mdl-relace-apply",
      modelName: "Relace Apply 3",
      makerKey: "relace",
      runtimeLabel: "Pi",
      remoteId: "relace-apply-3",
      task: "apply",
      lineage: "exact",
      contextWindow: 32_768,
      dataPolicy: "standard",
      zdrSupported: false,
      servingHosts: [],
      capabilities: { apply: "verified" },
      protocol: "openai_chat",
    },
    {
      offeringId: "off-relace-embed",
      offeringRevision: 1,
      providerKey: "relace",
      providerLabel: "Relace",
      modelId: "mdl-relace-embed",
      modelName: "Relace Embed v1",
      makerKey: "relace",
      runtimeLabel: "Pi",
      remoteId: "relace-embed-v1",
      task: "embed",
      lineage: "exact",
      contextWindow: 8192,
      dataPolicy: "standard",
      zdrSupported: false,
      servingHosts: [],
      capabilities: { embed: "verified" },
      protocol: "embeddings_v1",
    },
  ];
}

test("req-v2p908 canonical label omits via when maker equals provider and shows via otherwise", () => {
  assert.equal(
    formatSupplyLabel({
      modelName: "Claude Opus",
      makerKey: "anthropic",
      providerKey: "anthropic",
      providerLabel: "Anthropic",
      runtimeLabel: "Claude Code",
    }),
    "Claude Opus · on Claude Code",
  );
  assert.equal(
    formatSupplyLabel({
      modelName: "DeepSeek",
      makerKey: "deepseek",
      providerKey: "cloudflare-workers-ai",
      providerLabel: "Cloudflare",
      runtimeLabel: "Pi",
    }),
    "DeepSeek · via Cloudflare · on Pi",
  );
  assert.equal(
    formatSupplyLabel({
      modelName: "Claude Opus",
      makerKey: "anthropic",
      providerKey: "openrouter",
      providerLabel: "OpenRouter",
      runtimeLabel: "Pi",
    }),
    "Claude Opus · via OpenRouter · on Pi",
  );
});

test("Add account unified search returns DeepSeek direct, Cloudflare Workers AI, and OpenRouter", () => {
  const deepseekMatches = searchAddAccountCatalog("DeepSeek", BUILTIN_ADD_ACCOUNT_CATALOG).map(
    (p) => p.providerKey,
  );
  assert.deepEqual(deepseekMatches, ["deepseek", "cloudflare-workers-ai", "openrouter"]);

  const cloudflare = BUILTIN_ADD_ACCOUNT_CATALOG.find(
    (p) => p.providerKey === "cloudflare-workers-ai",
  )!;
  assert.deepEqual(
    cloudflare.schemaFields.map((f) => f.key),
    ["account_id", "api_token"],
  );
});

test("primary surface shows only agentic Offerings and tools surface isolates Apply/Embed", () => {
  const offerings = sampleOfferings();
  const primary = filterAndPageOfferings(offerings, { surface: "primary", page: 1, pageSize: 10 });
  assert.deepEqual(
    primary.items.map((o) => o.offeringId),
    ["off-or-claude", "off-or-auto"],
  );
  const tools = filterAndPageOfferings(offerings, { surface: "tools", page: 1, pageSize: 10 });
  assert.deepEqual(
    tools.items.map((o) => o.offeringId),
    ["off-relace-apply", "off-relace-embed"],
  );
});

test("openrouter/auto is fenced manual-only and ineligible for quick Create Agent default", () => {
  const [claude, auto] = sampleOfferings();
  assert.equal(isFencedManualOnlyOffering(claude!), false);
  assert.equal(isOfferingEligibleForDefault(claude!), true);
  assert.equal(isFencedManualOnlyOffering(auto!), true);
  assert.equal(isOfferingEligibleForDefault(auto!), false);

  assert.equal(canOfferQuickCreateAgent([claude!, auto!], "off-or-auto@1"), false);
  assert.equal(canOfferQuickCreateAgent([claude!, auto!], "off-or-claude@1"), true);
});

test("OpenRouter Serving Host and ZDR pin validation fails closed on relaxation or unenforceable pins", () => {
  const [claude, auto] = sampleOfferings();
  assert.equal(
    validateServingHostPin(claude!, {
      pinnedHosts: ["anthropic"],
      allowFallbacks: false,
      requireZdr: true,
      dataCollectionDeny: true,
    }).ok,
    true,
  );
  assert.equal(
    validateServingHostPin(claude!, {
      pinnedHosts: ["anthropic"],
      allowFallbacks: true,
      requireZdr: true,
      dataCollectionDeny: true,
    }).ok,
    false,
  );
  assert.equal(
    validateServingHostPin(claude!, {
      pinnedHosts: ["unknown-host"],
      allowFallbacks: false,
      requireZdr: false,
      dataCollectionDeny: false,
    }).ok,
    false,
  );
  assert.equal(
    validateServingHostPin(auto!, {
      pinnedHosts: [],
      allowFallbacks: false,
      requireZdr: true,
      dataCollectionDeny: true,
    }).ok,
    false,
  );
});

test("Relace specialized grant draft requires finite USD cap, expiry, and explicit owner confirmation", () => {
  assert.equal(
    validateRelaceGrantDraft({
      task: "embed",
      agentId: "agt-1",
      agentRevision: 1,
      offeringId: "off-relace-embed",
      offeringRevision: 1,
      capUsd: "1.50",
      expiryHours: 12,
      ownerConfirmed: true,
    }).ok,
    true,
  );
  assert.equal(
    validateRelaceGrantDraft({
      task: "embed",
      agentId: "agt-1",
      agentRevision: 1,
      offeringId: "off-relace-embed",
      offeringRevision: 1,
      capUsd: "0",
      expiryHours: 12,
      ownerConfirmed: true,
    }).ok,
    false,
  );
  assert.equal(
    validateRelaceGrantDraft({
      task: "apply",
      agentId: "agt-1",
      agentRevision: 1,
      offeringId: "off-relace-apply",
      offeringRevision: 1,
      capUsd: "5.00",
      expiryHours: 12,
      ownerConfirmed: false,
    }).ok,
    false,
  );
});

test("Custom Endpoint validation blocks SSRF, reserved hosts, protected keys, and unconfirmed origin changes", () => {
  assert.equal(
    validateCustomEndpointDraft({
      providerKey: "custom-lab",
      label: "Lab",
      baseUrl: "https://llm.example.org/v1/chat/completions",
      protocol: "openai_chat",
      apiKey: "opaque-key",
      modelsText: "lab-1, lab-2",
      ownerConfirmedOriginChange: false,
      freshKeyProvided: true,
    }).ok,
    true,
  );
  for (const badUrl of [
    "http://llm.example.org/v1",
    "https://127.0.0.1/v1",
    "https://api.anthropic.com/v1/messages",
    "https://gateway.ai.cloudflare.com/v1",
    "https://user@llm.example.org/v1",
  ]) {
    assert.equal(
      validateCustomEndpointDraft({
        providerKey: "custom-lab",
        label: "Lab",
        baseUrl: badUrl,
        protocol: "openai_chat",
        apiKey: "opaque-key",
        modelsText: "lab-1",
        ownerConfirmedOriginChange: false,
        freshKeyProvided: true,
      }).ok,
      false,
      badUrl,
    );
  }
  // Origin change requires fresh key AND owner confirmation.
  assert.equal(
    validateCustomEndpointDraft({
      providerKey: "custom-lab",
      label: "Lab",
      baseUrl: "https://two.example.org/v1/chat/completions",
      protocol: "openai_chat",
      apiKey: "fresh-key",
      modelsText: "lab-1",
      previousOrigin: "https://one.example.org",
      ownerConfirmedOriginChange: false,
      freshKeyProvided: true,
    }).ok,
    false,
  );
  assert.equal(
    validateCustomEndpointDraft({
      providerKey: "custom-lab",
      label: "Lab",
      baseUrl: "https://two.example.org/v1/chat/completions",
      protocol: "openai_chat",
      apiKey: "fresh-key",
      modelsText: "lab-1",
      previousOrigin: "https://one.example.org",
      ownerConfirmedOriginChange: true,
      freshKeyProvided: true,
    }).ok,
    true,
  );
  // Keyless same-origin edit is rejected explicitly rather than failing silently server-side (Finding 12).
  const keylessSameOrigin = validateCustomEndpointDraft({
    providerKey: "custom-lab",
    label: "Lab Updated",
    baseUrl: "https://one.example.org/v2/chat/completions",
    protocol: "openai_chat",
    apiKey: "",
    modelsText: "lab-1",
    previousOrigin: "https://one.example.org",
    ownerConfirmedOriginChange: false,
    freshKeyProvided: false,
  });
  assert.equal(keylessSameOrigin.ok, false);
  assert.ok(
    keylessSameOrigin.errors.some((err) => err.includes("Vault API key is required")),
  );
});
