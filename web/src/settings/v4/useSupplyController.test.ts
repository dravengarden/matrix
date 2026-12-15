import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { SupplyOverviewResponse } from "../../api/supplyApi";
import { BrowserProductTheme } from "../../browserProductTheme";
import { SurfaceProvider } from "../../surface/SurfaceProfile";
import { Section5ProvidersAccounts } from "./Section5ProvidersAccounts";
import {
  buildCustomEndpointRequest,
  buildRelaceGrantRequest,
  executeSupplyMutation,
  useSupplyController,
  type SupplyApiClient,
  type SupplyControllerState,
} from "./useSupplyController";

function fixtureOverview(): SupplyOverviewResponse {
  return {
    providers: [],
    models: [],
    offerings: [
      {
        offering_id: "off-or",
        offering_revision: 2,
        provider_id: "prv-or",
        provider_revision: 1,
        provider_key: "openrouter",
        provider_label: "OpenRouter",
        model_id: "mdl-1",
        model_revision: 1,
        canonical_id: "Claude Opus",
        maker: "anthropic",
        lineage: "exact",
        remote_id: "anthropic/claude-opus-4.6",
        endpoint: "https://openrouter.ai/api/v1/chat/completions",
        protocol: "openai_chat",
        pricing_revision: 1,
        context_window: 200_000,
        data_policy: "zdr",
        zdr_supported: true,
        serving_hosts: ["anthropic"],
        capabilities: { agentic: "verified", zdr: "verified" },
        task: "agentic",
      },
    ],
    offerings_page: { limit: 50, has_more: false, next_cursor: null },
    custom_endpoints: [
      {
        provider_id: "prv-custom",
        provider_revision: 2,
        provider_key: "custom-lab",
        revision: 2,
        label: "Lab Endpoint",
        origin: "https://llm-a.example.org",
        path: "/v1/chat/completions",
        base_url: "https://llm-a.example.org/v1/chat/completions",
        protocol: "openai_chat",
        models: ["llama-3"],
        credential_generation: 2,
        descriptor_digest: "c".repeat(64),
        created_at_ms: 1_000,
      },
    ],
    accounts: [
      {
        account_id: "acc-1",
        label: "OpenRouter",
        provider_id: "matrix-pi",
        provider_key: "openrouter",
        billing_mode: "api_usd",
        entitlement_id: "ent-acc-1",
        credential_generation: 1,
        agent_initiated_allowed: false,
        ready: true,
      },
    ],
    agents: [
      {
        agent_id: "agt-1",
        label: "Primary Coder",
        current_revision: 9,
        runtime: "pi",
        backend_id: "pi.openai_chat",
        account_id: "acc-1",
      },
    ],
    tool_grants: [],
    serving_host_pins: [],
  };
}

test("buildCustomEndpointRequest derives CAS revision and credential generation for new vs existing endpoints", () => {
  const existing = [
    {
      providerId: "prv-custom",
      providerRevision: 2,
      providerKey: "custom-lab",
      revision: 2,
      label: "Lab Endpoint",
      origin: "https://llm-a.example.org",
      path: "/v1/chat/completions",
      baseUrl: "https://llm-a.example.org/v1/chat/completions",
      protocol: "openai_chat" as const,
      models: ["llama-3"],
      credentialGeneration: 2,
      descriptorDigest: "c".repeat(64),
    },
  ];

  const created = buildCustomEndpointRequest(
    {
      providerKey: "new-lab",
      label: "New Lab",
      baseUrl: "https://new.example.org/v1/chat/completions",
      protocol: "openai_chat",
      apiKey: "sk-new",
      modelsText: "model-a, model-b",
      ownerConfirmedOriginChange: false,
      freshKeyProvided: true,
    },
    existing,
  );
  assert.equal(created.expected_revision, 0);
  assert.equal(created.credential_generation, 1);
  assert.deepEqual(created.models, ["model-a", "model-b"]);
  assert.equal(created.provider_id, undefined);

  const updated = buildCustomEndpointRequest(
    {
      providerKey: "custom-lab",
      label: "Moved Lab",
      baseUrl: "https://llm-b.example.org/v1/chat/completions",
      protocol: "openai_chat",
      apiKey: "sk-rotated",
      modelsText: "llama-3\nqwen-2.5",
      previousOrigin: "https://llm-a.example.org",
      ownerConfirmedOriginChange: true,
      freshKeyProvided: true,
    },
    existing,
  );
  assert.equal(updated.expected_revision, 2);
  assert.equal(updated.provider_id, "prv-custom");
  assert.equal(updated.provider_revision, 2);
  assert.equal(updated.credential_generation, 3);
  assert.equal(updated.owner_confirmed_origin_change, true);
  assert.deepEqual(updated.models, ["llama-3", "qwen-2.5"]);
});

test("buildRelaceGrantRequest preserves exact agentRevision (never hardcoded 1) and computes micros/expiry", () => {
  const req = buildRelaceGrantRequest(
    {
      task: "embed",
      agentId: "agt-1",
      agentRevision: 9,
      offeringId: "off-embed",
      offeringRevision: 3,
      capUsd: "1.50",
      expiryHours: 12,
      ownerConfirmed: true,
    },
    10_000,
  );
  assert.equal(req.agent_revision, 9);
  assert.equal(req.usd_cap_micros, 1_500_000);
  assert.equal(req.expires_at_ms, 10_000 + 12 * 3_600_000);
  assert.equal(req.owner_confirmed, true);
});

test("useSupplyController stays safely gated before overview loads and never leaks Vendor copy in Section5ProvidersAccounts", () => {
  let observed: SupplyControllerState | undefined;
  const noopClient: SupplyApiClient = {
    fetchOverview: async () => fixtureOverview(),
    saveCustomEndpoint: async () => ({}),
    issueRelaceToolGrant: async () => ({}),
    revokeRelaceToolGrant: async () => ({}),
    saveServingHostPin: async () => ({}),
  };
  function Probe() {
    observed = useSupplyController({ enabled: false, client: noopClient });
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  assert.equal(observed?.supplyProps, undefined);
  assert.equal(observed?.loadError, null);

  const wrap = (node: React.ReactElement) =>
    createElement(SurfaceProvider, null, createElement(BrowserProductTheme, { children: node }));

  // Section5ProvidersAccounts gates SupplySetupPanel when supplyProps is unavailable (SSR / load failure)
  const gatedHtml = renderToStaticMarkup(wrap(createElement(Section5ProvidersAccounts, {})));
  assert.doesNotMatch(gatedHtml, /Model supply &amp; endpoints/);

  // Section5ProvidersAccounts mounts Model supply & endpoints card when live supplyProps are present
  const liveHtml = renderToStaticMarkup(
    wrap(
      createElement(Section5ProvidersAccounts, {
        supplyProps: {
          agents: [{ agentId: "agt-1", label: "Primary Coder", currentRevision: 9 }],
          offerings: [
            {
              offeringId: "off-or",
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
              servingHosts: ["anthropic"],
              capabilities: { agentic: "verified", zdr: "verified" },
              protocol: "openai_chat",
            },
          ],
          customEndpoints: [
            {
              providerId: "prv-custom",
              providerRevision: 2,
              providerKey: "custom-lab",
              revision: 2,
              label: "Lab Endpoint",
              origin: "https://llm-a.example.org",
              path: "/v1/chat/completions",
              baseUrl: "https://llm-a.example.org/v1/chat/completions",
              protocol: "openai_chat",
              models: ["llama-3"],
              credentialGeneration: 2,
              descriptorDigest: "c".repeat(64),
            },
          ],
          onSaveCustomEndpoint: () => {},
          onIssueRelaceGrant: () => {},
          onRevokeRelaceGrant: () => {},
          onSaveServingHostPin: () => {},
        },
      }),
    ),
  );
  assert.match(liveHtml, /Model supply &amp; endpoints/);
  assert.doesNotMatch(liveHtml, /\bVendor\b/i);
});

test("executeSupplyMutation refreshes overview on success and surfaces structured error feedback on failure", async () => {
  let refreshes = 0;
  const ok = await executeSupplyMutation({
    action: async () => {},
    refresh: async () => {
      refreshes += 1;
    },
    successMessage: "Custom Endpoint saved.",
    failureFallback: "Could not save Custom Endpoint.",
  });
  assert.deepEqual(ok, { tone: "success", message: "Custom Endpoint saved." });
  assert.equal(refreshes, 1);

  const failed = await executeSupplyMutation({
    action: async () => {
      throw new Error("origin change requires explicit owner confirmation");
    },
    refresh: async () => {
      refreshes += 1;
    },
    successMessage: "Custom Endpoint saved.",
    failureFallback: "Could not save Custom Endpoint.",
  });
  assert.deepEqual(failed, {
    tone: "error",
    message: "origin change requires explicit owner confirmation",
  });
  assert.equal(refreshes, 1);
});
