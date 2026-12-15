/**
 * Layer 0 pure TypeScript model for the 4-layer Matrix Model Supply architecture:
 * Provider, Account, Model, and Offering (req-6m3v9a, req-v2p901..req-v2p908).
 *
 * Product copy uses Model, Provider, and Runtime (never Vendor). Protocol,
 * adapter, and package details stay confined to setup and diagnostics views.
 */

export type RuntimeProtocol =
  | "native"
  | "openai_chat"
  | "openai_responses"
  | "anthropic_messages"
  | "embeddings_v1";

export type CustomEndpointProtocol = Exclude<RuntimeProtocol, "native" | "embeddings_v1">;

export type SupplyTask = "agentic" | "apply" | "embed" | "rerank" | "search" | "compact" | "image";

export type CapabilityEvidence = "declared" | "discovered" | "verified" | "unsupported" | "unknown";

export type LineagePrecision = "exact" | "family" | "unknown";

export type AddAccountSourceKind = "official" | "preset" | "custom";

export interface SupplyProvider {
  readonly providerKey: string;
  readonly revision: number;
  readonly label: string;
  readonly origin: string;
  readonly sourceKind: AddAccountSourceKind;
  readonly supportsServingHostPin: boolean;
  readonly supportsZdrPin: boolean;
  readonly schemaFields: readonly SchemaFieldSpec[];
  readonly searchableModels: readonly string[];
  /** Diagnostics-only metadata; hidden from ordinary copy. */
  readonly diagnostics: {
    readonly protocol: RuntimeProtocol;
    readonly descriptorDigest: string;
    readonly packageId?: string;
  };
}

export interface SchemaFieldSpec {
  readonly key: string;
  readonly label: string;
  readonly secret: boolean;
  readonly required: boolean;
  readonly placeholder: string;
  readonly helpText: string;
}

export interface SupplyAccount {
  readonly accountId: string;
  readonly label: string;
  readonly providerKey: string;
  readonly identityLabel: string;
  readonly entitlementId: string;
  readonly billingMode: "subscription" | "api_usd";
  readonly credentialGeneration: number;
  readonly agentInitiatedAllowed: boolean;
  readonly ready: boolean;
}

export interface SupplyModel {
  readonly modelId: string;
  readonly revision: number;
  readonly canonicalId: string;
  readonly displayName: string;
  readonly makerKey: string;
  readonly lineage: LineagePrecision;
}

export interface SupplyOffering {
  readonly offeringId: string;
  readonly offeringRevision: number;
  readonly providerKey: string;
  readonly providerLabel: string;
  readonly modelId: string;
  readonly modelName: string;
  readonly makerKey: string;
  readonly runtimeLabel: string;
  readonly remoteId: string;
  readonly task: SupplyTask;
  readonly lineage: LineagePrecision;
  readonly contextWindow: number;
  readonly dataPolicy: string;
  readonly zdrSupported: boolean;
  readonly servingHosts: readonly string[];
  readonly servingHostPin?: ServingHostPinInput | undefined;
  readonly capabilities: Readonly<Record<string, CapabilityEvidence>>;
  readonly protocol: RuntimeProtocol;
}

export interface ServingHostPinInput {
  readonly pinnedHosts: readonly string[];
  readonly allowFallbacks: boolean;
  readonly requireZdr: boolean;
  readonly dataCollectionDeny: boolean;
}

export interface SupplyAgentRef {
  readonly agentId: string;
  readonly label: string;
  readonly currentRevision: number;
}

export interface RelaceGrantSummary {
  readonly grantId: string;
  readonly agentId: string;
  readonly agentRevision: number;
  readonly toolId: string;
  readonly toolRevision: number;
  readonly task: "apply" | "embed";
  readonly offeringId: string;
  readonly offeringRevision: number;
  readonly accountId: string;
  readonly entitlementId: string;
  readonly expiresAtMs: number;
  readonly capUsdMicros: number;
  readonly spentUsdMicros: number;
  readonly heldUsdMicros: number;
  readonly revoked: boolean;
}

export interface RelaceGrantDraft {
  readonly task: "apply" | "embed";
  readonly agentId: string;
  readonly agentRevision: number;
  readonly offeringId: string;
  readonly offeringRevision: number;
  readonly accountId?: string | undefined;
  readonly capUsd: string;
  readonly expiryHours: number;
  readonly ownerConfirmed: boolean;
}

export interface CustomEndpointDraft {
  readonly providerKey: string;
  readonly label: string;
  readonly baseUrl: string;
  readonly protocol: CustomEndpointProtocol;
  readonly apiKey: string;
  readonly modelsText: string;
  readonly previousOrigin?: string | undefined;
  readonly ownerConfirmedOriginChange: boolean;
  readonly freshKeyProvided: boolean;
}

export interface CustomEndpointSummary {
  readonly providerId: string;
  readonly providerRevision: number;
  readonly providerKey: string;
  readonly revision: number;
  readonly label: string;
  readonly origin: string;
  readonly path: string;
  readonly baseUrl: string;
  readonly protocol: RuntimeProtocol;
  readonly models: readonly string[];
  readonly credentialGeneration: number;
  readonly descriptorDigest: string;
  readonly accountId?: string | undefined;
}

export interface SavedServingHostPinSummary {
  readonly scopeKey: string;
  readonly offeringId: string;
  readonly offeringRevision: number;
  readonly agentId?: string | undefined;
  readonly agentRevision?: number | undefined;
  readonly pinnedHosts: readonly string[];
  readonly allowFallbacks: boolean;
  readonly requireZdr: boolean;
  readonly dataCollectionDeny: boolean;
}

export interface SupplyFeedback {
  readonly tone: "success" | "error";
  readonly message: string;
}

export interface ValidationResult {
  readonly ok: boolean;
  readonly errors: readonly string[];
  readonly warnings: readonly string[];
}

export const BUILTIN_ADD_ACCOUNT_CATALOG: readonly SupplyProvider[] = [
  {
    providerKey: "anthropic",
    revision: 1,
    label: "Anthropic",
    origin: "https://api.anthropic.com",
    sourceKind: "official",
    supportsServingHostPin: false,
    supportsZdrPin: false,
    schemaFields: [
      {
        key: "api_key",
        label: "API Key",
        secret: true,
        required: true,
        placeholder: "Anthropic API key",
        helpText: "Stored in vault; paid API agent-initiated use defaults off.",
      },
    ],
    searchableModels: ["claude", "claude opus", "claude sonnet"],
    diagnostics: { protocol: "anthropic_messages", descriptorDigest: "builtin" },
  },
  {
    providerKey: "openai",
    revision: 1,
    label: "OpenAI",
    origin: "https://api.openai.com",
    sourceKind: "official",
    supportsServingHostPin: false,
    supportsZdrPin: false,
    schemaFields: [
      {
        key: "api_key",
        label: "API Key",
        secret: true,
        required: true,
        placeholder: "OpenAI API key",
        helpText: "Stored in vault; paid API agent-initiated use defaults off.",
      },
    ],
    searchableModels: ["gpt", "astra", "sol", "luna", "codex"],
    diagnostics: { protocol: "openai_responses", descriptorDigest: "builtin" },
  },
  {
    providerKey: "deepseek",
    revision: 1,
    label: "DeepSeek",
    origin: "https://api.deepseek.com",
    sourceKind: "official",
    supportsServingHostPin: false,
    supportsZdrPin: false,
    schemaFields: [
      {
        key: "api_key",
        label: "API Key",
        secret: true,
        required: true,
        placeholder: "DeepSeek API key",
        helpText: "Direct DeepSeek API key.",
      },
    ],
    searchableModels: ["deepseek", "deepseek r1", "deepseek flash"],
    diagnostics: { protocol: "openai_chat", descriptorDigest: "builtin" },
  },
  {
    providerKey: "cloudflare-workers-ai",
    revision: 1,
    label: "Cloudflare Workers AI",
    origin: "https://api.cloudflare.com",
    sourceKind: "preset",
    supportsServingHostPin: false,
    supportsZdrPin: false,
    schemaFields: [
      {
        key: "account_id",
        label: "Cloudflare Account ID",
        secret: false,
        required: true,
        placeholder: "32-character hex Account ID",
        helpText: "Validated 32-hex Cloudflare Account ID path segment.",
      },
      {
        key: "api_token",
        label: "API Token",
        secret: true,
        required: true,
        placeholder: "Cloudflare Workers AI API token",
        helpText: "Scoped bearer token stored in vault.",
      },
    ],
    searchableModels: ["deepseek", "deepseek r1", "qwen", "llama"],
    diagnostics: {
      protocol: "openai_chat",
      descriptorDigest: "0d006b1364e2b3ec9432181ee3814c0b5071ecbe078380bac3b5635556eca1f0",
    },
  },
  {
    providerKey: "openrouter",
    revision: 1,
    label: "OpenRouter",
    origin: "https://openrouter.ai",
    sourceKind: "preset",
    supportsServingHostPin: true,
    supportsZdrPin: true,
    schemaFields: [
      {
        key: "api_key",
        label: "OpenRouter API Key",
        secret: true,
        required: true,
        placeholder: "OpenRouter API key",
        helpText: "Own OpenRouter credits only; Anthropic BYOK forwarding is blocked.",
      },
    ],
    searchableModels: ["deepseek", "claude", "opus", "astra", "gemini", "openrouter"],
    diagnostics: {
      protocol: "openai_chat",
      descriptorDigest: "ccf01ab5ae78a10825fff62f1395d6b5ac2d645dadc247d0eec00d858b9d54a6",
    },
  },
  {
    providerKey: "relace",
    revision: 1,
    label: "Relace",
    origin: "https://api.relace.run",
    sourceKind: "preset",
    supportsServingHostPin: false,
    supportsZdrPin: false,
    schemaFields: [
      {
        key: "api_key",
        label: "Relace API Key",
        secret: true,
        required: true,
        placeholder: "Relace API key",
        helpText: "Specialized Fast Apply and Embed tool access via capped owner grants.",
      },
    ],
    searchableModels: ["relace", "fast apply", "embed", "apply"],
    diagnostics: {
      protocol: "openai_chat",
      descriptorDigest: "88762b679b85c989c6dffc426cb1196dfa62a21173cbcc4b85823694a7cb492c",
    },
  },
  {
    providerKey: "custom-endpoint",
    revision: 1,
    label: "Custom Endpoint",
    origin: "",
    sourceKind: "custom",
    supportsServingHostPin: false,
    supportsZdrPin: false,
    schemaFields: [
      {
        key: "base_url",
        label: "Base URL",
        secret: false,
        required: true,
        placeholder: "https://llm.example.org/v1/chat/completions",
        helpText: "Public HTTPS endpoint validated against SSRF and reserved host guards.",
      },
      {
        key: "api_key",
        label: "Vault API Key",
        secret: true,
        required: true,
        placeholder: "Endpoint API key",
        helpText: "Changing origin requires a fresh key binding and explicit owner confirmation.",
      },
    ],
    searchableModels: ["custom", "endpoint", "self-hosted", "local"],
    diagnostics: { protocol: "openai_chat", descriptorDigest: "tier-3-owner" },
  },
];

/**
 * Format ordinary product copy per req-v2p908:
 * "Model · via <Provider> · on <Runtime>"
 * Omit "via <Provider>" when maker key equals provider key.
 */
export function formatSupplyLabel(input: {
  modelName: string;
  makerKey: string;
  providerKey: string;
  providerLabel: string;
  runtimeLabel: string;
}): string {
  const sameAuthority =
    input.makerKey.trim().toLowerCase() === input.providerKey.trim().toLowerCase();
  if (sameAuthority) {
    return `${input.modelName} · on ${input.runtimeLabel}`;
  }
  return `${input.modelName} · via ${input.providerLabel} · on ${input.runtimeLabel}`;
}

/**
 * Unified Accounts -> + Add account search across Official, Provider Presets,
 * and Custom Endpoint. Searching "DeepSeek" returns Direct DeepSeek,
 * Cloudflare Workers AI, and OpenRouter.
 */
export function searchAddAccountCatalog(
  query: string,
  catalog: readonly SupplyProvider[] = BUILTIN_ADD_ACCOUNT_CATALOG,
): SupplyProvider[] {
  const terms = query.toLowerCase().trim().split(/\s+/).filter(Boolean);
  if (terms.length === 0) return [...catalog];
  return catalog.filter((entry) => {
    const haystack = [entry.providerKey, entry.label, entry.sourceKind, ...entry.searchableModels]
      .join(" ")
      .toLowerCase();
    return terms.every((term) => haystack.includes(term));
  });
}

export function isDynamicTarget(remoteId: string): boolean {
  const trimmed = remoteId.trim().toLowerCase();
  return (
    trimmed === "openrouter/auto" ||
    trimmed === "auto" ||
    trimmed.endsWith("/auto") ||
    trimmed.includes(":auto")
  );
}

export function isFencedManualOnlyOffering(offering: SupplyOffering): boolean {
  const evidence = offering.capabilities[offering.task] ?? "unknown";
  return (
    isDynamicTarget(offering.remoteId) || offering.lineage === "unknown" || evidence !== "verified"
  );
}

export function isOfferingEligibleForDefault(offering: SupplyOffering): boolean {
  return (
    offering.task === "agentic" &&
    offering.protocol !== "embeddings_v1" &&
    !isFencedManualOnlyOffering(offering)
  );
}

export interface OfferingPageResult {
  readonly items: readonly SupplyOffering[];
  readonly total: number;
  readonly page: number;
  readonly pageCount: number;
  readonly pageSize: number;
}

/**
 * Filter and page offerings deterministically. Primary / New Session pickers
 * pass `surface: "primary"` so non-agentic tools (apply, embed) never leak in;
 * Skills & MCP tools pass `surface: "tools"`. Never offers "Enable all".
 */
export function filterAndPageOfferings(
  offerings: readonly SupplyOffering[],
  options: {
    query?: string;
    providerKey?: string;
    surface: "primary" | "tools";
    page: number;
    pageSize: number;
  },
): OfferingPageResult {
  const safeSize = Math.max(1, Math.min(100, Math.floor(options.pageSize)));
  const terms = (options.query ?? "").toLowerCase().trim().split(/\s+/).filter(Boolean);
  const filtered = offerings.filter((offering) => {
    if (options.providerKey && offering.providerKey !== options.providerKey) return false;
    if (options.surface === "primary" && offering.task !== "agentic") return false;
    if (options.surface === "tools" && offering.task === "agentic") return false;
    if (terms.length === 0) return true;
    const hay =
      `${offering.modelName} ${offering.remoteId} ${offering.providerLabel} ${offering.task}`.toLowerCase();
    return terms.every((term) => hay.includes(term));
  });
  const pageCount = Math.max(1, Math.ceil(filtered.length / safeSize));
  const page = Math.max(1, Math.min(pageCount, Math.floor(options.page)));
  const start = (page - 1) * safeSize;
  return {
    items: filtered.slice(start, start + safeSize),
    total: filtered.length,
    page,
    pageCount,
    pageSize: safeSize,
  };
}

/**
 * Quick "Create Agent" is offered only when an eligible verified agentic default
 * is chosen within the shortlist. Never auto-generates Agents per model.
 */
export function canOfferQuickCreateAgent(
  shortlist: readonly SupplyOffering[],
  defaultOfferingKey: string | null,
): boolean {
  if (!defaultOfferingKey || shortlist.length === 0) return false;
  const chosen = shortlist.find(
    (item) => `${item.offeringId}@${item.offeringRevision}` === defaultOfferingKey,
  );
  return chosen !== undefined && isOfferingEligibleForDefault(chosen);
}

export function validateServingHostPin(
  offering: SupplyOffering,
  pin: ServingHostPinInput,
): ValidationResult {
  const errors: string[] = [];
  const warnings: string[] = [];
  if (pin.pinnedHosts.length > 0) {
    if (pin.allowFallbacks) {
      errors.push("Serving Host pins cannot relax with fallbacks enabled.");
    }
    for (const host of pin.pinnedHosts) {
      if (!offering.servingHosts.includes(host)) {
        errors.push(`Serving Host "${host}" is not available for ${offering.remoteId}.`);
      }
    }
  }
  if (pin.requireZdr) {
    if (!offering.zdrSupported || offering.dataPolicy !== "zdr") {
      errors.push(`Zero Data Retention (ZDR) cannot be enforced for ${offering.remoteId}.`);
    }
    if (pin.allowFallbacks) {
      errors.push("ZDR pin cannot relax with fallbacks enabled.");
    }
  }
  if (isFencedManualOnlyOffering(offering)) {
    warnings.push(
      "Manual per-use selection only: fenced from defaults, Routes, Reviews, and Automations.",
    );
  }
  return { ok: errors.length === 0, errors, warnings };
}

export function validateRelaceGrantDraft(draft: RelaceGrantDraft): ValidationResult {
  const errors: string[] = [];
  const warnings: string[] = [
    "Paid API agent-initiated use remains off by default; this grant authorizes only the selected specialized tool.",
  ];
  if (!draft.agentId.trim() || draft.agentRevision <= 0) {
    errors.push("Select a pinned Agent revision.");
  }
  if (!draft.offeringId.trim() || draft.offeringRevision <= 0) {
    errors.push("Select a verified specialized Offering revision.");
  }
  const usd = Number(draft.capUsd);
  if (!Number.isFinite(usd) || usd <= 0 || usd > 10_000) {
    errors.push("Enter a finite cumulative USD cap greater than $0.");
  }
  if (
    !Number.isFinite(draft.expiryHours) ||
    draft.expiryHours <= 0 ||
    draft.expiryHours > 24 * 365
  ) {
    errors.push("Enter a valid finite expiry duration.");
  }
  if (!draft.ownerConfirmed) {
    errors.push("Explicit owner confirmation is required to issue a specialized tool grant.");
  }
  return { ok: errors.length === 0, errors, warnings };
}

const RESERVED_CUSTOM_HOSTS = [
  "anthropic.com",
  "claude.ai",
  "claude.com",
  "anthropic.ai",
  "google.com",
  "googleapis.com",
  "googleusercontent.com",
  "gstatic.com",
  "antigravity.dev",
  "openai.com",
  "chatgpt.com",
  "deepseek.com",
  "localhost",
  "internal",
  "local",
  "home.arpa",
  "gateway.ai.cloudflare.com",
];

const RESERVED_PROVIDER_KEYS = new Set([
  "anthropic",
  "google",
  "openai",
  "deepseek",
  "xai",
  "antigravity",
  "claude-code",
  "codex",
  "pi",
  "matrix-pi",
  "cloudflare-workers-ai",
  "openrouter",
  "relace",
]);

function isIpLiteralHost(hostname: string): boolean {
  if (hostname.startsWith("[") || hostname.includes(":")) return true;
  if (/^\d+(?:\.\d+){0,3}$/.test(hostname)) return true;
  return false;
}

export function validateCustomEndpointDraft(draft: CustomEndpointDraft): ValidationResult {
  const errors: string[] = [];
  const warnings: string[] = [];
  const key = draft.providerKey.trim();
  if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(key) || key.length > 64) {
    errors.push("Provider key must be lowercase letters, digits, and single hyphens.");
  } else if (RESERVED_PROVIDER_KEYS.has(key) || key.startsWith("matrix-pi-")) {
    errors.push(`Provider key "${key}" collides with a built-in Provider.`);
  }
  if (!draft.label.trim() || draft.label.trim().length > 80) {
    errors.push("Label is required (1-80 characters).");
  }
  const rawUrl = draft.baseUrl.trim();
  let parsedOrigin: string | undefined;
  if (!rawUrl.startsWith("https://")) {
    errors.push("Base URL must use https://.");
  } else if (/[@%\\?#\s]/.test(rawUrl)) {
    errors.push("Base URL cannot contain userinfo, query strings, fragments, or encoded escapes.");
  } else {
    try {
      const parsed = new URL(rawUrl);
      const host = parsed.hostname.toLowerCase().replace(/\.$/, "");
      if (parsed.port && parsed.port !== "443") {
        errors.push("Base URL must use standard HTTPS port 443.");
      }
      if (isIpLiteralHost(host) || !host.includes(".")) {
        errors.push("Base URL must use a public DNS host, never an IP literal.");
      }
      if (RESERVED_CUSTOM_HOSTS.some((r) => host === r || host.endsWith(`.${r}`))) {
        errors.push(`Destination "${host}" is reserved and cannot be used as a Custom Endpoint.`);
      }
      parsedOrigin = parsed.origin;
    } catch {
      errors.push("Base URL is not a valid HTTPS URL.");
    }
  }
  const models = draft.modelsText
    .split(/[\n,]+/)
    .map((m) => m.trim())
    .filter(Boolean);
  if (models.length === 0 || models.length > 256) {
    errors.push("Provide between 1 and 256 static model IDs.");
  }
  const keyTrimmed = draft.apiKey.trim();
  if (keyTrimmed.startsWith("sk-ant-") || keyTrimmed.startsWith("ya29.")) {
    errors.push("Protected Anthropic or Google credentials cannot be bound to a Custom Endpoint.");
  }
  const originChanged = Boolean(
    draft.previousOrigin && parsedOrigin && parsedOrigin !== draft.previousOrigin,
  );
  if (originChanged) {
    warnings.push(
      "Origin changed: a fresh credential binding and explicit owner confirmation are required.",
    );
    if (!draft.ownerConfirmedOriginChange) {
      errors.push("Confirm the origin change before saving.");
    }
    if (!draft.freshKeyProvided || !keyTrimmed) {
      errors.push("Provide a fresh API key when changing the endpoint origin.");
    }
  } else if (!keyTrimmed) {
    errors.push("Vault API key is required to save or update a Custom Endpoint.");
  }
  return { ok: errors.length === 0, errors, warnings };
}
