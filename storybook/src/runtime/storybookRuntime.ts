/**
 * Storybook-only runtime bridge that gives real Matrix production components
 * the exact same host plugin inventory, `/api/*` JSON endpoints, and browser
 * WebAuthn ceremony responses they receive in production Matrix — without
 * modifying production `web/src/` code.
 */
import type { PluginRelease } from "@cowboy/web/admin/adminApi";
import type { authApi, PasskeyCeremony, ProductLogoutResult, ProductPasskey } from "@cowboy/web/auth/authApi";
import type { CardeaPasskeyOptionsResponse } from "@cowboy/web/auth/cardeaPasskey";
import type { AuthStatus, ProductMe } from "@cowboy/web/auth/authTypes";
import { webPluginHosts } from "@cowboy/web/pluginHost/inventory";
import type { loadProviderCatalog } from "@cowboy/web/providerCatalogRegistry";
import { bindProductSyncPrincipal } from "@cowboy/web/productSyncIdentity";
import { STORYBOOK_USER_ID } from "./mockMatrixFixtures";
import { mockMatrixServer } from "./mockMatrixServer";

const INSTALL_FLAG = "__cowboyStorybookRuntimeInstalled__";

const STORY_GENERATION = (seed: string): string =>
  seed.repeat(Math.ceil(64 / seed.length)).slice(0, 64);

const AUTH_HOST_PLUGINS = [
  {
    id: "cardea",
    generation: STORY_GENERATION("a1c0de01"),
    slots: ["login.method"],
    ui: {
      schema_version: 1,
      renderers: { "login.method": "login-oidc-v1" },
    },
  },
  {
    id: "better-auth",
    generation: STORY_GENERATION("b2c0de02"),
    slots: ["login.method"],
    ui: {
      schema_version: 1,
      renderers: { "login.method": "login-oidc-v1" },
    },
  },
  {
    id: "password",
    generation: STORY_GENERATION("c3c0de03"),
    slots: ["login.method"],
    ui: {
      schema_version: 1,
      renderers: { "login.method": "login-password-v1" },
    },
  },
  {
    id: "passkeys",
    generation: STORY_GENERATION("d4c0de04"),
    slots: ["account.panel"],
    ui: {
      schema_version: 1,
      renderers: { "account.panel": "account-passkeys-v1" },
    },
  },
] as const;

const CATALOG_HOST_PLUGINS = [
  {
    id: "antigravity",
    generation: STORY_GENERATION("11a0de01"),
    slots: ["provider.usage", "provider.setup", "provider.empty", "provider.settings"],
    ui: {
      schema_version: 1,
      renderers: {
        "provider.usage": "provider-usage-v1",
        "provider.setup": "provider-surface-v1",
        "provider.empty": "provider-surface-v1",
        "provider.settings": "provider-surface-v1",
      },
    },
  },
  {
    id: "claude-code",
    generation: STORY_GENERATION("22b0de02"),
    slots: ["provider.usage", "provider.setup", "provider.empty", "provider.settings"],
    ui: {
      schema_version: 1,
      renderers: {
        "provider.usage": "provider-usage-v1",
        "provider.setup": "provider-surface-v1",
        "provider.empty": "provider-surface-v1",
        "provider.settings": "provider-surface-v1",
      },
    },
  },
  {
    id: "claude-deepseek",
    generation: STORY_GENERATION("33c0de03"),
    slots: ["provider.usage", "provider.setup", "provider.empty", "provider.settings"],
    ui: {
      schema_version: 1,
      renderers: {
        "provider.usage": "provider-usage-activity-v1",
        "provider.setup": "provider-surface-v1",
        "provider.empty": "provider-surface-v1",
        "provider.settings": "provider-surface-v1",
      },
    },
  },
  {
    id: "codex",
    generation: STORY_GENERATION("44d0de04"),
    slots: ["provider.usage", "provider.setup", "provider.empty", "provider.settings"],
    ui: {
      schema_version: 1,
      renderers: {
        "provider.usage": "provider-usage-v1",
        "provider.setup": "provider-surface-v1",
        "provider.empty": "provider-surface-v1",
        "provider.settings": "provider-surface-v1",
      },
    },
  },
  {
    id: "deepseek-harness",
    generation: STORY_GENERATION("55e0de05"),
    slots: ["provider.setup", "provider.empty", "provider.settings"],
    ui: {
      schema_version: 1,
      renderers: {
        "provider.setup": "provider-surface-v1",
        "provider.empty": "provider-surface-v1",
        "provider.settings": "provider-surface-v1",
      },
    },
  },
  {
    id: "grok",
    generation: STORY_GENERATION("66f0de06"),
    slots: ["provider.usage", "provider.setup", "provider.empty", "provider.settings"],
    ui: {
      schema_version: 1,
      renderers: {
        "provider.usage": "provider-usage-v1",
        "provider.setup": "provider-surface-v1",
        "provider.empty": "provider-surface-v1",
        "provider.settings": "provider-surface-v1",
      },
    },
  },
] as const;

const STORY_RP_ID = () => globalThis.location?.hostname || "localhost";

function makeUnlockedMe(primaryAuthMethod = "cardea", account = "draven"): ProductMe {
  const now = Date.now();
  return {
    user_id: "usr-draven",
    account,
    role: "owner",
    auth_enabled: true,
    primary_auth_method: primaryAuthMethod,
    passkey_count: 2,
    passkey_reauth_enabled: true,
    passkey_reauth_required: false,
    passkey_reauth_due_at_ms: now + 86_400_000,
    passkey_reauth_after_ms: 86_400_000,
    session_expires_at_ms: now + 7 * 86_400_000,
    primary_reauth_due_at_ms: now + 30 * 86_400_000,
  };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8" },
  });
}

function delay(ms: number, signal?: AbortSignal | null): Promise<void> {
  if (signal?.aborted) {
    return Promise.reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
  }
  return new Promise((resolve, reject) => {
    const onAbort = () => {
      clearTimeout(timer);
      reject(signal?.reason ?? new DOMException("Aborted", "AbortError"));
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

function toArrayBuffer(text: string): ArrayBuffer {
  const encoded = new TextEncoder().encode(text);
  const buffer = new ArrayBuffer(encoded.byteLength);
  new Uint8Array(buffer).set(encoded);
  return buffer;
}

function makeSimulatedAssertionCredential(): PublicKeyCredential {
  const CredentialCtor = globalThis.PublicKeyCredential;
  const AssertionCtor = globalThis.AuthenticatorAssertionResponse;

  const assertionResponse =
    typeof AssertionCtor === "function"
      ? Object.create(AssertionCtor.prototype)
      : {};
  Object.defineProperties(assertionResponse, {
    authenticatorData: {
      value: toArrayBuffer("cowboy-storybook-authenticator-data-v1"),
      enumerable: true,
    },
    clientDataJSON: {
      value: toArrayBuffer(
        JSON.stringify({
          type: "webauthn.get",
          challenge: "Y293Ym95LXN0b3J5Ym9vay1jaGFsbGVuZ2U",
          origin: globalThis.location?.origin ?? "https://cowboy-storybook.columbus.stormbird.xyz",
          crossOrigin: false,
        }),
      ),
      enumerable: true,
    },
    signature: {
      value: toArrayBuffer("cowboy-storybook-webauthn-signature"),
      enumerable: true,
    },
    userHandle: {
      value: toArrayBuffer("usr-draven"),
      enumerable: true,
    },
  });

  const credential =
    typeof CredentialCtor === "function"
      ? Object.create(CredentialCtor.prototype)
      : {};
  Object.defineProperties(credential, {
    id: { value: "Y293Ym95LXBhc3NrZXktMQ", enumerable: true },
    rawId: { value: toArrayBuffer("cowboy-passkey-1"), enumerable: true },
    type: { value: "public-key", enumerable: true },
    authenticatorAttachment: { value: "platform", enumerable: true },
    response: { value: assertionResponse, enumerable: true },
    getClientExtensionResults: { value: () => ({}), enumerable: true },
  });

  return credential as PublicKeyCredential;
}

function makeSimulatedAttestationCredential(): PublicKeyCredential {
  const CredentialCtor = globalThis.PublicKeyCredential;
  const AttestationCtor = globalThis.AuthenticatorAttestationResponse;

  const attestationResponse =
    typeof AttestationCtor === "function"
      ? Object.create(AttestationCtor.prototype)
      : {};
  Object.defineProperties(attestationResponse, {
    attestationObject: {
      value: toArrayBuffer("cowboy-storybook-attestation-object"),
      enumerable: true,
    },
    clientDataJSON: {
      value: toArrayBuffer(
        JSON.stringify({
          type: "webauthn.create",
          challenge: "Y293Ym95LXN0b3J5Ym9vay1yZWdpc3Rlcg",
          origin: globalThis.location?.origin ?? "https://cowboy-storybook.columbus.stormbird.xyz",
          crossOrigin: false,
        }),
      ),
      enumerable: true,
    },
    getTransports: { value: () => ["internal"], enumerable: true },
  });

  const credential =
    typeof CredentialCtor === "function"
      ? Object.create(CredentialCtor.prototype)
      : {};
  Object.defineProperties(credential, {
    id: { value: "Y293Ym95LXBhc3NrZXktMw", enumerable: true },
    rawId: { value: toArrayBuffer("cowboy-passkey-3"), enumerable: true },
    type: { value: "public-key", enumerable: true },
    authenticatorAttachment: { value: "platform", enumerable: true },
    response: { value: attestationResponse, enumerable: true },
    getClientExtensionResults: { value: () => ({}), enumerable: true },
  });

  return credential as PublicKeyCredential;
}

function installWebAuthnSimulator(): void {
  if (typeof globalThis.window === "undefined") return;

  // Ensure WebAuthn classes exist even on non-HTTPS previews so passkeyFlowSupported() stays true.
  if (typeof globalThis.PublicKeyCredential !== "function") {
    class PolyfillPublicKeyCredential {}
    (globalThis as Record<string, unknown>).PublicKeyCredential = PolyfillPublicKeyCredential;
  }
  if (typeof globalThis.AuthenticatorAssertionResponse !== "function") {
    class PolyfillAuthenticatorAssertionResponse {}
    (globalThis as Record<string, unknown>).AuthenticatorAssertionResponse =
      PolyfillAuthenticatorAssertionResponse;
  }
  if (typeof globalThis.AuthenticatorAttestationResponse !== "function") {
    class PolyfillAuthenticatorAttestationResponse {}
    (globalThis as Record<string, unknown>).AuthenticatorAttestationResponse =
      PolyfillAuthenticatorAttestationResponse;
  }

  const simulatedCredentials = {
    get: async (options?: CredentialRequestOptions): Promise<Credential | null> => {
      // Exceed PASSKEY_UNTOUCHED_MS (400ms) and let the real "Unlocking…" /
      // "Verifying with Face ID…" spinner appear naturally.
      await delay(460, options?.signal);
      return makeSimulatedAssertionCredential();
    },
    create: async (options?: CredentialCreationOptions): Promise<Credential | null> => {
      await delay(460, options?.signal);
      return makeSimulatedAttestationCredential();
    },
    preventSilentAccess: async () => undefined,
    store: async (cred: Credential) => cred,
  };

  try {
    Object.defineProperty(globalThis.navigator, "credentials", {
      configurable: true,
      value: simulatedCredentials,
    });
  } catch {
    const navCreds = globalThis.navigator?.credentials as
      | { get?: unknown; create?: unknown }
      | undefined;
    if (navCreds) {
      navCreds.get = simulatedCredentials.get;
      navCreds.create = simulatedCredentials.create;
    }
  }
}

async function handleStorybookApi(
  url: URL,
  init: RequestInit | undefined,
): Promise<Response> {
  const method = (init?.method ?? "GET").toUpperCase();
  const pathname = url.pathname;

  if (pathname === "/api/browsers" && method === "GET") {
    return jsonResponse({
      gate: "enabled",
      limit: 4,
      capable_machines: [{ machine_id: "ovh" }, { machine_id: "hawk" }],
      browsers: mockMatrixServer.getScenario() === "workspace" ? [{
        browser_id: "brw-abc123", label: "Research", machine_id: "ovh",
        folder_id: "fld-cowboy", position: 1, revision: 1, profile_revision: 0,
        start_url: null, start_navigated: false, deleting: false, pending_reset: false,
        created_ms: 1, state: null,
      }] : [],
    });
  }

  if (pathname === "/api/browsers/brw-abc123/open" && method === "POST") {
    return jsonResponse({
      machine_id: "ovh",
      state: {
        instance: { browser_id: "brw-abc123", instance_id: "b-1", incarnation: 1 },
        state: "detached",
        observed_at_ms: 1,
      },
    });
  }

  // 1. Plugin catalog & host projections
  if (pathname === "/api/plugins" && method === "GET") {
    return jsonResponse({
      providers: [],
      authentication_executors: [],
      authentications: [],
      plugins: [],
      platform: { hosts: [...CATALOG_HOST_PLUGINS] },
    } satisfies Awaited<ReturnType<typeof loadProviderCatalog>> & {
      plugins: PluginRelease[];
      platform: { hosts: typeof CATALOG_HOST_PLUGINS[number][] };
    });
  }

  // 2. Auth status & session identity
  if (pathname === "/api/auth/status" && method === "GET") {
    return jsonResponse({
      registration: {
        enabled: false,
        mode: "disabled",
        accepts_registration: false,
      },
      me: makeUnlockedMe("cardea"),
      setup_required: false,
      setup_pending: false,
      password_enabled: true,
      login_method_order: ["cardea", "better-auth", "password"],
      providers: [
        {
          id: "cardea",
          display_name: "Cardea",
          button_label: "Continue with Cardea",
          start_url: "/api/auth/oidc/start",
          provider_logout_supported: true,
        },
        {
          id: "better-auth",
          display_name: "Better Auth",
          button_label: "Continue with Better Auth",
          start_url: "/api/auth/providers/better-auth/start",
          provider_logout_supported: true,
        },
      ],
      host_plugins: AUTH_HOST_PLUGINS.map((host) => ({ ...host, slots: [...host.slots] })),
    } satisfies AuthStatus);
  }

  if (pathname === "/api/auth/me" && method === "GET") {
    return jsonResponse(makeUnlockedMe("cardea"));
  }

  if (pathname === "/api/auth/login" && method === "POST") {
    await delay(240, init?.signal);
    let account = "draven";
    let password = "";
    try {
      const parsed = JSON.parse(String(init?.body ?? "{}")) as {
        account?: string;
        password?: string;
      };
      if (parsed.account?.trim()) account = parsed.account.trim();
      password = parsed.password ?? "";
    } catch {
      /* ignore malformed demo body */
    }
    if (password === "wrong") {
      return jsonResponse({ error: "Invalid username or password." }, 401);
    }
    return jsonResponse(makeUnlockedMe("password", account));
  }

  if (pathname === "/api/auth/register" && method === "POST") {
    await delay(260, init?.signal);
    let account = "draven";
    try {
      const parsed = JSON.parse(String(init?.body ?? "{}")) as { account?: string };
      if (parsed.account?.trim()) account = parsed.account.trim();
    } catch {
      /* ignore */
    }
    return jsonResponse(makeUnlockedMe("password", account));
  }

  if (pathname === "/api/auth/setup" && method === "POST") {
    await delay(220, init?.signal);
    return jsonResponse({
      registration: { enabled: false, mode: "disabled", accepts_registration: false },
      setup_required: false,
      setup_pending: true,
      password_enabled: true,
      providers: [],
      host_plugins: AUTH_HOST_PLUGINS.map((host) => ({ ...host, slots: [...host.slots] })),
    } satisfies AuthStatus);
  }

  if (pathname === "/api/auth/logout" && method === "POST") {
    await delay(140, init?.signal);
    return jsonResponse({
      ok: true,
      scope: "current",
      revoked_sessions: 1,
    } satisfies ProductLogoutResult);
  }

  // 3. Cardea direct Face ID / Passkey login ceremony
  if (
    (pathname === "/api/auth/oidc/passkey/options" ||
      /^\/api\/auth\/providers\/[^/]+\/passkey\/options$/u.test(pathname)) &&
    method === "POST"
  ) {
    return jsonResponse({
      publicKey: {
        challenge: "Y293Ym95LWNhcmRlYS1wYXNza2V5LWNoYWxsZW5nZQ",
        rpId: STORY_RP_ID(),
        timeout: 120_000,
        userVerification: "required",
        allowCredentials: [
          {
            type: "public-key",
            id: "Y293Ym95LXBhc3NrZXktMQ",
            transports: ["internal"],
          },
        ],
      },
      expires_in: 120,
    } satisfies CardeaPasskeyOptionsResponse);
  }

  if (
    (pathname === "/api/auth/oidc/passkey/verify" ||
      /^\/api\/auth\/providers\/[^/]+\/passkey\/verify$/u.test(pathname)) &&
    method === "POST"
  ) {
    await delay(180, init?.signal);
    return jsonResponse(makeUnlockedMe("cardea"));
  }

  // 4. Matrix Passkey re-auth viewing lock & management
  if (pathname === "/api/auth/passkeys/assert/options" && method === "POST") {
    return jsonResponse({
      challenge_id: "story-passkey-challenge-1",
      publicKey: {
        challenge: "Y293Ym95LXJlYXV0aC1jaGFsbGVuZ2UtMQ",
        rpId: STORY_RP_ID(),
        timeout: 120_000,
        userVerification: "required",
        allowCredentials: [
          {
            type: "public-key",
            id: "Y293Ym95LXBhc3NrZXktMQ",
            transports: ["internal"],
          },
        ],
      },
    } satisfies PasskeyCeremony);
  }

  if (pathname === "/api/auth/passkeys/assert/complete" && method === "POST") {
    await delay(160, init?.signal);
    return jsonResponse(makeUnlockedMe("cardea"));
  }

  if (pathname === "/api/auth/passkeys/register/options" && method === "POST") {
    return jsonResponse({
      challenge_id: "story-passkey-reg-1",
      publicKey: {
        challenge: "Y293Ym95LXJlZ2lzdGVyLWNoYWxsZW5nZQ",
        rp: { id: STORY_RP_ID(), name: "Matrix" },
        user: {
          id: "dXNyLWRyYXZlbg",
          name: "draven",
          displayName: "Draven",
        },
        pubKeyCredParams: [{ type: "public-key", alg: -7 }],
        timeout: 120_000,
      },
    } satisfies PasskeyCeremony);
  }

  if (pathname === "/api/auth/passkeys/register/complete" && method === "POST") {
    await delay(160, init?.signal);
    return jsonResponse({
      id: "pk-story-3",
      nickname: "MacBook Air Touch ID",
      created_at_ms: Date.now(),
      last_used_at_ms: Date.now(),
    } satisfies ProductPasskey);
  }

  if (pathname === "/api/auth/passkeys" && method === "GET") {
    return jsonResponse({
      passkeys: [
        {
          id: "pk-story-1",
          nickname: "MacBook Air · Touch ID",
          created_at_ms: Date.UTC(2026, 9, 14, 9, 0, 0),
          last_used_at_ms: Date.UTC(2026, 11, 1, 13, 25, 0),
        },
        {
          id: "pk-story-2",
          nickname: "iPhone 16 Pro · Face ID",
          created_at_ms: Date.UTC(2026, 10, 2, 18, 12, 0),
          last_used_at_ms: Date.UTC(2026, 11, 1, 8, 40, 0),
        },
      ],
      reauth_after_ms: 86_400_000,
    } satisfies Awaited<ReturnType<typeof authApi.listPasskeys>>);
  }

  if (pathname === "/api/auth/passkeys/reauth" && method === "PUT") {
    return jsonResponse(makeUnlockedMe("cardea"));
  }

  // 5. Live Full-App stateful Mock Matrix Server routes (/api/sync/dataset, sessions, code review, preferences, machines, usage)
  const serverHandled = await mockMatrixServer.handleHttp(url, init);
  if (serverHandled) return serverHandled;

  // Safe JSON fallback for any other `/api/*` request so static Storybook
  // servers never leak raw 404/501 HTML into Matrix alert banners. A shape
  // the app does not expect can still crash a component, so every unmocked
  // route is reported (console + `__COWBOY_STORYBOOK_UNMOCKED__`) for the
  // Storybook Canvas sweep and for whoever adds the missing mock.
  const unmocked = ((globalThis as Record<string, unknown>).__COWBOY_STORYBOOK_UNMOCKED__ ??= []) as string[];
  const routeKey = `${method} ${pathname}`;
  if (!unmocked.includes(routeKey)) {
    unmocked.push(routeKey);
    console.warn(`[cowboy storybook] unmocked API ${routeKey}`);
  }
  return jsonResponse({ ok: true });
}

function installFetchInterceptor(): void {
  if (typeof globalThis.fetch !== "function") return;
  const nativeFetch = globalThis.fetch.bind(globalThis);

  globalThis.fetch = async (
    input: RequestInfo | URL,
    init?: RequestInit,
  ): Promise<Response> => {
    const rawUrl =
      typeof input === "string"
        ? input
        : input instanceof URL
          ? input.href
          : input.url;

    try {
      const origin = globalThis.location?.origin ?? "http://localhost";
      const parsed = new URL(rawUrl, origin);
      if (parsed.origin === origin && parsed.pathname.startsWith("/api/")) {
        return await handleStorybookApi(parsed, init);
      }
    } catch {
      /* fall through to nativeFetch */
    }
    return nativeFetch(input, init);
  };
}

export function hydrateStorybookPluginHosts(): void {
  const authRead = webPluginHosts.beginRead("authentication");
  webPluginHosts.commitRead(authRead, AUTH_HOST_PLUGINS);
  const catalogRead = webPluginHosts.beginRead("catalog");
  webPluginHosts.commitRead(catalogRead, CATALOG_HOST_PLUGINS);
}

function installDeviceProofStub(): void {
  const g = globalThis as Record<string, unknown>;
  const stub = {
    proof: async () => "storybook-live-device-proof",
    resetChallenge: () => undefined,
    install: () => undefined,
  };
  g.MatrixDeviceProof = stub;
  g.CowboyDeviceProof = stub;
}

export function installStorybookRuntime(): void {
  const g = globalThis as Record<string, unknown>;
  if (g[INSTALL_FLAG]) return;
  g[INSTALL_FLAG] = true;

  installDeviceProofStub();
  try {
    globalThis.localStorage?.removeItem(`matrix:sync-dataset:${STORYBOOK_USER_ID}`);
    globalThis.localStorage?.removeItem(`cowboy:sync-dataset:${STORYBOOK_USER_ID}`);
  } catch {
    /* ignore */
  }
  bindProductSyncPrincipal(STORYBOOK_USER_ID);
  hydrateStorybookPluginHosts();
  installWebAuthnSimulator();
  installFetchInterceptor();
  mockMatrixServer.installWebSocketBridge();
}
