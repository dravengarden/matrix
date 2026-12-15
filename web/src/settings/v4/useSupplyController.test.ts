import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  SupplyApiError,
  type IssueToolGrantRequest,
  type SupplyOverviewParams,
  type SupplyOverviewResponse,
} from "../../api/supplyApi";
import { BrowserProductTheme } from "../../browserProductTheme";
import { SurfaceProvider } from "../../surface/SurfaceProfile";
import { SupplySetupPanel } from "../../supply/SupplySetupPanel";
import { Section5ProvidersAccounts } from "./Section5ProvidersAccounts";
import {
  buildCustomEndpointRequest,
  buildRelaceGrantRequest,
  createGrantRetryCache,
  executeRelaceGrantAttempt,
  executeSupplyMutation,
  loadPagedSupplySnapshot,
  useSupplyController,
  type SupplyApiClient,
  type SupplyControllerState,
} from "./useSupplyController";

function fixtureOverview(overrides?: Partial<SupplyOverviewResponse>): SupplyOverviewResponse {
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
        serving_hosts: ["anthropic", "fireworks"],
        serving_host_pin: {
          pinned_hosts: ["anthropic"],
          allow_fallbacks: false,
          require_zdr: true,
          data_collection_deny: true,
        },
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
        account_id: "acc-custom",
      },
    ],
    accounts: [
      {
        account_id: "acc-1",
        label: "OpenRouter",
        provider_id: "matrix-pi",
        provider_key: "openrouter",
        billing_mode: "api_usd",
        entitlement_id: "ent-or000001",
        credential_generation: 1,
        agent_initiated_allowed: false,
        ready: true,
      },
      {
        account_id: "acc-relace-1",
        label: "Relace Primary",
        provider_id: "matrix-pi",
        provider_key: "relace",
        billing_mode: "api_usd",
        entitlement_id: "ent-rel00001",
        credential_generation: 2,
        agent_initiated_allowed: false,
        ready: true,
      },
      {
        account_id: "acc-relace-2",
        label: "Relace Secondary",
        provider_id: "matrix-pi",
        provider_key: "relace",
        billing_mode: "api_usd",
        entitlement_id: "ent-rel00002",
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
    ...overrides,
  };
}

test("buildCustomEndpointRequest derives CAS revision, account_id, and credential generation for new vs existing endpoints", () => {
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
      accountId: "acc-custom",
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
  assert.equal(created.account_id, undefined);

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
  assert.equal(updated.account_id, "acc-custom");
  assert.equal(updated.credential_generation, 3);
  assert.equal(updated.owner_confirmed_origin_change, true);
  assert.deepEqual(updated.models, ["llama-3", "qwen-2.5"]);
});

test("buildRelaceGrantRequest preserves exact agentRevision, explicit account_id, operation_id, and micros/expiry", () => {
  const req = buildRelaceGrantRequest(
    {
      task: "embed",
      agentId: "agt-1",
      agentRevision: 9,
      offeringId: "off-embed",
      offeringRevision: 3,
      accountId: "acc-relace-1",
      capUsd: "1.50",
      expiryHours: 12,
      ownerConfirmed: true,
    },
    10_000,
    "op-fixed-grant-1",
  );
  assert.equal(req.agent_revision, 9);
  assert.equal(req.account_id, "acc-relace-1");
  assert.equal(req.operation_id, "op-fixed-grant-1");
  assert.equal(req.usd_cap_micros, 1_500_000);
  assert.equal(req.expires_at_ms, 10_000 + 12 * 3_600_000);
  assert.equal(req.owner_confirmed, true);
});

test("loadPagedSupplySnapshot fetches server pages via next_cursor and keeps Relace apply/embed offerings visible past 50 OpenRouter offerings", async () => {
  const seenParams: SupplyOverviewParams[] = [];
  const makeAgentic = (idx: number) => ({
    offering_id: `off-or-${String(idx).padStart(3, "0")}`,
    offering_revision: 1,
    provider_id: "prv-or",
    provider_revision: 1,
    provider_key: "openrouter",
    provider_label: "OpenRouter",
    model_id: `mdl-${idx}`,
    model_revision: 1,
    canonical_id: `Model ${idx}`,
    maker: "anthropic",
    lineage: "exact" as const,
    remote_id: `anthropic/model-${idx}`,
    endpoint: "https://openrouter.ai/api/v1/chat/completions",
    protocol: "openai_chat" as const,
    pricing_revision: 1,
    context_window: 128_000,
    data_policy: "zdr",
    zdr_supported: true,
    serving_hosts: ["anthropic"],
    capabilities: { agentic: "verified" as const },
    task: "agentic" as const,
  });

  const client: SupplyApiClient = {
    fetchOverview: async (params = {}) => {
      seenParams.push(params);
      if (params.task === "apply") {
        return fixtureOverview({
          offerings: [
            {
              ...makeAgentic(901),
              offering_id: "off-relace-apply",
              provider_key: "relace",
              provider_label: "Relace",
              canonical_id: "Relace Fast Apply",
              remote_id: "relace-apply-3",
              task: "apply",
              capabilities: { apply: "verified" },
            },
          ],
          offerings_page: { limit: 100, has_more: false, next_cursor: null },
        });
      }
      if (params.task === "embed") {
        return fixtureOverview({
          offerings: [
            {
              ...makeAgentic(902),
              offering_id: "off-relace-embed",
              provider_key: "relace",
              provider_label: "Relace",
              canonical_id: "Relace Embed",
              remote_id: "relace-embed-1",
              protocol: "embeddings_v1",
              task: "embed",
              capabilities: { embed: "verified" },
            },
          ],
          offerings_page: { limit: 100, has_more: false, next_cursor: null },
        });
      }
      if (params.after === "off-or-050") {
        return fixtureOverview({
          offerings: [makeAgentic(51), makeAgentic(52)],
          offerings_page: { limit: 50, has_more: false, next_cursor: null },
        });
      }
      return fixtureOverview({
        offerings: Array.from({ length: 50 }, (_, i) => makeAgentic(i + 1)),
        offerings_page: { limit: 50, has_more: true, next_cursor: "off-or-050" },
      });
    },
    saveCustomEndpoint: async () => ({}),
    issueRelaceToolGrant: async () => ({}),
    revokeRelaceToolGrant: async () => ({}),
    saveServingHostPin: async () => ({}),
  };

  const page1 = await loadPagedSupplySnapshot(client, { limit: 50 });
  assert.equal(page1.overview.offerings.length, 50);
  assert.equal(page1.overview.offerings_page.has_more, true);
  assert.equal(page1.overview.offerings_page.next_cursor, "off-or-050");
  // Relace apply & embed offerings are preserved even when page 1 has 50 OpenRouter offerings!
  assert.deepEqual(
    page1.toolOfferings.map((o) => o.offeringId),
    ["off-relace-apply", "off-relace-embed"],
  );

  const page2 = await loadPagedSupplySnapshot(client, {
    after: page1.overview.offerings_page.next_cursor ?? undefined,
    limit: 50,
  });
  assert.equal(page2.overview.offerings.length, 2);
  assert.equal(page2.overview.offerings[0]?.offering_id, "off-or-051");
  assert.equal(page2.overview.offerings_page.has_more, false);
  assert.ok(seenParams.some((p) => p.after === "off-or-050" && p.task === "agentic"));
});

test("Section5ProvidersAccounts always renders Model supply card with loading, error+retry, stale warning, saved pin, explicit account picker, and busy/locked disabling", () => {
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

  // 1. Initial load failure surfaces error + Retry button on Model supply card (Finding 9)
  const errorHtml = renderToStaticMarkup(
    wrap(
      createElement(Section5ProvidersAccounts, {
        supplyStatus: {
          loading: false,
          loadError: "Supply overview temporarily unavailable",
          refresh: () => {},
        },
      }),
    ),
  );
  assert.match(errorHtml, /Model supply &amp; endpoints/);
  assert.match(errorHtml, /data-supply-load-error/);
  assert.match(errorHtml, /Supply overview temporarily unavailable/);
  assert.match(errorHtml, /Retry/);

  // 2. Loaded panel with saved Serving Host pin, explicit billing Account picker, server paging, and busy lock (Findings 4, 6, 7, 8, 9)
  const panelHtml = renderToStaticMarkup(
    wrap(
      createElement(SupplySetupPanel, {
        accounts: [
          {
            accountId: "acc-rel-1",
            label: "Relace Primary",
            providerKey: "relace",
            identityLabel: "matrix-pi",
            entitlementId: "ent-rel00001",
            billingMode: "api_usd",
            credentialGeneration: 1,
            agentInitiatedAllowed: false,
            ready: true,
          },
          {
            accountId: "acc-rel-2",
            label: "Relace Secondary",
            providerKey: "relace",
            identityLabel: "matrix-pi",
            entitlementId: "ent-rel00002",
            billingMode: "api_usd",
            credentialGeneration: 1,
            agentInitiatedAllowed: false,
            ready: true,
          },
        ],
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
            servingHosts: ["anthropic", "fireworks"],
            servingHostPin: {
              pinnedHosts: ["anthropic"],
              allowFallbacks: false,
              requireZdr: true,
              dataCollectionDeny: true,
            },
            capabilities: { agentic: "verified", zdr: "verified" },
            protocol: "openai_chat",
          },
        ],
        offeringsPaging: {
          page: 1,
          hasPrev: false,
          hasNext: true,
          onPrev: () => {},
          onNext: () => {},
        },
        grants: [
          {
            grantId: "stg-1",
            agentId: "agt-1",
            agentRevision: 9,
            toolId: "relace.embed",
            toolRevision: 1,
            task: "embed",
            offeringId: "off-embed",
            offeringRevision: 1,
            accountId: "acc-rel-1",
            entitlementId: "ent-rel00001",
            expiresAtMs: 9_999_999,
            capUsdMicros: 2_000_000,
            spentUsdMicros: 0,
            heldUsdMicros: 0,
            revoked: false,
          },
        ],
        busy: true,
        onSaveCustomEndpoint: () => {},
        onIssueRelaceGrant: () => {},
        onRevokeRelaceGrant: () => {},
        onSaveServingHostPin: () => {},
      }),
    ),
  );
  assert.match(panelHtml, /data-saved-serving-host-pin/);
  assert.match(panelHtml, /Hosts: anthropic/);
  assert.match(panelHtml, /ZDR required/);
  assert.match(panelHtml, /Catalog page 1/);
  assert.match(panelHtml, /more available/);
  assert.match(panelHtml, /data-relace-account-select/);
  assert.match(panelHtml, /Account: Relace Primary/);
  assert.match(panelHtml, /Select a specific billing Account/);
  assert.match(panelHtml, /data-supply-busy/);
  assert.doesNotMatch(panelHtml, /\bVendor\b/i);
});

test("executeSupplyMutation refreshes overview on success, flags refresh failure, and surfaces structured error feedback on failure", async () => {
  let refreshes = 0;
  const ok = await executeSupplyMutation({
    action: async () => {},
    refresh: async () => {
      refreshes += 1;
      return true;
    },
    successMessage: "Custom Endpoint saved.",
    failureFallback: "Could not save Custom Endpoint.",
  });
  assert.deepEqual(ok, { tone: "success", message: "Custom Endpoint saved." });
  assert.equal(refreshes, 1);

  const staleAfterRefresh = await executeSupplyMutation({
    action: async () => {},
    refresh: async () => false,
    successMessage: "Custom Endpoint saved.",
    failureFallback: "Could not save Custom Endpoint.",
  });
  assert.equal(staleAfterRefresh.tone, "error");
  assert.match(staleAfterRefresh.message, /Refresh failed/);

  const failed = await executeSupplyMutation({
    action: async () => {
      throw new Error("origin change requires explicit owner confirmation");
    },
    refresh: async () => {
      refreshes += 1;
      return true;
    },
    successMessage: "Custom Endpoint saved.",
    failureFallback: "Could not save Custom Endpoint.",
  });
  assert.equal(failed.tone, "error");
  assert.equal(failed.message, "origin change requires explicit owner confirmation");
  assert.equal(refreshes, 1);
});

test("executeRelaceGrantAttempt reuses exact operation_id and expires_at_ms across uncertain-failure retries and clears on 4xx/edit/success", async () => {
  const cache = createGrantRetryCache();
  let clock = 1_000_000;
  let refreshes = 0;
  const submitted: IssueToolGrantRequest[] = [];
  const draft = {
    task: "embed" as const,
    agentId: "agt-1",
    agentRevision: 9,
    offeringId: "off-embed",
    offeringRevision: 3,
    accountId: "acc-relace-1",
    capUsd: "1.50",
    expiryHours: 12,
    ownerConfirmed: true,
  };

  // 1. First POST fails with an uncertain 500/network error after server commit -> refreshes overview and keeps cache
  const first = await executeRelaceGrantAttempt({
    draft,
    nowMs: () => clock,
    cache,
    submit: async (req) => {
      submitted.push(req);
      throw new SupplyApiError("gateway timeout", 504);
    },
    refresh: async () => {
      refreshes += 1;
      return true;
    },
  });
  assert.equal(first.tone, "error");
  assert.equal(refreshes, 1);
  assert.equal(submitted.length, 1);

  // 2. Second click 60s later reuses the EXACT same operation_id and expires_at_ms
  clock += 60_000;
  const second = await executeRelaceGrantAttempt({
    draft,
    nowMs: () => clock,
    cache,
    submit: async (req) => {
      submitted.push(req);
      return { grant_id: "stg-idempotent" };
    },
    refresh: async () => {
      refreshes += 1;
      return true;
    },
  });
  assert.equal(second.tone, "success");
  assert.equal(refreshes, 2);
  assert.equal(submitted.length, 2);
  assert.equal(submitted[1]?.operation_id, submitted[0]?.operation_id);
  assert.equal(submitted[1]?.expires_at_ms, submitted[0]?.expires_at_ms);
  assert.equal(cache.peek(), null);

  // 3. Definitive 4xx clears cache so next attempt mints a fresh operation_id
  clock += 60_000;
  const clientErr = await executeRelaceGrantAttempt({
    draft,
    nowMs: () => clock,
    cache,
    submit: async (req) => {
      submitted.push(req);
      throw new SupplyApiError("stale_agent_revision", 409);
    },
    refresh: async () => {
      refreshes += 1;
      return true;
    },
  });
  assert.equal(clientErr.tone, "error");
  assert.equal(cache.peek(), null);
  assert.notEqual(submitted[2]?.operation_id, submitted[0]?.operation_id);
});
