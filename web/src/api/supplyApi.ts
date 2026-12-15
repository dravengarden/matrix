import type {
  CapabilityEvidence,
  CustomEndpointProtocol,
  CustomEndpointSummary,
  LineagePrecision,
  RelaceGrantSummary,
  RuntimeProtocol,
  SavedServingHostPinSummary,
  SupplyAccount,
  SupplyAgentRef,
  SupplyOffering,
  SupplyProvider,
  SupplyTask,
} from "../supply/supplyModel";
import { BUILTIN_ADD_ACCOUNT_CATALOG } from "../supply/supplyModel";
import { apiFetchJson, apiFetchText } from "./httpClient";
import { providerApiFetch } from "./providerApi";

export interface SupplyOverviewParams {
  readonly providerId?: string | undefined;
  readonly task?: SupplyTask | undefined;
  readonly after?: string | undefined;
  readonly limit?: number | undefined;
}

export interface SupplyProviderDto {
  readonly provider_id: string;
  readonly revision: number;
  readonly provider_key: string;
  readonly descriptor_digest: string;
  readonly label: string;
  readonly endpoint: string;
}

export interface SupplyModelDto {
  readonly model_id: string;
  readonly revision: number;
  readonly canonical_id: string;
  readonly maker: string;
  readonly lineage: LineagePrecision;
}

export interface SupplyOfferingDto {
  readonly offering_id: string;
  readonly offering_revision: number;
  readonly provider_id: string;
  readonly provider_revision: number;
  readonly provider_key: string;
  readonly provider_label: string;
  readonly model_id: string;
  readonly model_revision: number;
  readonly canonical_id: string;
  readonly maker: string;
  readonly lineage: LineagePrecision;
  readonly remote_id: string;
  readonly endpoint: string;
  readonly protocol: RuntimeProtocol;
  readonly pricing_revision: number;
  readonly context_window: number;
  readonly data_policy: string;
  readonly zdr_supported: boolean;
  readonly serving_hosts: readonly string[];
  readonly serving_host_pin?:
    | {
        readonly pinned_hosts: readonly string[];
        readonly allow_fallbacks: boolean;
        readonly require_zdr: boolean;
        readonly data_collection_deny: boolean;
      }
    | null
    | undefined;
  readonly capabilities: Readonly<Record<string, CapabilityEvidence>>;
  readonly task: SupplyTask;
}

export interface OfferingsPageMetaDto {
  readonly limit: number;
  readonly has_more: boolean;
  readonly next_cursor: string | null;
}

export interface CustomEndpointDto {
  readonly provider_id: string;
  readonly provider_revision: number;
  readonly provider_key: string;
  readonly revision: number;
  readonly label: string;
  readonly origin: string;
  readonly path: string;
  readonly base_url: string;
  readonly protocol: RuntimeProtocol;
  readonly models: readonly string[];
  readonly credential_generation: number;
  readonly descriptor_digest: string;
  readonly created_at_ms: number;
  readonly account_id?: string | null | undefined;
  readonly offerings_count?: number | undefined;
}

export interface SupplyAccountDto {
  readonly account_id: string;
  readonly label: string;
  readonly provider_id: string;
  readonly provider_key: string;
  readonly billing_mode: "subscription" | "api_usd";
  readonly entitlement_id: string | null;
  readonly credential_generation: number;
  readonly agent_initiated_allowed: boolean;
  readonly ready: boolean;
}

export interface SupplyAgentDto {
  readonly agent_id: string;
  readonly label: string;
  readonly current_revision: number;
  readonly runtime: string;
  readonly backend_id: string;
  readonly account_id: string;
}

export interface SupplyToolGrantDto {
  readonly grant_id: string;
  readonly task: "apply" | "embed";
  readonly tool_id: string;
  readonly tool_revision: number;
  readonly offering_id: string;
  readonly offering_revision: number;
  readonly agent_id: string;
  readonly agent_revision: number;
  readonly account_id: string;
  readonly credential_generation: number;
  readonly entitlement_id: string;
  readonly usd_cap_micros: number;
  readonly spent_usd_micros: number;
  readonly held_usd_micros: number;
  readonly expires_at_ms: number;
  readonly revoked: boolean;
  readonly created_at_ms: number;
  readonly revoked_at_ms: number | null;
}

export interface SavedServingHostPinDto {
  readonly scope_key: string;
  readonly offering_id: string;
  readonly offering_revision: number;
  readonly agent_id?: string | undefined;
  readonly agent_revision?: number | undefined;
  readonly pinned_hosts: readonly string[];
  readonly allow_fallbacks: boolean;
  readonly require_zdr: boolean;
  readonly data_collection_deny: boolean;
  readonly updated_at_ms: number;
}

export interface SupplyOverviewResponse {
  readonly providers: readonly SupplyProviderDto[];
  readonly models: readonly SupplyModelDto[];
  readonly offerings: readonly SupplyOfferingDto[];
  readonly offerings_page: OfferingsPageMetaDto;
  readonly custom_endpoints: readonly CustomEndpointDto[];
  readonly accounts: readonly SupplyAccountDto[];
  readonly agents: readonly SupplyAgentDto[];
  readonly tool_grants: readonly SupplyToolGrantDto[];
  readonly serving_host_pins: readonly SavedServingHostPinDto[];
}

export interface SaveCustomEndpointRequest {
  readonly provider_key: string;
  readonly label: string;
  readonly base_url: string;
  readonly protocol: CustomEndpointProtocol;
  readonly auth?: "bearer" | "api_key" | undefined;
  readonly models: readonly string[];
  readonly api_token: string;
  readonly account_id?: string | undefined;
  readonly expected_revision?: number | undefined;
  readonly provider_id?: string | undefined;
  readonly provider_revision?: number | undefined;
  readonly credential_generation?: number | undefined;
  readonly owner_confirmed_origin_change: boolean;
}

export interface IssueToolGrantRequest {
  readonly owner_confirmed: boolean;
  readonly operation_id?: string | undefined;
  readonly agent_id: string;
  readonly agent_revision: number;
  readonly task: "apply" | "embed";
  readonly offering_id: string;
  readonly offering_revision: number;
  readonly tool_id?: string | undefined;
  readonly tool_revision?: number | undefined;
  readonly account_id?: string | undefined;
  readonly credential_generation?: number | undefined;
  readonly entitlement_id?: string | undefined;
  readonly usd_cap_micros: number;
  readonly expires_at_ms: number;
}

export interface SaveServingHostPinRequest {
  readonly offering_id: string;
  readonly offering_revision: number;
  readonly agent_id?: string | undefined;
  readonly agent_revision?: number | undefined;
  readonly pinned_hosts: readonly string[];
  readonly allow_fallbacks: boolean;
  readonly require_zdr: boolean;
  readonly data_collection_deny: boolean;
}

export class SupplyApiError extends Error {
  readonly status: number;

  constructor(message: string, status: number, options?: ErrorOptions) {
    super(message, options);
    this.name = "SupplyApiError";
    this.status = status;
  }
}

async function readApiError(response: Response, fallback: string): Promise<Error> {
  try {
    const raw = await apiFetchText(response);
    if (raw.trim()) {
      try {
        const parsed = JSON.parse(raw) as { error?: { message?: unknown; code?: unknown } };
        if (typeof parsed?.error?.message === "string" && parsed.error.message.trim()) {
          return new SupplyApiError(parsed.error.message, response.status);
        }
        if (typeof parsed?.error?.code === "string" && parsed.error.code.trim()) {
          return new SupplyApiError(parsed.error.code, response.status);
        }
      } catch {
        return new SupplyApiError(raw.trim(), response.status);
      }
    }
  } catch (cause) {
    return new SupplyApiError(`${fallback} (${response.status})`, response.status, { cause });
  }
  return new SupplyApiError(`${fallback} (${response.status})`, response.status);
}

async function expectJson<T>(response: Response, fallback: string): Promise<T> {
  if (!response.ok) {
    throw await readApiError(response, fallback);
  }
  return apiFetchJson<T>(response);
}

export async function fetchSupplyOverview(
  params?: SupplyOverviewParams,
  signal?: AbortSignal,
): Promise<SupplyOverviewResponse> {
  const qs = new URLSearchParams();
  if (params?.providerId) qs.set("provider_id", params.providerId);
  if (params?.task) qs.set("task", params.task);
  if (params?.after) qs.set("after", params.after);
  if (params?.limit !== undefined) qs.set("limit", String(params.limit));
  const query = qs.toString();
  const url = query ? `/api/supply/overview?${query}` : "/api/supply/overview";
  const response = await providerApiFetch(url, {
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
  });
  return expectJson<SupplyOverviewResponse>(response, "Could not load model supply overview");
}

export async function saveCustomEndpoint(
  request: SaveCustomEndpointRequest,
  signal?: AbortSignal,
): Promise<CustomEndpointDto> {
  const response = await providerApiFetch("/api/supply/custom-endpoints", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    cache: "no-store",
    body: JSON.stringify(request),
    ...(signal === undefined ? {} : { signal }),
  });
  return expectJson<CustomEndpointDto>(response, "Could not save Custom Endpoint");
}

export async function issueRelaceToolGrant(
  request: IssueToolGrantRequest,
  signal?: AbortSignal,
): Promise<SupplyToolGrantDto> {
  const response = await providerApiFetch("/api/supply/tool-grants", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    cache: "no-store",
    body: JSON.stringify(request),
    ...(signal === undefined ? {} : { signal }),
  });
  return expectJson<SupplyToolGrantDto>(response, "Could not issue specialized tool grant");
}

export async function revokeRelaceToolGrant(
  grantId: string,
  ownerConfirmed = true,
  signal?: AbortSignal,
): Promise<SupplyToolGrantDto> {
  const response = await providerApiFetch(
    `/api/supply/tool-grants/${encodeURIComponent(grantId)}/revoke`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      cache: "no-store",
      body: JSON.stringify({ owner_confirmed: ownerConfirmed }),
      ...(signal === undefined ? {} : { signal }),
    },
  );
  return expectJson<SupplyToolGrantDto>(response, "Could not revoke specialized tool grant");
}

export interface PassiveSpendProjectionDto {
  readonly spend_entries: readonly Record<string, unknown>[];
  readonly total_rows: number;
  readonly truncated: boolean;
  readonly earliest_recorded_at_ms?: number | undefined;
  readonly latest_recorded_at_ms?: number | undefined;
}

export async function fetchSupplyPassiveSpend(
  signal?: AbortSignal,
): Promise<PassiveSpendProjectionDto> {
  const response = await providerApiFetch("/api/supply/passive-spend", {
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
  });
  return expectJson<PassiveSpendProjectionDto>(response, "Could not load passive spend");
}

export async function saveServingHostPin(
  request: SaveServingHostPinRequest,
  signal?: AbortSignal,
): Promise<SavedServingHostPinDto> {
  const response = await providerApiFetch("/api/supply/serving-host-pins", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    cache: "no-store",
    body: JSON.stringify(request),
    ...(signal === undefined ? {} : { signal }),
  });
  return expectJson<SavedServingHostPinDto>(response, "Could not save Serving Host pin");
}

export interface MappedSupplyOverview {
  readonly providers: readonly SupplyProvider[];
  readonly accounts: readonly SupplyAccount[];
  readonly agents: readonly SupplyAgentRef[];
  readonly offerings: readonly SupplyOffering[];
  readonly grants: readonly RelaceGrantSummary[];
  readonly customEndpoints: readonly CustomEndpointSummary[];
  readonly servingHostPins: readonly SavedServingHostPinSummary[];
}

export function mapSupplyOverview(overview: SupplyOverviewResponse): MappedSupplyOverview {
  const builtinByKey = new Map(BUILTIN_ADD_ACCOUNT_CATALOG.map((p) => [p.providerKey, p]));
  const providers: SupplyProvider[] = [...BUILTIN_ADD_ACCOUNT_CATALOG];
  for (const ep of overview.custom_endpoints) {
    if (builtinByKey.has(ep.provider_key)) continue;
    providers.push({
      providerKey: ep.provider_key,
      revision: ep.revision,
      label: ep.label,
      origin: ep.origin,
      sourceKind: "custom",
      supportsServingHostPin: false,
      supportsZdrPin: false,
      schemaFields: [
        {
          key: "api_key",
          label: "Vault API Key",
          secret: true,
          required: true,
          placeholder: "Endpoint API key",
          helpText: "Stored in vault for this owner-scoped Custom Endpoint.",
        },
      ],
      searchableModels: ep.models,
      diagnostics: {
        protocol: ep.protocol,
        descriptorDigest: ep.descriptor_digest,
      },
    });
  }

  const accounts: SupplyAccount[] = overview.accounts.map((a) => ({
    accountId: a.account_id,
    label: a.label,
    providerKey: a.provider_key,
    identityLabel: a.provider_id,
    entitlementId: a.entitlement_id ?? "",
    billingMode: a.billing_mode === "subscription" ? "subscription" : "api_usd",
    credentialGeneration: a.credential_generation,
    agentInitiatedAllowed: a.agent_initiated_allowed,
    ready: a.ready,
  }));

  const agents: SupplyAgentRef[] = overview.agents.map((a) => ({
    agentId: a.agent_id,
    label: a.label,
    currentRevision: a.current_revision,
  }));

  const offerings: SupplyOffering[] = overview.offerings.map((o) => {
    const customPrefix = `custom:${o.provider_key}:`;
    const modelName = o.canonical_id.startsWith(customPrefix) ? o.remote_id : o.canonical_id;
    return {
      offeringId: o.offering_id,
      offeringRevision: o.offering_revision,
      providerKey: o.provider_key,
      providerLabel: o.provider_label,
      modelId: o.model_id,
      modelName,
      makerKey: o.maker,
      runtimeLabel: o.protocol === "native" ? "Native" : "Pi",
      remoteId: o.remote_id,
      task: o.task,
      lineage: o.lineage,
      contextWindow: o.context_window,
      dataPolicy: o.data_policy,
      zdrSupported: o.zdr_supported,
      servingHosts: o.serving_hosts,
      ...(o.serving_host_pin
        ? {
            servingHostPin: {
              pinnedHosts: o.serving_host_pin.pinned_hosts,
              allowFallbacks: o.serving_host_pin.allow_fallbacks,
              requireZdr: o.serving_host_pin.require_zdr,
              dataCollectionDeny: o.serving_host_pin.data_collection_deny,
            },
          }
        : {}),
      capabilities: o.capabilities,
      protocol: o.protocol,
    };
  });

  const grants: RelaceGrantSummary[] = overview.tool_grants.map((g) => ({
    grantId: g.grant_id,
    agentId: g.agent_id,
    agentRevision: g.agent_revision,
    toolId: g.tool_id,
    toolRevision: g.tool_revision,
    task: g.task,
    offeringId: g.offering_id,
    offeringRevision: g.offering_revision,
    accountId: g.account_id,
    entitlementId: g.entitlement_id,
    expiresAtMs: g.expires_at_ms,
    capUsdMicros: g.usd_cap_micros,
    spentUsdMicros: g.spent_usd_micros,
    heldUsdMicros: g.held_usd_micros,
    revoked: g.revoked,
  }));

  const customEndpoints: CustomEndpointSummary[] = overview.custom_endpoints.map((ep) => ({
    providerId: ep.provider_id,
    providerRevision: ep.provider_revision,
    providerKey: ep.provider_key,
    revision: ep.revision,
    label: ep.label,
    origin: ep.origin,
    path: ep.path,
    baseUrl: ep.base_url,
    protocol: ep.protocol,
    models: ep.models,
    credentialGeneration: ep.credential_generation,
    descriptorDigest: ep.descriptor_digest,
    ...(ep.account_id ? { accountId: ep.account_id } : {}),
  }));

  const servingHostPins: SavedServingHostPinSummary[] = overview.serving_host_pins.map((pin) => ({
    scopeKey: pin.scope_key,
    offeringId: pin.offering_id,
    offeringRevision: pin.offering_revision,
    agentId: pin.agent_id,
    agentRevision: pin.agent_revision,
    pinnedHosts: pin.pinned_hosts,
    allowFallbacks: pin.allow_fallbacks,
    requireZdr: pin.require_zdr,
    dataCollectionDeny: pin.data_collection_deny,
  }));

  return {
    providers,
    accounts,
    agents,
    offerings,
    grants,
    customEndpoints,
    servingHostPins,
  };
}
