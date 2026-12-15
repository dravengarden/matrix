import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { PassiveSpendPanel } from "./PassiveSpendPanel";
import { SupplySetupPanel } from "./SupplySetupPanel";
import type { SupplyOffering } from "./supplyModel";

const offerings: SupplyOffering[] = [
  {
    offeringId: "off-1",
    offeringRevision: 2,
    providerKey: "openrouter",
    providerLabel: "OpenRouter",
    modelId: "mdl-1",
    modelName: "Claude Opus",
    makerKey: "anthropic",
    runtimeLabel: "Pi",
    remoteId: "anthropic/claude-opus-4.6",
    task: "agentic",
    lineage: "exact",
    contextWindow: 200_000,
    dataPolicy: "zdr",
    zdrSupported: true,
    servingHosts: ["anthropic", "fireworks"],
    capabilities: { agentic: "verified" },
    protocol: "openai_chat",
  },
  {
    offeringId: "off-2",
    offeringRevision: 1,
    providerKey: "relace",
    providerLabel: "Relace",
    modelId: "mdl-2",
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

test("SupplySetupPanel renders 4-layer setup without retired Vendor product copy or Enable all", () => {
  const html = renderToStaticMarkup(
    createElement(SupplySetupPanel, {
      offerings,
      grants: [
        {
          grantId: "stg-1",
          agentId: "agt-1",
          agentRevision: 1,
          toolId: "relace.embed",
          toolRevision: 1,
          task: "embed",
          offeringId: "off-2",
          offeringRevision: 1,
          accountId: "acc-relace",
          entitlementId: "ent-1",
          expiresAtMs: 9_999_999,
          capUsdMicros: 2_000_000,
          spentUsdMicros: 150_000,
          heldUsdMicros: 50_000,
          revoked: false,
        },
      ],
    }),
  );
  assert.match(html, /Claude Opus · via OpenRouter · on Pi/);
  assert.match(html, /OpenRouter Serving Host &amp; ZDR pin/);
  assert.match(html, /Relace capped specialized tool grants/);
  assert.match(html, /Custom Endpoint \(Tier 3\)/);
  assert.doesNotMatch(html, /\bVendor\b/i);
  assert.doesNotMatch(html, /Enable all/i);
  assert.doesNotMatch(html, /Relace Embed v1/); // Non-agentic tool offering stays out of primary list
  // Without live controller callbacks, no password inputs or mutation buttons are rendered
  assert.doesNotMatch(html, /type="password"/);
  assert.doesNotMatch(html, /Save Custom Endpoint/);
  assert.doesNotMatch(html, /Issue specialized grant/);
  assert.doesNotMatch(html, /Save Serving Host pin/);
  assert.doesNotMatch(html, />Revoke</);
});

test("SupplySetupPanel mounts live controls and binds selected Agent currentRevision when handlers are provided", () => {
  const html = renderToStaticMarkup(
    createElement(SupplySetupPanel, {
      offerings,
      agents: [{ agentId: "agt-live", label: "Coder Agent", currentRevision: 7 }],
      onSubmitAccount: () => {},
      onSaveServingHostPin: () => {},
      onIssueRelaceGrant: () => {},
      onRevokeRelaceGrant: () => {},
      onSaveCustomEndpoint: () => {},
    }),
  );
  assert.match(html, /type="password"/);
  assert.match(html, /Coder Agent \(rev 7\)/);
  assert.match(html, /Save Serving Host pin/);
  assert.match(html, /Issue specialized grant/);
  assert.match(html, /Save Custom Endpoint/);
});

test("PassiveSpendPanel defaults to Accounts, renders all four switches, Serving Host chips, and Unknown instead of $0", () => {
  const html = renderToStaticMarkup(
    createElement(PassiveSpendPanel, {
      entries: [
        {
          receiptId: "r-1",
          contributionKey: "turn:1",
          accountId: "acc-or",
          accountLabel: "OpenRouter API",
          providerKey: "openrouter",
          providerLabel: "OpenRouter",
          modelId: "claude-opus",
          modelLabel: "Claude Opus",
          agentId: "agt-1",
          agentLabel: "Primary",
          downstreamHost: "anthropic",
          costProvenance: "reported",
          costUsdMicros: 250_000,
          billingMode: "api_usd",
          chargeKind: "turn",
          recordedAtMs: 1_000,
        },
        {
          receiptId: "r-2",
          contributionKey: "turn:2",
          accountId: "acc-unknown",
          accountLabel: "Custom Lab",
          costProvenance: "unknown",
          costUsdMicros: null,
          billingMode: "api_usd",
          chargeKind: "turn",
          recordedAtMs: 2_000,
        },
      ],
    }),
  );
  assert.match(html, /Accounts/);
  assert.match(html, /Providers/);
  assert.match(html, /Models/);
  assert.match(html, /Agents/);
  assert.match(html, /Serving Host: anthropic \(1\)/);
  assert.match(html, /Unknown/);
  assert.doesNotMatch(html, /\bVendor\b/i);
});

test("ServingHostPinBox renders Deny data collection + Clear pin and clearing a ZDR-derived pin resets all fields cleanly", async () => {
  const { buildServingHostPinInput, CLEAR_SERVING_HOST_PIN, ServingHostPinBox } = await import(
    "./SupplySetupSections"
  );
  const pinnedOffering: SupplyOffering = {
    ...offerings[0]!,
    servingHostPin: {
      pinnedHosts: ["anthropic"],
      allowFallbacks: false,
      requireZdr: true,
      dataCollectionDeny: true,
    },
  };
  const html = renderToStaticMarkup(
    createElement(ServingHostPinBox, {
      offering: pinnedOffering,
      onSaveServingHostPin: () => {},
    }),
  );
  assert.match(html, /Deny data collection/);
  assert.match(html, /data-deny-data-collection/);
  assert.match(html, /Clear pin/);
  assert.match(html, /data-clear-serving-host-pin/);

  // While ZDR is checked, dataCollectionDeny is forced on.
  assert.deepEqual(
    buildServingHostPinInput({
      pinnedHostsText: "anthropic",
      allowFallbacks: false,
      requireZdr: true,
      dataCollectionDeny: false,
    }),
    {
      pinnedHosts: ["anthropic"],
      allowFallbacks: false,
      requireZdr: true,
      dataCollectionDeny: true,
    },
  );
  // Unticking ZDR and Deny data collection + clearing hosts yields an empty pin (never latched by savedPin).
  assert.deepEqual(
    buildServingHostPinInput({
      pinnedHostsText: "",
      allowFallbacks: false,
      requireZdr: false,
      dataCollectionDeny: false,
    }),
    CLEAR_SERVING_HOST_PIN,
  );
  assert.deepEqual(CLEAR_SERVING_HOST_PIN, {
    pinnedHosts: [],
    allowFallbacks: false,
    requireZdr: false,
    dataCollectionDeny: false,
  });
});
