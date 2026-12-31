import type { ConfigOption } from "@cowboy/web/protocol";
import type { SubscriptionAccount, SubscriptionSnapshot } from "@cowboy/web/subscriptionAccounts";
import type { ProviderUiManifest } from "@cowboy/provider-ui";
import { PROVIDER_MANIFESTS } from "./providers";

/** Provider-owned values, labels and versions come from the same repository
 * manifests as the real app. Account identities/observations below are invented. */
export const DEMO_PROVIDERS = {
  antigravity: {
    manifest: PROVIDER_MANIFESTS.antigravity,
    account: "acc-agy-primary",
    accountLabel: "Husky · Google AI Ultra",
    /** Model-vendor brand shown where accounts are compared (quota strip). */
    brand: "Gemini",
    usageProvider: "antigravity",
    preset: "gemini-neon-high",
    contextSize: 1_048_576,
  },
  "claude-code": {
    manifest: PROVIDER_MANIFESTS.claudeCode,
    account: "acc-claude-max",
    accountLabel: "Lark · Max 20x",
    /** Model-vendor brand shown where accounts are compared (quota strip). */
    brand: "Claude",
    usageProvider: "anthropic",
    preset: "opus-high",
    contextSize: 1_000_000,
  },
  codex: {
    manifest: PROVIDER_MANIFESTS.codex,
    account: "acc-codex-pro",
    accountLabel: "Pika · Pro",
    /** Model-vendor brand shown where accounts are compared (quota strip). */
    brand: "OpenAI",
    usageProvider: "openai",
    preset: "sol-6-2-max",
    contextSize: 272_000,
  },
  "deepseek-harness": {
    manifest: PROVIDER_MANIFESTS.deepseek,
    account: "acc-deepseek-lab",
    accountLabel: "Kite · API",
    /** Model-vendor brand shown where accounts are compared (quota strip). */
    brand: "DeepSeek",
    usageProvider: "deepseek",
    preset: "deepseek-flash-max",
    contextSize: 131_072,
  },
  grok: {
    manifest: PROVIDER_MANIFESTS.grok,
    account: "acc-grok-premium",
    accountLabel: "Finch · SuperGrok",
    /** Model-vendor brand shown where accounts are compared (quota strip). */
    brand: "Grok",
    usageProvider: "xai",
    preset: "grok-high",
    contextSize: 256_000,
  },
} as const;

export type DemoProviderId = keyof typeof DEMO_PROVIDERS;
export type DemoPreset = ProviderUiManifest["configuration"]["presets"][number];
export const DEMO_PROVIDER_IDS = Object.keys(DEMO_PROVIDERS) as DemoProviderId[];

export function isDemoProvider(id: unknown): id is DemoProviderId {
  return typeof id === "string" && Object.hasOwn(DEMO_PROVIDERS, id);
}

export function demoPreset(provider: DemoProviderId, presetId?: string): DemoPreset {
  const info = DEMO_PROVIDERS[provider];
  const presets = info.manifest.configuration.presets;
  return (
    presets.find((preset) => preset.id === (presetId ?? info.preset)) ??
    presets.find((preset) => preset.is_default) ??
    presets[0]!
  );
}

const MODEL_LABELS: Readonly<Record<string, string>> = {
  "gemini-4-neon": "Gemini 4 Neon",
  "gemini-4-hydrogen": "Gemini 4 Hydrogen",
  "gemini-pro-orchestrator-neon": "Gemini Pro Orchestrator",
  "claude-opus-5-5": "Claude Opus 5.5",
  "claude-sonnet-5-5": "Claude Sonnet 5.5",
  opus: "Opus 5.5",
  sonnet: "Sonnet 5.5",
  "claude-fable-5-2[1m]": "Fable 5.2",
  "gpt-6.2-sol": "6.2 Sol",
  "gpt-6.2-astra": "6.2 Astra",
  "gpt-6-luna": "6 Luna",
  '["deepseek-official","deepseek-flash"]': "DeepSeek V4.1 Flash",
};

export function modelLabel(provider: DemoProviderId, model?: string): string {
  // Grok's published preset does not pin a model; do not invent a model id.
  return model === undefined
    ? DEMO_PROVIDERS[provider].manifest.display.name
    : (MODEL_LABELS[model] ?? model);
}

export function presetModel(provider: DemoProviderId, presetId?: string): string {
  return modelLabel(provider, demoPreset(provider, presetId).values.model);
}

export function presetEffort(preset: DemoPreset): string {
  const effort =
    preset.values.effort ?? preset.values.reasoning_effort ?? preset.values.thought_level;
  return effort ? effort[0]!.toUpperCase() + effort.slice(1) : "Provider default";
}

/** Actual preset keys/values (rather than a made-up model/effort schema).
 * Available choices are the union of the Provider's published presets. */
export function demoConfigOptions(provider: DemoProviderId, presetId?: string): ConfigOption[] {
  const preset = demoPreset(provider, presetId);
  const all = DEMO_PROVIDERS[provider].manifest.configuration.presets;
  return Object.entries(preset.values).map(([id, currentValue]) => ({
    id,
    name: id === "model" ? "Model" : id === "permission_mode" ? "Access" : "Effort",
    category: id === "model" ? "model" : id === "permission_mode" ? "mode" : "thought_level",
    type: "select",
    currentValue,
    options: [
      ...new Set(all.flatMap((item) => (item.values[id] === undefined ? [] : [item.values[id]]))),
    ].map((value) => ({
      value,
      name: id === "model" ? modelLabel(provider, value) : value.replaceAll("-", " "),
    })),
  }));
}

export const DEMO_SUBSCRIPTIONS: SubscriptionSnapshot["registry"] = {
  revision: 1,
  accounts: DEMO_PROVIDER_IDS.map((provider): SubscriptionAccount => {
    const info = DEMO_PROVIDERS[provider];
    return {
      id: info.account,
      provider_id: provider,
      label: info.accountLabel,
      enabled: true,
      browser_enabled: provider !== "deepseek-harness",
    };
  }),
  defaults: Object.fromEntries(
    DEMO_PROVIDER_IDS.map((provider) => [provider, DEMO_PROVIDERS[provider].account]),
  ),
};
