import { test } from "bun:test";
import assert from "node:assert/strict";
import {
  fetchSupplyOverview,
  fetchSupplyPassiveSpend,
  issueRelaceToolGrant,
  mapSupplyOverview,
  revokeRelaceToolGrant,
  saveCustomEndpoint,
  saveServingHostPin,
  type SupplyOverviewResponse,
} from "./supplyApi";

function sampleOverview(): SupplyOverviewResponse {
  return {
    providers: [
      {
        provider_id: "prv-1",
        revision: 1,
        provider_key: "openrouter",
        descriptor_digest: "a".repeat(64),
        label: "OpenRouter",
        endpoint: "https://openrouter.ai",
      },
    ],
    models: [
      {
        model_id: "mdl-1",
        revision: 1,
        canonical_id: "Claude Opus",
        maker: "anthropic",
        lineage: "exact",
      },
    ],
    offerings: [
      {
        offering_id: "off-1",
        offering_revision: 3,
        provider_id: "prv-1",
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
        origin: "https://llm.example.org",
        path: "/v1/chat/completions",
        base_url: "https://llm.example.org/v1/chat/completions",
        protocol: "openai_chat",
        models: ["llama-3"],
        credential_generation: 2,
        descriptor_digest: "b".repeat(64),
        created_at_ms: 1_000,
      },
    ],
    accounts: [
      {
        account_id: "acc-or",
        label: "OpenRouter Personal",
        provider_id: "matrix-pi",
        provider_key: "openrouter",
        billing_mode: "api_usd",
        entitlement_id: "ent-acc-or",
        credential_generation: 1,
        agent_initiated_allowed: false,
        ready: true,
      },
    ],
    agents: [
      {
        agent_id: "agt-coder",
        label: "Coder",
        current_revision: 7,
        runtime: "pi",
        backend_id: "pi.openai_chat",
        account_id: "acc-or",
      },
    ],
    tool_grants: [
      {
        grant_id: "stg-1",
        task: "embed",
        tool_id: "relace.embed",
        tool_revision: 1,
        offering_id: "off-embed",
        offering_revision: 2,
        agent_id: "agt-coder",
        agent_revision: 7,
        account_id: "acc-relace",
        credential_generation: 1,
        entitlement_id: "ent-relace",
        usd_cap_micros: 2_500_000,
        spent_usd_micros: 120_000,
        held_usd_micros: 0,
        expires_at_ms: 9_999_999,
        revoked: false,
        created_at_ms: 1_000,
        revoked_at_ms: null,
      },
    ],
    serving_host_pins: [
      {
        scope_key: "offering:off-1@3",
        offering_id: "off-1",
        offering_revision: 3,
        pinned_hosts: ["anthropic"],
        allow_fallbacks: false,
        require_zdr: true,
        data_collection_deny: true,
        updated_at_ms: 2_000,
      },
    ],
  };
}

test("supplyApi routes all five supply endpoints with expected methods, paths, and error parsing", async () => {
  const calls: { url: string; method: string; body?: string }[] = [];
  const originalFetch = globalThis.fetch;
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    const method = init?.method ?? "GET";
    const body = typeof init?.body === "string" ? init.body : undefined;
    calls.push({ url, method, ...(body ? { body } : {}) });
    if (url.startsWith("/api/supply/overview")) {
      return new Response(JSON.stringify(sampleOverview()), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }
    if (url === "/api/supply/passive-spend") {
      return new Response(
        JSON.stringify({ spend_entries: [], total_rows: 0, truncated: false }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    }
    if (url === "/api/supply/custom-endpoints") {
      return new Response(JSON.stringify(sampleOverview().custom_endpoints[0]), {
        status: 201,
        headers: { "Content-Type": "application/json" },
      });
    }
    if (url === "/api/supply/tool-grants") {
      return new Response(JSON.stringify(sampleOverview().tool_grants[0]), {
        status: 201,
        headers: { "Content-Type": "application/json" },
      });
    }
    if (url === "/api/supply/tool-grants/stg-1/revoke") {
      return new Response(JSON.stringify({ ...sampleOverview().tool_grants[0], revoked: true }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }
    if (url === "/api/supply/serving-host-pins") {
      return new Response(
        JSON.stringify({ error: { code: "invalid_serving_host_pin", message: "ZDR unavailable" } }),
        { status: 400, headers: { "Content-Type": "application/json" } },
      );
    }
    return new Response("not found", { status: 404 });
  }) as unknown as typeof fetch;

  try {
    const overview = await fetchSupplyOverview({ providerId: "prv-1", task: "agentic", limit: 25 });
    assert.equal(overview.agents[0]?.current_revision, 7);

    const ep = await saveCustomEndpoint({
      provider_key: "custom-lab",
      label: "Lab Endpoint",
      base_url: "https://llm.example.org/v1/chat/completions",
      protocol: "openai_chat",
      models: ["llama-3"],
      api_token: "sk-test-token",
      owner_confirmed_origin_change: false,
    });
    assert.equal(ep.revision, 2);

    const grant = await issueRelaceToolGrant({
      owner_confirmed: true,
      agent_id: "agt-coder",
      agent_revision: 7,
      task: "embed",
      offering_id: "off-embed",
      offering_revision: 2,
      usd_cap_micros: 2_500_000,
      expires_at_ms: 9_999_999,
    });
    assert.equal(grant.grant_id, "stg-1");

    const revoked = await revokeRelaceToolGrant("stg-1", true);
    assert.equal(revoked.revoked, true);

    await assert.rejects(
      saveServingHostPin({
        offering_id: "off-1",
        offering_revision: 3,
        pinned_hosts: ["anthropic"],
        allow_fallbacks: false,
        require_zdr: true,
        data_collection_deny: true,
      }),
      /ZDR unavailable/,
    );

    const passive = await fetchSupplyPassiveSpend();
    assert.equal(passive.total_rows, 0);
    assert.equal(passive.truncated, false);

    assert.equal(calls[0]?.url, "/api/supply/overview?provider_id=prv-1&task=agentic&limit=25");
    assert.equal(calls[0]?.method, "GET");
    assert.equal(calls[1]?.url, "/api/supply/custom-endpoints");
    assert.equal(calls[1]?.method, "POST");
    assert.equal(calls[2]?.url, "/api/supply/tool-grants");
    assert.equal(calls[2]?.method, "POST");
    assert.equal(calls[3]?.url, "/api/supply/tool-grants/stg-1/revoke");
    assert.equal(calls[3]?.method, "POST");
    assert.equal(calls[4]?.url, "/api/supply/serving-host-pins");
    assert.equal(calls[4]?.method, "POST");
    assert.equal(calls[5]?.url, "/api/supply/passive-spend");
    assert.equal(calls[5]?.method, "GET");
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("mapSupplyOverview preserves exact agent currentRevision, redacted custom endpoints, and tool grants", () => {
  const mapped = mapSupplyOverview(sampleOverview());
  assert.equal(mapped.agents[0]?.currentRevision, 7);
  assert.equal(mapped.offerings[0]?.runtimeLabel, "Pi");
  assert.equal(mapped.offerings[0]?.zdrSupported, true);
  assert.equal(mapped.grants[0]?.capUsdMicros, 2_500_000);
  assert.equal(mapped.grants[0]?.agentRevision, 7);
  assert.equal(mapped.customEndpoints[0]?.origin, "https://llm.example.org");
  assert.equal(mapped.customEndpoints[0]?.credentialGeneration, 2);
  assert.ok(mapped.providers.some((p) => p.providerKey === "custom-lab"));
  assert.equal(mapped.servingHostPins[0]?.requireZdr, true);
  assert.deepEqual(mapped.offerings[0]?.servingHostPin?.pinnedHosts, ["anthropic"]);
  assert.equal(mapped.offerings[0]?.servingHostPin?.requireZdr, true);
});
