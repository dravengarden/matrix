import { test } from "bun:test";
import assert from "node:assert/strict";
import claudeCodeHost from "./claude-code/host.json" with { type: "json" };
import { accountView, KNOWN_PLANS } from "./claude-code/collector/index.js";
import { collectorTargets, group } from "./claude-deepseek/collector/index.js";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  appServerOptions as codexAppServerOptions,
  collect as collectCodex,
  parseTranslations as parseCodexTranslations,
  REFRESH_REFUSED_URL as CODEX_REFRESH_REFUSED_URL,
  TRANSLATION_OUTPUT_SCHEMA as CODEX_TRANSLATION_SCHEMA,
  reset as resetCodex,
  isTokenExpired as codexTokenExpired,
  nearestCredit as nearestCodexCredit,
  readLines as codexLines,
} from "./codex/collector/index.js";
import billingCapture from "./grok-billing-cli.fixture.json" with { type: "json" };
import {
  AuthenticationRequired,
  activePlan,
  billingProjection,
  collectWithoutRefresh as collectGrokWithoutRefresh,
  credentialFromJson,
  encodeStringField,
  GROK_CLI_VERSION,
  handle as handleGrok,
  nearestCredit as nearestGrokCredit,
  readLines as grokLines,
  settingsPlan,
} from "./grok/collector/index.js";
import codexDeclaration from "./codex/collector/portable-account.json" with { type: "json" };
import grokDeclaration from "./grok/collector/portable-account.json" with { type: "json" };
import grokHost from "./grok/host.json" with { type: "json" };
import grokProvider from "./grok/provider.json" with { type: "json" };

function equal(actual, expected, message) {
  const left = JSON.stringify(actual);
  const right = JSON.stringify(expected);
  if (left !== right) {
    throw new Error(`${message}: got ${left}, expected ${right}`);
  }
}

for (const [provider, readLines] of [
  ["Codex", codexLines],
  ["Grok", grokLines],
]) {
  test(`${provider} collector reads fragmented UTF-8 JSON RPC without nonstandard stream globals`, async () => {
    const bytes = new TextEncoder().encode('{"id":1,"result":"中文"}\r\n{"id":2}\n{"id":3}');
    const stream = new ReadableStream({
      start(controller) {
        for (const byte of bytes) controller.enqueue(new Uint8Array([byte]));
        controller.close();
      },
    });
    const messages = [];
    for await (const line of readLines(stream)) messages.push(JSON.parse(line));
    equal(messages, [{ id: 1, result: "中文" }, { id: 2 }, { id: 3 }], "RPC messages");
  });
}

test("Codex reset selection is deterministic and ignores unavailable credits", () => {
  equal(
    nearestCodexCredit({
      rateLimitResetCredits: {
        credits: [
          { id: "later", status: "available", expiresAt: 20 },
          { id: "spent", status: "consumed", expiresAt: 1 },
          { id: "first", status: "available", expiresAt: 10 },
        ],
      },
    }),
    "first",
    "nearest Codex credit",
  );
});

test("DeepSeek collector groups shared account fingerprints without duplicating lanes", () => {
  equal(
    group([
      {
        account_fingerprint: "same",
        agent: "codex",
        is_available: true,
        balance_infos: [1],
      },
      {
        account_fingerprint: "same",
        agent: "claude",
        is_available: false,
        balance_infos: [2],
      },
      {
        account_fingerprint: "same",
        agent: "codex",
        is_available: true,
        balance_infos: [3],
      },
    ]),
    [
      {
        accountFingerprint: "same",
        agents: ["claude", "codex"],
        isAvailable: true,
        balanceInfos: [1],
      },
    ],
    "grouped balance account",
  );
});

test("DeepSeek exact sidecar targets bind by lane id rather than URL order", () => {
  equal(
    collectorTargets(
      JSON.stringify([
        { id: "claude", url: "http://127.0.0.1:4102/provider-info" },
        { id: "codex", url: "http://127.0.0.1:4101/provider-info" },
      ]),
      "http://legacy.invalid/first,http://legacy.invalid/second",
      ["codex", "claude"],
      "deepseek",
    ),
    [
      { id: "claude", url: "http://127.0.0.1:4102/provider-info" },
      { id: "codex", url: "http://127.0.0.1:4101/provider-info" },
    ],
    "exact sidecar targets",
  );
});

test("Grok collector extracts OIDC credentials and highest active plan", () => {
  equal(
    credentialFromJson({
      profile: { auth_mode: "oidc", key: " token ", user_id: " user " },
    }),
    {
      key: "token",
      userId: "user",
    },
    "Grok credential",
  );
  equal(
    activePlan({
      subscriptions: [
        {
          status: "SUBSCRIPTION_STATUS_ACTIVE",
          tier: "SUBSCRIPTION_TIER_GROK_PRO",
        },
        {
          status: "SUBSCRIPTION_STATUS_ACTIVE",
          tier: "SUBSCRIPTION_TIER_SUPER_GROK_PRO",
        },
      ],
    }),
    "SuperGrok Heavy",
    "Grok plan",
  );
});

test("Grok reset selection and protobuf string encoding stay deterministic", () => {
  equal(
    nearestGrokCredit([
      { id: "later", expiresAt: 20 },
      { id: "first", expiresAt: 10 },
    ]).id,
    "first",
    "nearest Grok credit",
  );
  equal([...encodeStringField(10, "abc")], [82, 3, 97, 98, 99], "protobuf field");
});

test("Anthropic collector projects only renderable account fields", () => {
  equal(
    accountView({
      subscriptionType: "max",
      email: "user@example.com",
      orgName: "Example Org",
      authMethod: "claude.ai",
      orgId: "69b1849f-1e71-41e4-94b0-c39529299651",
    }),
    {
      account: {
        account: {
          planType: "max",
          email: "user@example.com",
          organization: "Example Org",
          authMethod: "claude.ai",
        },
      },
    },
    "Anthropic account view",
  );
  // An unrecognised plan must still badge as a subscription rather than leak a
  // raw upstream identifier into the card.
  equal(
    accountView({ subscriptionType: "some_future_tier" }).account.account.planType,
    "subscription",
    "unknown Anthropic plan",
  );
  equal(accountView({}), {}, "absent Anthropic account");
  equal(accountView({ subscriptionType: "   " }), {}, "blank Anthropic plan");
});

test("Anthropic declares reset through its signed collector", () => {
  const usage = claudeCodeHost.usage;
  equal(usage.reset, "anthropic", "Anthropic reset verb");
  equal(usage.reset_argv, usage.collector_argv, "Anthropic reset argv");
  equal(usage.order, 0, "Anthropic card order");
  // The widget renders by shape, so the opaque id only has to be stable. It
  // stays silent until the native query or a session event reports a numeric
  // window; unknown limits must not become a full remaining balance.
  equal(usage.widget_shape, "percent", "Anthropic widget shape");
  equal(usage.widget_window, 10080, "Anthropic widget window");
  equal(usage.top_bar_windows, [300, 10080], "Anthropic top bar windows");
  // Compound labels are filtered out of the top bar, so every declared window
  // must have an account-wide label backing it.
  const accountWide = usage.limit_labels
    .filter((label) => !label.label.includes(" · "))
    .map((label) => label.window_minutes);
  equal(
    usage.top_bar_windows.every((w) => accountWide.includes(w)),
    true,
    "top bar windows have account-wide labels",
  );
  equal(KNOWN_PLANS.has("max") && KNOWN_PLANS.has("pro"), true, "known Anthropic plans");
});

function fakeCodex(responses) {
  const calls = [];
  return {
    calls,
    async request(method, params) {
      calls.push([method, params ?? null]);
      const next = responses[method].shift();
      if (next instanceof Error) throw next;
      return next;
    },
  };
}

const expired = new Error(
  'account/rateLimits/read: {"code":-32603,"message":"failed to fetch codex rate limits: GET https://chatgpt.com/backend-api/wham/usage failed: 401 Unauthorized; body={\\"code\\": \\"token_expired\\"}"}',
);

test("Codex collector refreshes an expired token once and retries", async () => {
  const rpc = fakeCodex({
    "account/read": [
      { account: { type: "chatgpt" } },
      {
        account: { type: "chatgpt", planType: "pro" },
      },
    ],
    "account/rateLimits/read": [expired, { rateLimits: { primary: {} } }],
    "account/usage/read": [{}],
  });
  const result = await collectCodex(rpc);
  equal(result.account, { account: { type: "chatgpt", planType: "pro" } }, "account");
  equal(
    rpc.calls.filter(([method]) => method === "account/read").map(([, p]) => p),
    [{ refreshToken: false }, { refreshToken: true }],
    "refresh only after expiry",
  );
});

test("a named account's Codex poll never redeems the refresh token", async () => {
  const rpc = fakeCodex({
    "account/read": [{ account: { type: "chatgpt" } }],
    "account/rateLimits/read": [expired],
  });
  let message = "";
  await collectCodex(rpc, { operation: "collect", token_refresh: false }).catch((error) => {
    message = error.message;
  });
  equal(message.includes("authentication required"), true, "reports authentication");
  equal(
    rpc.calls.filter(([method]) => method === "account/read").map(([, p]) => p),
    [{ refreshToken: false }],
    "no refresh",
  );
});

test("Codex collector never refreshes on other failures or a second expiry", async () => {
  const other = fakeCodex({
    "account/read": [{ account: { type: "chatgpt" } }],
    "account/rateLimits/read": [new Error("account/rateLimits/read: 503")],
  });
  let failed = false;
  await collectCodex(other).catch(() => {
    failed = true;
  });
  equal([failed, other.calls.length], [true, 2], "other failure");
  const twice = fakeCodex({
    "account/read": [{}, {}],
    "account/rateLimits/read": [expired, expired],
  });
  failed = false;
  await collectCodex(twice).catch(() => {
    failed = true;
  });
  equal([failed, twice.calls.length], [true, 4], "single refresh");
  equal(codexTokenExpired(new Error("plain")), false, "plain error");
});

const grokCredential = { key: "fixture-token", userId: "user-fixture" };

/** Billing answers `billing`; `/v1/settings` answers `settings` (default 404). */
function fakeGrokFetch(billing, settings = 404) {
  const calls = [];
  const fetch = async (url, init) => {
    calls.push({ url, headers: init?.headers });
    if (url.startsWith("https://cli-chat-proxy.grok.com/v1/billing")) {
      return typeof billing === "number"
        ? new Response("{}", { status: billing })
        : Response.json(billing);
    }
    if (url === "https://cli-chat-proxy.grok.com/v1/settings") {
      return typeof settings === "number"
        ? new Response("{}", { status: settings })
        : Response.json(settings);
    }
    return new Response("", { status: 404 });
  };
  return { calls, fetch };
}

test("Grok direct billing reproduces the pinned CLI's _x.ai/billing projection", () => {
  equal(billingCapture.cli_version, GROK_CLI_VERSION, "captured CLI");
  for (const capture of billingCapture.cases) {
    if (capture.cli.result && capture.direct !== "error") {
      equal(billingProjection(capture.body), capture.cli.result, capture.name);
    } else {
      let refused = false;
      try {
        billingProjection(capture.body);
      } catch {
        refused = true;
      }
      equal(refused, true, `${capture.name} is refused like the CLI`);
    }
  }
});

test("Grok direct billing sends the CLI's request and pins its version", async () => {
  const pinned = grokProvider.runtime.dependencies.find((entry) => entry.id === "xai-grok");
  equal(pinned.version, GROK_CLI_VERSION, "header version follows the runtime pin");
  const { calls, fetch } = fakeGrokFetch(billingCapture.cases[0].body, {
    subscription_tier_display: "SuperGrok Heavy",
  });
  const result = await handleGrok(
    { operation: "collect", token_refresh: false },
    { credential: async () => grokCredential, fetch, startRpc: () => assert.fail("spawned") },
  );
  const captured = billingCapture.request;
  equal(
    calls.map((call) => call.url),
    [`${captured.base_url}/billing?format=credits`, `${captured.base_url}/settings`],
    "billing and settings URLs",
  );
  for (const name of [
    "x-xai-token-auth",
    "x-userid",
    "x-grok-client-version",
    "x-grok-client-mode",
  ]) {
    equal(calls[0].headers[name], captured.headers[name], name);
    equal(calls[1].headers[name], captured.headers[name], `settings ${name}`);
  }
  equal(calls[0].headers.authorization, "Bearer fixture-token", "bearer");
  equal(calls[1].headers.authorization, "Bearer fixture-token", "settings bearer");
  equal(result.account, { account: { planType: "SuperGrok Heavy" } }, "plan from settings");
  // Usage polls never touch Cloudflare-challenged grok.com endpoints.
  equal(
    calls.some((call) => call.url.startsWith("https://grok.com/")),
    false,
    "no grok.com poll",
  );
  // Settings plan helper normalizes enum fallbacks and rejects malformed strings.
  equal(settingsPlan({ subscription_tier_display: "  Free  " }), "Free", "trimmed display");
  equal(settingsPlan({ subscription_tier: "SuperGrokPro" }), "SuperGrok Heavy", "camel enum");
  equal(
    settingsPlan({ subscription_tier: "SUBSCRIPTION_TIER_GROK_PRO" }),
    "SuperGrok",
    "proto enum",
  );
  equal(
    settingsPlan({ subscription_tier_display: "bad\nvalue", subscription_tier: "GrokPro" }),
    "SuperGrok",
    "control chars skipped",
  );
  equal(settingsPlan({ subscription_tier_display: "x".repeat(65) }), undefined, "oversize dropped");
  // A failing settings lookup never fails a valid billing read.
  const withoutSettings = await handleGrok(
    { operation: "collect", token_refresh: false },
    {
      credential: async () => grokCredential,
      fetch: fakeGrokFetch(billingCapture.cases[0].body, 503).fetch,
      startRpc: () => assert.fail("spawned"),
    },
  );
  equal(withoutSettings.account, undefined, "fail-soft settings");
});

test("Grok refresh-free usage never starts the CLI and matches the CLI path", async () => {
  for (const capture of billingCapture.cases.filter((value) => value.cli.result)) {
    if (capture.direct === "error") continue;
    const direct = fakeGrokFetch(capture.body);
    const withoutCli = await handleGrok(
      { operation: "collect", token_refresh: false },
      {
        credential: async () => grokCredential,
        fetch: direct.fetch,
        startRpc: () => assert.fail("token_refresh:false started the Grok CLI"),
      },
    );
    let closed = false;
    const viaCli = await handleGrok(
      { operation: "collect" },
      {
        credential: async () => grokCredential,
        fetch: fakeGrokFetch(capture.body).fetch,
        startRpc: async () => ({
          request: async (method) => {
            equal(method, "_x.ai/billing", "CLI method");
            return structuredClone(capture.cli.result);
          },
          close: () => {
            closed = true;
          },
        }),
      },
    );
    equal(closed, true, "CLI path closes its process");
    equal(
      { ...withoutCli, observed_at_ms: 0 },
      { ...viaCli, observed_at_ms: 0 },
      `${capture.name} renders the same usage`,
    );
  }
});

test("Grok refresh-free usage reports authentication required and never retries", async () => {
  const refuse = () => assert.fail("token_refresh:false started the Grok CLI");
  const outcome = async (credential, billing, now = () => 1_000_000) => {
    const { calls, fetch } = fakeGrokFetch(billing);
    try {
      await handleGrok(
        { operation: "collect", token_refresh: false },
        { credential: async () => credential, fetch, now, startRpc: refuse },
      );
      return { calls: calls.length, error: undefined };
    } catch (error) {
      return { calls: calls.length, error };
    }
  };
  for (const [label, credential, billing, fetches] of [
    ["expired", { ...grokCredential, expiresAt: 1_000_000 + 30_000 }, {}, 0],
    ["long expired", { ...grokCredential, expiresAt: 1 }, {}, 0],
    ["signed out", undefined, {}, 0],
    ["401", grokCredential, 401, 1],
    ["403", { ...grokCredential, expiresAt: 1_000_000 + 3_600_000 }, 403, 1],
  ]) {
    const result = await outcome(credential, billing);
    equal(result.error instanceof AuthenticationRequired, true, `${label} is authentication`);
    equal(
      result.error.message.includes("authentication required"),
      true,
      `${label} message classifies as authentication`,
    );
    equal(result.calls, fetches, `${label} makes no further request`);
  }
  const failed = await outcome(grokCredential, 503);
  equal(failed.error instanceof AuthenticationRequired, false, "503 is a fetch failure");
  equal(failed.calls, 1, "503 is not retried");
});

test("Grok renews only on an explicit renewal, through one CLI billing read", async () => {
  const methods = [];
  let closed = 0;
  const startRpc = async () => ({
    request: async (method) => {
      methods.push(method);
      return { config: null };
    },
    close: () => {
      closed += 1;
    },
  });
  equal(
    await handleGrok(
      { operation: "renew", token_refresh: "renew" },
      { startRpc, fetch: () => assert.fail("a renewal reads no usage endpoint") },
    ),
    { renewal: "attempted" },
    "closed reply",
  );
  equal(methods, ["_x.ai/billing"], "one billing read through the CLI");
  equal(closed, 1, "the CLI is closed");
  for (const request of [{ operation: "renew" }, { operation: "renew", token_refresh: false }]) {
    let failure;
    try {
      await handleGrok(request, { startRpc: () => assert.fail("started without renewal") });
    } catch (error) {
      failure = error;
    }
    equal(failure instanceof Error, true, `${JSON.stringify(request)} is refused`);
  }
  const rejected = async () => ({
    request: async () => {
      throw new Error('_x.ai/billing: {"code":-32000,"message":"Billing service error: HTTP 401"}');
    },
    close: () => {
      closed += 1;
    },
  });
  let failure;
  try {
    await handleGrok({ operation: "renew", token_refresh: "renew" }, { startRpc: rejected });
  } catch (error) {
    failure = error;
  }
  equal(failure.message.includes("401"), true, "a rejected renewal keeps its status");
  equal(closed, 2, "a failed renewal closes the CLI");
});

test("Grok declares refresh-free usage and reaches only its read endpoints", () => {
  equal(
    grokDeclaration,
    {
      schema: 1,
      token_refresh: "request",
      token_refresh_guard: "cli_not_started",
      idle_renewal: "cli_startup",
    },
    "declaration",
  );
  equal(
    grokHost.usage.collector_argv.find((value) => value.startsWith("--allow-net=")),
    "--allow-net=cli-chat-proxy.grok.com:443",
    "collector network grant",
  );
  equal(
    grokHost.usage.reset_argv.find((value) => value.startsWith("--allow-net=")),
    "--allow-net=grok.com:443,cli-chat-proxy.grok.com:443",
    "reset network grant",
  );
  for (const argv of [grokHost.usage.collector_argv, grokHost.usage.reset_argv]) {
    equal(
      argv.some((value) => value.startsWith("--allow-write")),
      false,
      "no write grant",
    );
  }
  const jwt = (claims) => `e30.${btoa(JSON.stringify(claims)).replace(/=+$/, "")}.c2ln`;
  equal(
    credentialFromJson({
      scope: {
        auth_mode: "oidc",
        key: jwt({ exp: 1 }),
        user_id: "user",
        expires_at: "2026-11-21T03:00:00Z",
      },
    }).expiresAt,
    Date.parse("2026-11-21T03:00:00Z"),
    "stored expiry",
  );
  equal(
    credentialFromJson({ scope: { auth_mode: "oidc", key: jwt({ exp: 1800 }), user_id: "u" } })
      .expiresAt,
    1_800_000,
    "token expiry",
  );
});

/* The app-server refreshes an expired access token on its own
 * (`proactive_expiry`, verified offline against 0.169.1), so a refresh-free
 * request's app-server points its refresh endpoint at a port nothing listens
 * on, and a rejected token is authentication required. */
test("A refresh-free Codex request can reach no refresh endpoint", () => {
  equal(codexAppServerOptions(true), {}, "Service account unchanged");
  equal(
    codexAppServerOptions(false),
    { env: { CODEX_REFRESH_TOKEN_URL_OVERRIDE: CODEX_REFRESH_REFUSED_URL } },
    "refresh refused",
  );
  equal(new URL(CODEX_REFRESH_REFUSED_URL).port, "0", "no listener");
});

test("A refresh-free Codex read and reset report authentication required", async () => {
  const unauthorized = new Error(
    'account/read: {"code":-32603,"message":"workspace routing discovery unauthorized (401)"}',
  );
  let message;
  await collectCodex(fakeCodex({ "account/read": [unauthorized] }), {
    token_refresh: false,
  }).catch((error) => {
    message = error.message;
  });
  equal(message.includes("authentication required"), true, "collect");
  const reset = fakeCodex({ "account/rateLimits/read": [expired] });
  let failure;
  await resetCodex(reset, {
    token_refresh: false,
    idempotency_key: "cowboy-reset-1",
    expected_credit_id: "credit-1",
  }).catch((error) => {
    failure = error;
  });
  equal(failure.message.includes("authentication required"), true, "reset");
  equal(failure.callMayHaveReachedProvider, false, "nothing was spent");
  equal(
    reset.calls.map(([method]) => method),
    ["account/rateLimits/read"],
    "no consume, no refresh",
  );
  // A Service account's reset keeps its error.
  let other;
  await resetCodex(fakeCodex({ "account/rateLimits/read": [expired] }), {}).catch((error) => {
    other = error;
  });
  equal(other === expired, true, "unchanged without token_refresh");
});

test("A refresh-free Codex rate-limit 401 and a consume rejection are authentication", async () => {
  const unauthorized = new Error(
    'account/rateLimits/read: {"code":-32603,"message":"failed to fetch codex rate limits: 401"}',
  );
  let message;
  await collectCodex(
    fakeCodex({
      "account/read": [{ account: { type: "chatgpt" } }],
      "account/rateLimits/read": [unauthorized],
    }),
    { token_refresh: false },
  ).catch((error) => {
    message = error.message;
  });
  equal(message.includes("authentication required"), true, "401-only rate limits");
  const credits = {
    rateLimitResetCredits: {
      credits: [
        { id: "later", status: "available", expiresAt: 20 },
        { id: "first", status: "available", expiresAt: 10 },
      ],
    },
  };
  let failure;
  await resetCodex(
    fakeCodex({
      "account/rateLimits/read": [credits],
      "account/rateLimitResetCredit/consume": [new Error('{"code":"token_expired"}')],
    }),
    { token_refresh: false, idempotency_key: "cowboy-reset-1", expected_credit_id: "first" },
  ).catch((error) => {
    failure = error;
  });
  equal(failure.message.includes("authentication required"), true, "consume");
  equal(failure.callMayHaveReachedProvider, true, "the consume call was sent");
  equal(failure.creditId, "first", "credit");
});

test("A Codex observation names the grant consume_reset would spend", async () => {
  const usage = await collectCodex(
    fakeCodex({
      "account/read": [{ account: { type: "chatgpt" } }],
      "account/rateLimits/read": [
        {
          rateLimitResetCredits: {
            credits: [
              { id: "b", status: "available", expiresAt: 10, grantedAt: 2 },
              { id: "a", status: "available", expiresAt: 10, grantedAt: 2 },
              { id: "c", status: "available", expiresAt: 10, grantedAt: 1 },
            ],
          },
        },
      ],
      "account/usage/read": [{}],
    }),
  );
  equal(usage.rate_limits.rateLimitResetCredits.nearestCreditId, "c", "nearest");
});

/* components/wire/src/machine_protocol/portable_usage.rs tests the reader
 * against copies of these exact declarations. */
test("The refresh-free declarations match the wire crate's tested copies", () => {
  equal(
    codexDeclaration,
    {
      schema: 1,
      token_refresh: "request",
      token_refresh_guard: "refresh_endpoint_refused",
      reset_token_refresh: "request",
      translation_isolation: "codex_cage_v1",
      translation: "ephemeral_turn",
    },
    "codex",
  );
  equal(
    grokDeclaration,
    {
      schema: 1,
      token_refresh: "request",
      token_refresh_guard: "cli_not_started",
      idle_renewal: "cli_startup",
    },
    "grok",
  );
});

test("Codex and Grok order equal-time grants by code units, not locale", () => {
  const credits = [
    { id: "b", status: "available", expiresAt: 1 },
    { id: "B", status: "available", expiresAt: 1 },
  ];
  equal(nearestCodexCredit({ rateLimitResetCredits: { credits } }), "B", "codex");
  equal(nearestGrokCredit(credits.map(({ id, expiresAt }) => ({ id, expiresAt }))).id, "B", "grok");
});

test("Grok settingsPlan ignores Object.prototype keys and always returns a string", () => {
  equal(settingsPlan({ subscription_tier_display: "__proto__" }), "__proto__", "__proto__");
  equal(settingsPlan({ subscription_tier_display: "constructor" }), "constructor", "constructor");
  equal(settingsPlan({ subscription_tier: "toString" }), "toString", "toString");
});

test("Grok settings enrichment shares the collector deadline and skips or aborts without losing billing", async () => {
  const billingBody = JSON.stringify({ config: { creditUsagePercent: 12.5 } });
  // Case 1: billing leaves less than the minimum metadata budget -> settings is skipped.
  let clock = 1_000_000;
  const seenUrls = [];
  const skipped = await collectGrokWithoutRefresh({
    credential: async () => ({ key: "k", userId: "u", expiresAt: 1_500_000 }),
    now: () => clock,
    budgetMs: 1_000,
    fetch: async (url) => {
      seenUrls.push(String(url));
      clock += 800; // only 200ms left (< 250ms minimum)
      return new Response(billingBody, { status: 200 });
    },
  });
  equal(seenUrls, ["https://cli-chat-proxy.grok.com/v1/billing?format=credits"], "skipped");
  equal(skipped.rate_limits.config.creditUsagePercent, 12.5, "billing preserved when skipped");
  equal(skipped.account, undefined, "no plan when skipped");

  // Case 2: settings stalls past the remaining budget -> aborted cleanly, billing preserved.
  let settingsAborted = false;
  const aborted = await collectGrokWithoutRefresh({
    credential: async () => ({ key: "k", userId: "u", expiresAt: Date.now() + 600_000 }),
    budgetMs: 300,
    fetch: async (url, init) => {
      if (String(url).includes("/billing")) {
        return new Response(billingBody, { status: 200 });
      }
      return await new Promise((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () => {
          settingsAborted = true;
          reject(init.signal.reason ?? new Error("aborted"));
        });
      });
    },
  });
  equal(settingsAborted, true, "settings signal aborted within remaining budget");
  equal(aborted.rate_limits.config.creditUsagePercent, 12.5, "billing preserved after abort");
});

test("Grok boundedBytes cancels an oversized chunked settings stream without losing billing", async () => {
  const billingBody = JSON.stringify({ config: { creditUsagePercent: 42 } });
  let pulled = 0;
  let cancelled = false;
  const oversized = new ReadableStream({
    pull(controller) {
      pulled += 1;
      controller.enqueue(new Uint8Array(256 * 1024));
    },
    cancel() {
      cancelled = true;
    },
  });
  const result = await collectGrokWithoutRefresh({
    credential: async () => ({ key: "k", userId: "u", expiresAt: Date.now() + 600_000 }),
    fetch: async (url) => {
      if (String(url).includes("/billing")) {
        return new Response(billingBody, { status: 200 });
      }
      return new Response(oversized, { status: 200 });
    },
  });
  equal(cancelled, true, "oversized chunked stream cancelled");
  equal(pulled <= 6, true, `stopped reading early (pulled ${pulled} chunks)`);
  equal(result.rate_limits.config.creditUsagePercent, 42, "billing preserved");
  equal(result.account, undefined, "oversized settings discarded");
});

test("Grok refresh-permitted poll counts CLI startup against the shared deadline before settings", async () => {
  let clock = 5_000;
  let settingsCalled = false;
  const result = await handleGrok(
    { operation: "collect" },
    {
      clock: () => clock,
      budgetMs: 1_000,
      credential: async () => ({ key: "k", userId: "u" }),
      startRpc: async () => {
        clock += 800; // CLI startup leaves only 200ms (< 250ms minimum)
        return {
          request: async () => ({ config: { creditUsagePercent: 33 } }),
          close() {},
        };
      },
      fetch: async () => {
        settingsCalled = true;
        return new Response(JSON.stringify({ subscription_tier_display: "SuperGrok" }), {
          status: 200,
        });
      },
    },
  );
  equal(settingsCalled, false, "settings skipped when CLI startup consumed budget");
  equal(result.rate_limits.config.creditUsagePercent, 33, "billing preserved");
});

/* A fake `codex app-server --stdio`: records its environment, argv, working
 * directory and every request, then answers. `MODE=unauthorized` fails the
 * turn with a 401, `MODE=refresh` with a refused token refresh. */
const FAKE_CODEX = String.raw`
import { appendFileSync } from "node:fs";
const log = process.env.FAKE_CODEX_LOG;
const args = process.argv.slice(2);
const split = args.indexOf("--");
appendFileSync(log, JSON.stringify({ spawn: { argv: args.slice(split+2), cage:args.slice(0,split+2),
  inherited: "FAKE_CODEX_LOG" in process.env || "MODE" in process.env } }) + "\n");
const send = (value) => process.stdout.write(JSON.stringify(value) + "\n");
let pending = "";
for await (const chunk of process.stdin) {
  pending += chunk;
  let newline;
  while ((newline = pending.indexOf("\n")) !== -1) {
    const message = JSON.parse(pending.slice(0, newline));
    pending = pending.slice(newline + 1);
    appendFileSync(log, JSON.stringify({ request: message }) + "\n");
    if (message.method === "initialize") send({ id: message.id, result: {} });
    if (message.method === "thread/start") send({ id: message.id, result: { thread: { id: "t1" } } });
    if (message.method === "turn/start") {
      send({ id: message.id, result: { turn: { id: "u1" } } });
      if (process.env.MODE === "unauthorized") {
        send({ method: "turn/completed", params: { turn: { error: { message: "unexpected status 401 Unauthorized" } } } });
      } else if (process.env.MODE === "refresh") {
        send({ method: "turn/completed", params: { turn: { error: { message: "failed to refresh token: error sending request" } } } });
      } else {
        const blocks = [...message.params.input[0].text.matchAll(/<block id="([^"]+)">/g)].map((m) => m[1]);
        const text = JSON.stringify({ translations: blocks.map((id) => ({ id, translated_md: "译 " + id })) });
        send({ method: "item/agentMessage/delta", params: { delta: text.slice(0, 5) } });
        send({ method: "thread/tokenUsage/updated", params: { tokenUsage: { total: { totalTokens: 321 } } } });
        send({ method: "item/completed", params: { threadId:"t1",turnId:"u1",item: { type: "agentMessage", text } } });
        send({ method: "turn/completed", params: { threadId:"t1",turn: { id: "u1",status:"completed" } } });
      }
    }
  }
}
`;

async function runCodexTranslate(mode, request) {
  const dir = mkdtempSync(join(tmpdir(), "codex-translate-test-"));
  try {
    const fake = join(dir, "fake-codex.mjs");
    writeFileSync(
      fake,
      FAKE_CODEX.replace("process.env.MODE", JSON.stringify(mode))
        .replace("process.env.MODE", JSON.stringify(mode))
        .replace("process.env.FAKE_CODEX_LOG", JSON.stringify(join(dir, "log.jsonl"))),
    );
    // Stand in for bubblewrap here. The offline packaged CLI probe runs the real cage.
    mkdirSync(join(dir, "codex-resources"));
    const wrapper = join(dir, "codex-resources", "bwrap");
    writeFileSync(wrapper, `#!/bin/sh\nexec "${process.execPath}" "${fake}" "$@"\n`);
    chmodSync(wrapper, 0o755);
    const log = join(dir, "log.jsonl");
    writeFileSync(log, "");
    const home = join(dir, "home");
    const child = Bun.spawn(
      [process.execPath, new URL("./codex/collector/index.js", import.meta.url).pathname],
      {
        stdin: new TextEncoder().encode(JSON.stringify(request)),
        stdout: "pipe",
        stderr: "pipe",
        env: {
          PATH: process.env.PATH ?? "",
          HOME: (await Bun.write(join(home, ".keep"), ""), home),
          COWBOY_PLUGIN_COMMAND_CODEX: join(dir, "bin", "codex"),
          FAKE_CODEX_LOG: log,
          MODE: mode,
        },
      },
    );
    const [stdout, stderr, code] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ]);
    const entries = readFileSync(log, "utf8")
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line));
    return { stdout, stderr, code, entries };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const translateRequest = {
  operation: "translate",
  model: "gpt-6-luna",
  effort: "low",
  target_lang: "zh-CN",
  prompt_version: "v1",
  blocks: [
    { id: "b0", en_markdown: "The adapter MUST NOT write." },
    { id: "b1", en_markdown: "See `auth.json`." },
  ],
  // A Machine always sends false; the collector refuses refresh even if not.
  token_refresh: true,
};

test("Codex translate runs one ephemeral read-only turn that can reach no refresh endpoint", async () => {
  const { stdout, code, entries } = await runCodexTranslate("ok", translateRequest);
  equal(code, 0, "exit");
  equal(
    JSON.parse(stdout),
    { translations: { b0: "译 b0", b1: "译 b1" }, tokens_used: 321 },
    "bounded reply",
  );
  const spawns = entries.filter((entry) => entry.spawn).map((entry) => entry.spawn);
  equal(spawns.length, 1, "one app-server");
  const cage = spawns[0].cage;
  equal(cage.slice(-8), [
    "--dir",
    "/work",
    "--chdir",
    "/work",
    "--remount-ro",
    "/",
    "--",
    "/codex",
  ]);
  equal(cage.includes("--bind"), false);
  equal(cage.includes("--proc"), false);
  equal(cage.includes("--clearenv"), true);
  equal(
    cage.filter((_, k) => cage[k - 2] === "--ro-bind"),
    [
      "/codex",
      "/home/.codex/auth.json",
      "/etc/ssl/certs/ca-certificates.crt",
      "/etc/resolv.conf",
      "/dev/null",
      "/dev/urandom",
    ],
  );
  equal(spawns[0].inherited, false);
  equal(
    cage[cage.indexOf("CODEX_REFRESH_TOKEN_URL_OVERRIDE") + 1],
    CODEX_REFRESH_REFUSED_URL,
    "refresh endpoint refused",
  );
  equal(
    spawns[0].argv.slice(0, 6),
    ["app-server", "--stdio", "-c", "features.memories=false", "-c", "analytics.enabled=false"],
    "argv",
  );

  const requests = entries.filter((entry) => entry.request).map((entry) => entry.request);
  const thread = requests.find((request) => request.method === "thread/start").params;
  equal(thread.ephemeral, true, "ephemeral");
  equal(thread.environments, [], "no environment");
  equal(thread.dynamicTools, [], "no dynamic tools");
  for (const feature of [
    "shell_tool",
    "unified_exec",
    "view_image",
    "multi_agent",
    "browser_use",
    "plugins",
  ]) {
    assert.ok(spawns[0].argv.includes("features." + feature + "=false"));
  }
  equal(thread.sandbox, "read-only", "read-only sandbox");
  equal(thread.approvalPolicy, "never", "no approvals");
  equal(thread.config.mcp_servers, {}, "no MCP servers");
  equal(thread.config["features.memories"], false, "no memories");
  equal(thread.cwd, "/work", "thread cwd");
  const turn = requests.find((request) => request.method === "turn/start").params;
  equal(turn.environments, [], "no turn environment");
  equal(turn.sandboxPolicy, { type: "readOnly", networkAccess: false });
  equal(turn.effort, "low", "effort");
  equal(turn.outputSchema, CODEX_TRANSLATION_SCHEMA, "output schema");
  equal(turn.input[0].text.includes('<block id="b1">\nSee `auth.json`.\n</block>'), true, "prompt");
  equal(
    requests.some((request) => String(request.method).startsWith("account/")),
    false,
    "no account or refresh request",
  );
});

test("Codex collector never starts a second CLI after a rejected or unrefreshable token", async () => {
  for (const mode of ["unauthorized", "refresh"]) {
    const { stdout, stderr, code, entries } = await runCodexTranslate(mode, translateRequest);
    equal(code, 1, `${mode} exit`);
    equal(stdout, "", `${mode} no reply`);
    equal(stderr.includes("authentication required"), true, `${mode} closed authentication code`);
    const turns = entries.filter((entry) => entry.request?.method === "turn/start");
    equal(turns.length, 1, `${mode} never retried`);
    equal(entries.filter((entry) => entry.spawn).length, 1, `${mode} one app-server`);
  }
});

test("Codex translation accepts only the requested structured output", () => {
  const row = { id: "b0", translated_md: "甲" };
  const plain = JSON.stringify({ translations: [row] });
  const parse = (raw) => parseCodexTranslations(raw, translateRequest.blocks);
  equal(parse(plain), { b0: "甲" }, "plain");
  equal(parse("```json\n" + plain + "\n```"), { b0: "甲" }, "json fence");
  equal(parse("  ```\n" + plain + "\n```  "), { b0: "甲" }, "plain fence");
  for (const raw of [
    "```json\n" + plain + "\n```extra",
    "```json\n" + JSON.stringify({ translations: [row, row] }) + "\n```",
    JSON.stringify({ translations: [row, row] }),
    JSON.stringify({ translations: [row, { id: 1 }] }),
    JSON.stringify({ translations: [{ ...row, id: "other" }] }),
    JSON.stringify({ translations: [row], extra: true }),
    JSON.stringify({ translations: [{ ...row, extra: true }] }),
  ])
    assert.throws(() => parse(raw));
});

test("Codex declares a refresh-free translation turn", () => {
  equal(codexDeclaration.translation, "ephemeral_turn", "translation mode");
  equal(codexDeclaration.token_refresh_guard, "refresh_endpoint_refused", "guarded");
});
