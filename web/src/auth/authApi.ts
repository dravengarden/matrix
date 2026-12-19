import { apiFetch, apiFetchText, apiParseJson } from "../api/httpClient";
import {
  disableSystemNotifications,
  getSystemNotificationPreferences,
} from "../systemNotifications";
import { webPluginHosts } from "../pluginHost/inventory";
import {
  authStatusFromJson,
  isHtmlContentType,
  type AuthStatus,
  type NativeOidcPoll,
  nativeOidcCancelPath,
  nativeOidcPollPath,
  type ProductMe,
  type ProductOidcProvider,
} from "./authTypes";
export * from "./authTypes";

export class AuthApiError extends Error {
  readonly status: number;
  readonly code: string | undefined;
  readonly reauthKind: "primary" | "passkey" | undefined;

  constructor(message: string, status: number, code?: string, reauthKind?: "primary" | "passkey") {
    super(message);
    this.name = "AuthApiError";
    this.status = status;
    this.code = code;
    this.reauthKind = reauthKind;
  }
}

export function isRecentProductAuthRequired(reason: unknown): boolean {
  return reason instanceof AuthApiError && reason.status === 428;
}

async function readJson<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await apiFetch(path, {
    expectedStatuses: [428],
    ...init,
    cache: "no-store",
    credentials: "same-origin",
    headers: { accept: "application/json", ...init?.headers },
  });
  const text = await apiFetchText(response, true);
  if (!response.ok) {
    throw authApiError(response.status, response.statusText, text);
  }
  return apiParseJson<T>(response, text || "{}");
}

async function readPublicJson<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await apiFetch(path, {
    ...init,
    cache: "no-store",
    credentials: "omit",
    referrerPolicy: "no-referrer",
    headers: { accept: "application/json", ...init?.headers },
  });
  const text = await apiFetchText(response, true);
  if (!response.ok) {
    throw authApiError(response.status, response.statusText, text);
  }
  return apiParseJson<T>(response, text || "{}");
}

export interface AuthProtocolRequest {
  method?: "GET" | "POST" | "PUT" | "DELETE";
  body?: unknown;
  signal?: AbortSignal;
}

/** Restricted transport for Matrix-owned authentication renderers. */
export function authProtocolRequest<T = unknown>(
  path: string,
  request: AuthProtocolRequest = {},
): Promise<T> {
  let decoded: string;
  try {
    decoded = decodeURIComponent(path);
  } catch {
    throw new TypeError("invalid product-auth protocol path");
  }
  if (
    !/^\/api\/auth\/[A-Za-z0-9%._~/-]+$/.test(path) ||
    path.includes("//") ||
    decoded.split("/").some((component) => component === "." || component === "..")
  ) {
    throw new TypeError("product-auth plugins may only call /api/auth/*");
  }
  const method = request.method ?? "GET";
  if (method === "GET" && request.body !== undefined) {
    throw new TypeError("GET product-auth requests cannot have a body");
  }
  return readJson<T>(path, {
    method,
    ...(request.signal === undefined ? {} : { signal: request.signal }),
    ...(request.body === undefined
      ? {}
      : {
          headers: { "content-type": "application/json" },
          body: JSON.stringify(request.body),
        }),
  });
}

function authApiError(status: number, statusText: string, text: string): AuthApiError {
  if (text !== "") {
    try {
      const body = JSON.parse(text) as {
        message?: unknown;
        code?: unknown;
        kind?: unknown;
      } | null;
      if (body && (typeof body.message === "string" || typeof body.code === "string")) {
        return new AuthApiError(
          typeof body.message === "string" ? body.message : statusText,
          status,
          typeof body.code === "string" ? body.code : undefined,
          body.code === "session_reauthentication_required" &&
            (body.kind === "primary" || body.kind === "passkey")
            ? body.kind
            : undefined,
        );
      }
    } catch {
      // Preserve plain-text errors from older Matrix services and plugins.
    }
  }
  return new AuthApiError(text || statusText, status);
}

export type AuthStatusProbe =
  | { kind: "ok"; httpStatus: 200; body: AuthStatus }
  | { kind: "unsupported"; httpStatus: number }
  | { kind: "unavailable"; httpStatus: number }
  | { kind: "network" };

export async function fetchAuthStatus(): Promise<AuthStatusProbe> {
  const read = webPluginHosts.beginRead("authentication");
  try {
    return await probeAuthStatus(read);
  } finally {
    webPluginHosts.finishRead(read);
  }
}

const AUTH_STATUS_TIMEOUT_MS = 10_000;

async function probeAuthStatus(
  read: ReturnType<typeof webPluginHosts.beginRead>,
): Promise<AuthStatusProbe> {
  let response: Response;
  try {
    // A weak connection hangs rather than fails. Bound the probe so a cached
    // identity keeps the app open while the next attempt is scheduled, instead
    // of one request pinning the gate for minutes.
    const timeout =
      typeof AbortSignal.timeout === "function"
        ? AbortSignal.timeout(AUTH_STATUS_TIMEOUT_MS)
        : undefined;
    const signal =
      timeout !== undefined && typeof AbortSignal.any === "function"
        ? AbortSignal.any([read.signal, timeout])
        : read.signal;
    response = await apiFetch("/api/auth/status", {
      expectedStatuses: [401, 403, 404, 501],
      cache: "no-store",
      credentials: "same-origin",
      headers: { accept: "application/json" },
      signal,
    });
  } catch {
    return { kind: "network" };
  }
  if (response.status === 404 || response.status === 501) {
    return { kind: "unsupported", httpStatus: response.status };
  }
  if (!response.ok) {
    return { kind: "unavailable", httpStatus: response.status };
  }
  if (isHtmlContentType(response.headers.get("content-type"))) {
    return { kind: "unsupported", httpStatus: response.status };
  }
  try {
    const text = await apiFetchText(response, true);
    const decoded: unknown = apiParseJson(response, text || "{}");
    // Validate the surrounding response before it can replace core observations.
    if (!authStatusFromJson(decoded) || decoded === null || typeof decoded !== "object") {
      return { kind: "unsupported", httpStatus: response.status };
    }
    const hosts = webPluginHosts.commitRead(
      read,
      (decoded as { host_plugins?: unknown }).host_plugins,
    );
    if (!hosts) return { kind: "network" };
    const body = authStatusFromJson({ ...decoded, host_plugins: hosts });
    if (!body) return { kind: "unsupported", httpStatus: response.status };
    return { kind: "ok", httpStatus: 200, body };
  } catch {
    return { kind: "unsupported", httpStatus: response.status };
  }
}

export interface ProductApiToken {
  id: string;
  name: string;
  token_prefix: string;
  created_at_ms: number;
  expires_at_ms?: number | null;
  last_used_at_ms?: number | null;
}

export interface CreatedProductApiToken extends ProductApiToken {
  token: string;
}

export interface ProductDevice {
  id: string;
  name: string;
  created_at_ms: number;
  last_used_at_ms?: number | null;
}

export interface ProductBrowserSession {
  id: string;
  current: boolean;
  client_kind: "browser" | "native_shell";
  principal_class: "human";
  created_at_ms: number;
  expires_at_ms: number;
  last_seen_at_ms: number;
  user_agent?: string | null;
  primary_auth_method?: string | null;
  provider_id?: string | null;
}

export interface ProductActiveClient {
  client_id: string;
  user_id?: string | null;
  principal_class: "human";
  session_id?: string | null;
  client_kind: "browser" | "native_shell" | "cli" | "acp";
  fencing_token: number;
  acquired_at_ms: number;
  heartbeat_at_ms: number;
  expires_at_ms: number;
}

export interface ProductSessionInventory {
  sessions: ProductBrowserSession[];
  active_clients: ProductActiveClient[];
  authorized_clients: number;
  limit: number;
  active_limit: number;
  enforcement: "observe" | "enforce";
}

export type ProductLogoutScope = "current" | "provider" | "all";

export interface ProductLogoutResult {
  ok: boolean;
  scope: ProductLogoutScope;
  revoked_sessions: number;
  provider_logout_url?: string | null;
}

export interface DeviceAuthorizationRequest {
  request_id: string;
  approval_token: string;
}

export interface DeviceAuthorizationInfo {
  request_id: string;
  name: string;
  fingerprint: string;
  expires_at_ms: number;
  status: "pending" | "approved" | "denied";
}

/** The next account on this installation must not inherit this enrollment.
 *  Bounded: signing out never waits on a service worker. */
function releaseNotificationsBeforeLogout(): Promise<void> {
  if (!getSystemNotificationPreferences().enabled) return Promise.resolve();
  return Promise.race([
    disableSystemNotifications().catch(() => undefined),
    new Promise<void>((resolve) => globalThis.setTimeout(resolve, 2_000)),
  ]);
}

export const authApi = {
  request: authProtocolRequest,
  status: fetchAuthStatus,
  me: () => readJson<ProductMe>("/api/auth/me"),
  login: (account: string, password: string) =>
    readJson<ProductMe>("/api/auth/login", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ account, password }),
    }),
  pollNativeOidc: (provider: ProductOidcProvider, handoffToken: string, codeVerifier: string) =>
    readJson<NativeOidcPoll>(nativeOidcPollPath(provider), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        handoff_token: handoffToken,
        code_verifier: codeVerifier,
      }),
    }),
  cancelNativeOidc: (provider: ProductOidcProvider, handoffToken: string, codeVerifier: string) =>
    readJson<Record<string, never>>(nativeOidcCancelPath(provider), {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        handoff_token: handoffToken,
        code_verifier: codeVerifier,
      }),
    }),
  setup: (token: string) =>
    readJson<AuthStatus>("/api/auth/setup", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ token }),
    }),
  register: (account: string, password: string) =>
    readJson<ProductMe>("/api/auth/register", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ account, password }),
    }),
  logout: (scope: ProductLogoutScope = "current", providerLogout = false) =>
    releaseNotificationsBeforeLogout().then(() =>
      readJson<ProductLogoutResult>("/api/auth/logout", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ scope, provider_logout: providerLogout }),
      }),
    ),
  listSessions: () => readJson<ProductSessionInventory>("/api/auth/sessions"),
  deleteSession: (id: string) =>
    readJson<{ ok: boolean }>(`/api/auth/sessions/${encodeURIComponent(id)}`, { method: "DELETE" }),
  releaseActiveClient: (clientId: string, fencingToken: number) =>
    readJson<{ ok: boolean }>(
      `/api/auth/active-clients/${encodeURIComponent(clientId)}?fencing_token=${encodeURIComponent(
        String(fencingToken),
      )}`,
      { method: "DELETE" },
    ),
  listTokens: () => readJson<{ tokens: ProductApiToken[] }>("/api/auth/tokens"),
  createToken: (name: string, ttlSeconds?: number) =>
    readJson<CreatedProductApiToken>("/api/auth/tokens", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(ttlSeconds === undefined ? { name } : { name, ttl_seconds: ttlSeconds }),
    }),
  deleteToken: (id: string) =>
    readJson<{ ok: boolean }>(`/api/auth/tokens/${id}`, { method: "DELETE" }),
  inspectDeviceAuthorization: (request: DeviceAuthorizationRequest, signal?: AbortSignal) =>
    readPublicJson<DeviceAuthorizationInfo>("/api/auth/device/authorizations/inspect", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(request),
      ...(signal ? { signal } : {}),
    }),
  approveDeviceAuthorization: (request: DeviceAuthorizationRequest) =>
    readJson<{ ok: boolean }>("/api/auth/device/authorizations/approve", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(request),
    }),
  denyDeviceAuthorization: (request: DeviceAuthorizationRequest) =>
    readJson<{ ok: boolean }>("/api/auth/device/authorizations/deny", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(request),
    }),
  listDevices: () => readJson<{ devices: ProductDevice[] }>("/api/auth/devices"),
  deleteDevice: (id: string) =>
    readJson<{ ok: boolean }>(`/api/auth/devices/${encodeURIComponent(id)}`, {
      method: "DELETE",
    }),
  listPasskeys: () =>
    readJson<{ passkeys: ProductPasskey[]; reauth_after_ms: number }>("/api/auth/passkeys"),
  startPasskeyRegister: (nickname: string) =>
    readJson<PasskeyCeremony>("/api/auth/passkeys/register/options", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ nickname }),
    }),
  completePasskeyRegister: (challengeId: string, credential: PublicKeyCredentialJSON) =>
    readJson<ProductPasskey>("/api/auth/passkeys/register/complete", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ challenge_id: challengeId, credential }),
    }),
  startPasskeyAssert: (signal?: AbortSignal) =>
    readJson<PasskeyCeremony>("/api/auth/passkeys/assert/options", {
      method: "POST",
      ...(signal === undefined ? {} : { signal }),
    }),
  completePasskeyAssert: (
    challengeId: string,
    credential: PublicKeyCredentialJSON,
    signal?: AbortSignal,
  ) =>
    readJson<ProductMe>("/api/auth/passkeys/assert/complete", {
      method: "POST",
      ...(signal === undefined ? {} : { signal }),
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ challenge_id: challengeId, credential }),
    }),
  startExternalPasskey: (
    action: ExternalPasskeyAction,
    codeChallenge: string,
    nickname?: string,
    signal?: AbortSignal,
  ) =>
    readJson<ExternalPasskeyStart>("/api/auth/passkeys/external/start", {
      method: "POST",
      ...(signal === undefined ? {} : { signal }),
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        action,
        code_challenge: codeChallenge,
        ...(nickname === undefined ? {} : { nickname }),
      }),
    }),
  finalizeExternalPasskey: (transactionId: string, codeVerifier: string, signal?: AbortSignal) =>
    readJson<ExternalPasskeyFinalize>("/api/auth/passkeys/external/finalize", {
      method: "POST",
      ...(signal === undefined ? {} : { signal }),
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        transaction_id: transactionId,
        code_verifier: codeVerifier,
      }),
    }),
  setPasskeyReauth: (enabled: boolean, reauthAfterMs?: number) =>
    readJson<ProductMe>("/api/auth/passkeys/reauth", {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ enabled, reauth_after_ms: reauthAfterMs }),
    }),
  deletePasskey: (id: string) =>
    readJson<{ ok: boolean }>(`/api/auth/passkeys/${id}`, { method: "DELETE" }),
};

export const externalPasskeyApi = {
  options: (transactionId: string) =>
    readPublicJson<ExternalPasskeyBrowserState>("/api/auth/passkeys/external/options", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ transaction_id: transactionId }),
    }),
  complete: (transactionId: string, credential: PublicKeyCredentialJSON) =>
    readPublicJson<{ status: "complete" }>("/api/auth/passkeys/external/complete", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ transaction_id: transactionId, credential }),
    }),
  fail: (transactionId: string) =>
    readPublicJson<{ ok: boolean }>("/api/auth/passkeys/external/fail", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ transaction_id: transactionId }),
    }),
};

export interface ProductPasskey {
  id: string;
  nickname: string;
  created_at_ms: number;
  last_used_at_ms?: number | null;
}

export interface PasskeyOptions {
  publicKey: PublicKeyCredentialCreationOptionsJSON | PublicKeyCredentialRequestOptionsJSON;
}

export interface PasskeyCeremony extends PasskeyOptions {
  challenge_id: string;
}

export type ExternalPasskeyAction = "register" | "assert";

export interface ExternalPasskeyStart {
  transaction_id: string;
  expires_in_seconds: number;
}

export type ExternalPasskeyBrowserState =
  | {
      status: "ready";
      action: ExternalPasskeyAction;
      publicKey: PublicKeyCredentialCreationOptionsJSON | PublicKeyCredentialRequestOptionsJSON;
    }
  | { status: "complete" }
  | { status: "failed" };

export type ExternalPasskeyFinalize =
  | { status: "pending" }
  | { status: "complete"; passkey: ProductPasskey }
  | { status: "complete"; me: ProductMe };

type PublicKeyCredentialJSON = Record<string, unknown>;
type PublicKeyCredentialCreationOptionsJSON = Record<string, unknown>;
type PublicKeyCredentialRequestOptionsJSON = Record<string, unknown>;
