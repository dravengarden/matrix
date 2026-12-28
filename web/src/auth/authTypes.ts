import {
  isHostSlotId,
  isPluginGeneration,
  isPluginIdentifier,
  type HostSlotId,
} from "../pluginHost/identity";
import { newServiceOnly } from "../service/serviceFunctions";
import { PASSWORD_LOGIN_METHOD } from "./coreSecurity";
export { PASSWORD_LOGIN_METHOD } from "./coreSecurity";

export type ProductRole = "owner" | "operator" | "viewer";
export type RegistrationMode = "disabled" | "token" | "open";

export interface RegistrationPublicStatus {
  enabled: boolean;
  mode: RegistrationMode;
  accepts_registration: boolean;
}

export interface ProductMe {
  account: string;
  user_id?: string | null;
  role: ProductRole;
  auth_enabled?: boolean;
  primary_auth_method?: string | null;
  passkey_count?: number;
  passkey_reauth_enabled?: boolean;
  passkey_reauth_required?: boolean;
  passkey_reauth_after_ms?: number;
  passkey_reauth_due_at_ms?: number | null;
  passkey_reauth_warn_at_ms?: number | null;
  primary_reauth_due_at_ms?: number | null;
  primary_reauth_warn_at_ms?: number | null;
  session_idle_due_at_ms?: number | null;
  session_expires_at_ms?: number | null;
  session_server_now_ms?: number | null;
  session_reauth_kind?: "passkey" | "primary" | null;
}

export interface ProductOidcProvider {
  id: string;
  display_name: string;
  button_label: string;
  start_url: string;
  provider_logout_supported?: boolean;
}

export interface AuthLoginFields {
  account?: string;
  secret?: string;
  confirm?: string;
  setup?: string;
}

export interface AuthHostPlugin {
  id: string;
  slots: HostSlotId[];
  label?: string;
  fields?: AuthLoginFields;
}

export function defaultProductLoginMethodOrder(
  passwordEnabled: boolean,
  providers: ProductOidcProvider[],
): string[] {
  const providerIds = [...new Set(providers.map((provider) => provider.id))];
  const order: string[] = [];
  if (providerIds.includes("cardea")) order.push("cardea");
  if (passwordEnabled) order.push(PASSWORD_LOGIN_METHOD);
  order.push(...providerIds.filter((id) => id !== "cardea"));
  return order;
}

export function resolveProductLoginMethodOrder(
  configured: unknown,
  passwordEnabled: boolean,
  providers: ProductOidcProvider[],
): string[] {
  const fallback = defaultProductLoginMethodOrder(passwordEnabled, providers);
  if (!Array.isArray(configured) || configured.length !== fallback.length) {
    return fallback;
  }
  if (!configured.every((method): method is string => typeof method === "string")) {
    return fallback;
  }
  const configuredSet = new Set(configured);
  const availableSet = new Set(fallback);
  if (
    configuredSet.size !== configured.length ||
    configuredSet.size !== availableSet.size ||
    ![...configuredSet].every((method) => availableSet.has(method))
  ) {
    return fallback;
  }
  return [...configured];
}

export type NativeOidcPoll = { status: "pending" } | ProductMe;

export function nativeOidcPollPath(provider: ProductOidcProvider): string {
  return provider.start_url === "/api/auth/oidc/start"
    ? "/api/auth/oidc/native/poll"
    : `/api/auth/providers/${encodeURIComponent(provider.id)}/native/poll`;
}

export function nativeOidcEventsPath(provider: ProductOidcProvider): string {
  return provider.start_url === "/api/auth/oidc/start"
    ? "/api/auth/oidc/native/events"
    : `/api/auth/providers/${encodeURIComponent(provider.id)}/native/events`;
}

export function nativeOidcCancelPath(provider: ProductOidcProvider): string {
  return provider.start_url === "/api/auth/oidc/start"
    ? "/api/auth/oidc/native/cancel"
    : `/api/auth/providers/${encodeURIComponent(provider.id)}/native/cancel`;
}

export interface ProductPasskeyServerPolicy {
  enabled: boolean;
  prompt_after_login: boolean;
  session_refresh_enabled: boolean;
}

export interface ProductSessionServerPolicy {
  activity_sliding_enabled: boolean;
  idle_timeout_ms: number;
  passkey_max_age_ms: number;
  passkey_warning_ms: number;
  primary_max_age_ms: number;
  primary_warning_ms: number;
}

export interface ProductCapacityServerPolicy {
  enforcement: "observe" | "enforce";
  authorized_clients_per_user: number;
  signed_in_sessions_per_user: number;
  active_clients_per_user: number;
  active_clients_service: number;
  websocket_channels_per_client: number;
  active_lease_ms: number;
  heartbeat_ms: number;
  reservation_ms: number;
  session_overflow: "revoke_oldest_inactive";
  active_overflow: "wait_or_reclaim_own";
  single_session_mode: "off" | "newest_wins";
}

export interface ProductLogoutServerPolicy {
  provider_logout: "never" | "offer" | "always";
  backchannel_logout: boolean;
}

export interface ProductAutomationServerPolicy {
  enabled: boolean;
  active_clients: number;
  credential_max_age_ms: number;
}

export interface AuthStatus {
  registration: RegistrationPublicStatus;
  setup_required?: boolean;
  setup_pending?: boolean;
  password_enabled?: boolean;
  login_method_order?: string[];
  passkeys?: ProductPasskeyServerPolicy;
  session?: ProductSessionServerPolicy;
  capacity?: ProductCapacityServerPolicy;
  logout?: ProductLogoutServerPolicy;
  automation?: ProductAutomationServerPolicy;
  frontend_performance_scope?: FrontendPerformanceScope;
  frontend_performance_capabilities?: string[];
  providers?: ProductOidcProvider[];
  host_plugins?: AuthHostPlugin[];
  me?: ProductMe;
}

/** The name to show for the signed-in person. The new Matrix tells its page
 * only an account ID, which is not a name, so nothing is shown there. */
export function personName(me: ProductMe): string | undefined {
  return newServiceOnly() ? undefined : me.account;
}

export function productMeFromJson(value: unknown): ProductMe | undefined {
  if (value == null || typeof value !== "object") return undefined;
  const me = value as Partial<ProductMe>;
  if (
    typeof me.account !== "string" ||
    me.account.length === 0 ||
    (me.role !== "owner" && me.role !== "operator" && me.role !== "viewer")
  )
    return undefined;
  const next: ProductMe = { account: me.account, role: me.role };
  if (me.user_id !== undefined) {
    if (
      me.user_id !== null &&
      (typeof me.user_id !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(me.user_id))
    )
      return undefined;
    next.user_id = me.user_id;
  }
  if (typeof me.auth_enabled === "boolean") next.auth_enabled = me.auth_enabled;
  if (typeof me.primary_auth_method === "string" || me.primary_auth_method === null) {
    next.primary_auth_method = me.primary_auth_method;
  }
  if (typeof me.passkey_count === "number") {
    next.passkey_count = me.passkey_count;
  }
  if (typeof me.passkey_reauth_enabled === "boolean") {
    next.passkey_reauth_enabled = me.passkey_reauth_enabled;
  }
  if (typeof me.passkey_reauth_required === "boolean") {
    next.passkey_reauth_required = me.passkey_reauth_required;
  }
  if (typeof me.passkey_reauth_after_ms === "number") {
    next.passkey_reauth_after_ms = me.passkey_reauth_after_ms;
  }
  for (const key of [
    "passkey_reauth_due_at_ms",
    "passkey_reauth_warn_at_ms",
    "primary_reauth_due_at_ms",
    "primary_reauth_warn_at_ms",
    "session_idle_due_at_ms",
    "session_expires_at_ms",
    "session_server_now_ms",
  ] as const) {
    const candidate = me[key];
    if (typeof candidate === "number" || candidate === null) {
      next[key] = candidate;
    }
  }
  if (
    me.session_reauth_kind === "passkey" ||
    me.session_reauth_kind === "primary" ||
    me.session_reauth_kind === null
  ) {
    next.session_reauth_kind = me.session_reauth_kind;
  }
  return next;
}

export function isHtmlContentType(contentType: string | null): boolean {
  return (contentType ?? "").toLowerCase().includes("text/html");
}

function parseAuthHostPlugins(rawHostPlugins: unknown[]): AuthHostPlugin[] {
  return rawHostPlugins.flatMap((host): AuthHostPlugin[] => {
    if (host == null || typeof host !== "object") return [];
    const candidate = host as {
      id?: unknown;
      generation?: unknown;
      label?: unknown;
      slots?: unknown;
    };
    const id = candidate.id;
    const generation = candidate.generation;
    if (
      !isPluginIdentifier(id) ||
      !isPluginGeneration(generation) ||
      !Array.isArray(candidate.slots) ||
      !candidate.slots.every(isHostSlotId) ||
      new Set(candidate.slots).size !== candidate.slots.length
    ) {
      return [];
    }
    const plugin: AuthHostPlugin = {
      id,
      slots: [...candidate.slots],
    };
    if (typeof candidate.label === "string") {
      const label = candidate.label.trim();
      if (label.length > 0) plugin.label = label;
    }
    const fields = (host as { login_fields?: unknown }).login_fields;
    if (fields !== null && typeof fields === "object") {
      const record = fields as Record<string, unknown>;
      const parsed: AuthLoginFields = {};
      for (const key of ["account", "secret", "confirm", "setup"] as const) {
        const value = record[key];
        if (typeof value === "string" && value.trim() !== "") {
          parsed[key] = value.trim();
        }
      }
      if (Object.keys(parsed).length > 0) plugin.fields = parsed;
    }
    return [plugin];
  });
}

function parseAuthOidcProviders(rawProviders: unknown): ProductOidcProvider[] {
  if (!Array.isArray(rawProviders)) return [];
  return rawProviders.flatMap((provider): ProductOidcProvider[] => {
    if (provider == null || typeof provider !== "object") return [];
    const c = provider as Partial<ProductOidcProvider>;
    if (
      typeof c.id !== "string" ||
      c.id === PASSWORD_LOGIN_METHOD ||
      !/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(c.id) ||
      typeof c.display_name !== "string" ||
      c.display_name.length === 0 ||
      typeof c.button_label !== "string" ||
      c.button_label.length === 0 ||
      (c.start_url !== `/api/auth/providers/${c.id}/start` &&
        !(c.id === "cardea" && c.start_url === "/api/auth/oidc/start") &&
        !(newServiceOnly() && c.start_url === "/auth/sign-in"))
    )
      return [];
    return [
      {
        id: c.id,
        display_name: c.display_name,
        button_label: c.button_label,
        start_url: c.start_url,
        ...(typeof c.provider_logout_supported === "boolean"
          ? { provider_logout_supported: c.provider_logout_supported }
          : {}),
      },
    ];
  });
}

export type FrontendPerformanceScope = "off" | "desktop-blink" | "desktop-webkit" | "mobile-webkit" | "all";
function isFrontendPerformanceScope(value: unknown): value is FrontendPerformanceScope {
  return value === "off" || value === "desktop-blink" || value === "desktop-webkit" ||
    value === "mobile-webkit" || value === "all";
}

export const MAIN_THREAD_STALL_CAPABILITY = "main_thread_stall_v1";

// An optional wire compatibility observation, NOT a grant to collect. These
// responses are decoded by the live auth-status probe; cached ProductMe
// records never carry it. The stall observer must ALSO check the admitted
// live pilot principal and its admitted surface before recording.
let mainThreadStallCapabilityUser: string | null = null;
let uiResponseCapabilityUser: string | null = null;
// The Controller admits histogram points above 16 observations and the
// milestones marked aggregatedOnly in services/performanceMonitor.ts.
export const PERFORMANCE_AGGREGATION_CAPABILITY = "performance_aggregation_v1";
let performanceAggregationUser: string | null = null;
export function hasPerformanceAggregationCapability(user: string | null): boolean {
  return user !== null && user === performanceAggregationUser;
}
/** A refused aggregated request means that the Controller was rolled back
 * under this page. Return to the older form until a live status grants it. */
export function forgetPerformanceAggregationCapability(): void {
  if (performanceAggregationUser === null) return;
  performanceAggregationUser = null;
  notifyPerformanceCapabilities();
}
export function hasUiResponseCapability(user: string | null): boolean { return user !== null && user === uiResponseCapabilityUser; }
const performanceCapabilityListeners = new Set<() => void>();

export function hasMainThreadStallCapability(user: string | null): boolean {
  return user !== null && user === mainThreadStallCapabilityUser;
}

export function subscribePerformanceCapabilities(listener: () => void): () => void {
  performanceCapabilityListeners.add(listener);
  return () => { performanceCapabilityListeners.delete(listener); };
}

function notifyPerformanceCapabilities(): void {
  for (const listener of performanceCapabilityListeners) {
    try { listener(); } catch { /* Optional diagnostics cannot break authentication. */ }
  }
}

export function authStatusFromJson(value: unknown): AuthStatus | undefined {
  const status = parseAuthStatus(value);
  const userWith = (capability: string): string | null =>
    status?.frontend_performance_scope && status.frontend_performance_scope !== "off" &&
      status.frontend_performance_capabilities?.includes(capability)
      ? status.me?.user_id ?? null
      : null;
  const user = userWith(MAIN_THREAD_STALL_CAPABILITY);
  const uiUser = userWith("ui_response_v1");
  const aggregationUser = userWith(PERFORMANCE_AGGREGATION_CAPABILITY);
  if (mainThreadStallCapabilityUser !== user || uiResponseCapabilityUser !== uiUser ||
    performanceAggregationUser !== aggregationUser) {
    uiResponseCapabilityUser = uiUser;
    mainThreadStallCapabilityUser = user;
    performanceAggregationUser = aggregationUser;
    notifyPerformanceCapabilities();
  }
  return status;
}

function parseAuthStatus(value: unknown): AuthStatus | undefined {
  if (value == null || typeof value !== "object") return undefined;
  const record = value as {
    registration?: Partial<RegistrationPublicStatus>;
    setup_required?: boolean;
    setup_pending?: boolean;
    password_enabled?: boolean;
    login_method_order?: unknown;
    passkeys?: Partial<ProductPasskeyServerPolicy>;
    session?: Partial<ProductSessionServerPolicy>;
    capacity?: Partial<ProductCapacityServerPolicy>;
    logout?: Partial<ProductLogoutServerPolicy>;
    automation?: Partial<ProductAutomationServerPolicy>;
    frontend_performance_scope?: unknown;
    frontend_performance_capabilities?: unknown;
    providers?: unknown;
    host_plugins?: unknown;
    me?: Partial<ProductMe>;
  };
  const registration = record.registration;
  if (
    registration == null ||
    typeof registration.enabled !== "boolean" ||
    typeof registration.accepts_registration !== "boolean" ||
    (registration.mode !== "disabled" &&
      registration.mode !== "token" &&
      registration.mode !== "open")
  ) {
    return undefined;
  }
  const status: AuthStatus = {
    registration: {
      enabled: registration.enabled,
      mode: registration.mode,
      accepts_registration: registration.accepts_registration,
    },
    setup_required: record.setup_required === true,
    setup_pending: record.setup_pending === true,
    password_enabled: record.password_enabled !== false,
    providers: [],
  };
  if (
    typeof record.session?.activity_sliding_enabled === "boolean" &&
    typeof record.session.idle_timeout_ms === "number" &&
    typeof record.session.passkey_max_age_ms === "number" &&
    typeof record.session.passkey_warning_ms === "number" &&
    typeof record.session.primary_max_age_ms === "number" &&
    typeof record.session.primary_warning_ms === "number"
  ) {
    status.session = {
      activity_sliding_enabled: record.session.activity_sliding_enabled,
      idle_timeout_ms: record.session.idle_timeout_ms,
      passkey_max_age_ms: record.session.passkey_max_age_ms,
      passkey_warning_ms: record.session.passkey_warning_ms,
      primary_max_age_ms: record.session.primary_max_age_ms,
      primary_warning_ms: record.session.primary_warning_ms,
    };
  }
  const capacity = record.capacity;
  if (
    (capacity?.enforcement === "observe" || capacity?.enforcement === "enforce") &&
    typeof capacity.authorized_clients_per_user === "number" &&
    typeof capacity.signed_in_sessions_per_user === "number" &&
    typeof capacity.active_clients_per_user === "number" &&
    typeof capacity.active_clients_service === "number" &&
    typeof capacity.websocket_channels_per_client === "number" &&
    typeof capacity.active_lease_ms === "number" &&
    typeof capacity.heartbeat_ms === "number" &&
    typeof capacity.reservation_ms === "number" &&
    capacity.session_overflow === "revoke_oldest_inactive" &&
    capacity.active_overflow === "wait_or_reclaim_own" &&
    (capacity.single_session_mode === "off" || capacity.single_session_mode === "newest_wins")
  ) {
    status.capacity = capacity as ProductCapacityServerPolicy;
  }
  const logout = record.logout;
  if (
    (logout?.provider_logout === "never" ||
      logout?.provider_logout === "offer" ||
      logout?.provider_logout === "always") &&
    typeof logout.backchannel_logout === "boolean"
  ) {
    status.logout = logout as ProductLogoutServerPolicy;
  }
  if (isFrontendPerformanceScope(record.frontend_performance_scope)) {
    status.frontend_performance_scope = record.frontend_performance_scope;
  }
  const capabilities = record.frontend_performance_capabilities;
  if (Array.isArray(capabilities) && capabilities.length <= 32 &&
    capabilities.every((capability): capability is string =>
      typeof capability === "string" && /^[a-z0-9_]{1,64}$/.test(capability))) {
    status.frontend_performance_capabilities = [...new Set(capabilities)];
  }
  const automation = record.automation;
  if (
    typeof automation?.enabled === "boolean" &&
    typeof automation.active_clients === "number" &&
    typeof automation.credential_max_age_ms === "number"
  ) {
    status.automation = automation as ProductAutomationServerPolicy;
  }
  if (
    typeof record.passkeys?.enabled === "boolean" &&
    typeof record.passkeys.prompt_after_login === "boolean" &&
    typeof record.passkeys.session_refresh_enabled === "boolean"
  ) {
    status.passkeys = {
      enabled: record.passkeys.enabled,
      prompt_after_login: record.passkeys.prompt_after_login,
      session_refresh_enabled: record.passkeys.session_refresh_enabled,
    };
  }
  status.providers = parseAuthOidcProviders(record.providers);
  status.login_method_order = resolveProductLoginMethodOrder(
    record.login_method_order,
    status.password_enabled !== false,
    status.providers ?? [],
  );
  if (Array.isArray(record.host_plugins)) {
    status.host_plugins = parseAuthHostPlugins(record.host_plugins);
  }
  const me = productMeFromJson(record.me);
  if (record.me != null && !me) return undefined;
  if (me) status.me = me;
  return status;
}
