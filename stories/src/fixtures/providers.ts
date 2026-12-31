import type {
  ActivityIndicator,
  ActivityLabel,
  ProviderHostContext,
  ProviderUiManifest,
  SurfaceSlot,
  ThoughtVariant,
  UiAsset,
  UiNode,
  VectorGradient,
} from "@cowboy/provider-ui";
import antigravityRaw from "../../../plugins/antigravity/provider.json";
import claudeRaw from "../../../plugins/claude-code/provider.json";
import codexRaw from "../../../plugins/codex/provider.json";
import deepseekRaw from "../../../plugins/deepseek-harness/provider.json";
import grokRaw from "../../../plugins/grok/provider.json";

interface RawProviderJson {
  id: string;
  version: string;
  publisher: string;
  sdk_version: string;
  display: {
    name: string;
    vendor: string;
    summary: string;
    accent: string;
    secondary_accent: string;
    mark_view_box: string;
    mark_path: string;
    mark_fill?: string;
    mark_gradient?: VectorGradient;
  };
  configuration_presets: ProviderUiManifest["configuration"]["presets"];
  host?: Pick<ProviderUiManifest["host"], "account_usage">;
  activity?: {
    indicator?: {
      kind: string;
      frames?: string[];
      interval_ms?: number;
    };
    label?: ActivityLabel;
    accessible_label?: string;
  };
  authentication: {
    schema_version: number;
    required: boolean;
    methods: Array<{
      id: string;
      label: string;
      flow: "device_code" | "browser_code" | "secret_input" | "service_broker";
    }>;
  };
}

function resolveIndicator(raw: RawProviderJson): ActivityIndicator {
  const ind = raw.activity?.indicator;
  if (!ind) return { kind: "progress_ring" };
  switch (ind.kind) {
    case "glyph_cycle":
      return {
        kind: "glyph_cycle",
        frames: ind.frames ?? ["·", "✢", "*", "✶"],
        interval_ms: ind.interval_ms ?? 200,
      };
    case "terminal_prompt":
      return { kind: "terminal_prompt", interval_ms: ind.interval_ms ?? 3200 };
    case "mark_pulse":
    case "asset_pulse":
      return { kind: "asset_pulse", asset: "mark", interval_ms: ind.interval_ms ?? 1650 };
    case "mark_signal":
    case "asset_signal":
      return { kind: "asset_signal", asset: "mark", interval_ms: ind.interval_ms ?? 1650 };
    case "mark_levitate":
    case "asset_levitate":
      return { kind: "asset_levitate", asset: "mark", interval_ms: ind.interval_ms ?? 2600 };
    default:
      return { kind: "progress_ring" };
  }
}

function projectProviderManifest(
  raw: RawProviderJson,
  thought: {
    variant: ThoughtVariant;
    density: "compact" | "comfortable";
    active_label: string;
    current_surface: "plain" | "soft";
  },
): ProviderUiManifest {
  const iconAsset: UiAsset = {
    id: "mark",
    role: "icon",
    media_type: "image/svg+xml",
    digest: `sha256:story-${raw.id}-mark`,
    accessible_label: `${raw.display.name} mark`,
    content: {
      kind: "vector_path",
      view_box: raw.display.mark_view_box,
      path: raw.display.mark_path,
      ...(raw.display.mark_fill ? { fill: raw.display.mark_fill } : {}),
      ...(raw.display.mark_gradient ? { gradient: raw.display.mark_gradient } : {}),
    },
  };

  const activityNode: UiNode = {
    component: "activity",
    indicator: resolveIndicator(raw),
    label: raw.activity?.label ?? {
      kind: "text",
      value: { source: "literal", value: `${raw.display.name} is working…` },
      effect: "shimmer",
    },
    accessible_label: raw.activity?.accessible_label ?? `${raw.display.name} is working`,
  };

  const surfaces: Record<SurfaceSlot, UiNode> = {
    card: {
      component: "stack",
      direction: "column",
      gap: "sm",
      children: [
        {
          component: "stack",
          direction: "row",
          gap: "sm",
          children: [
            { component: "asset", asset: "mark", size: "md" },
            {
              component: "stack",
              direction: "column",
              gap: "xs",
              children: [
                {
                  component: "text",
                  variant: "title",
                  value: { source: "literal", value: raw.display.name },
                },
                {
                  component: "text",
                  variant: "caption",
                  tone: "neutral",
                  value: { source: "literal", value: `${raw.display.vendor} · v${raw.version}` },
                },
              ],
            },
          ],
        },
        {
          component: "text",
          variant: "body",
          value: { source: "literal", value: raw.display.summary },
        },
        {
          component: "stack",
          direction: "row",
          gap: "xs",
          wrap: true,
          children: [
            {
              component: "badge",
              tone: "success",
              label: { source: "host", field: "installation_state" },
            },
            {
              component: "badge",
              tone: "primary",
              label: { source: "host", field: "authentication_state" },
            },
            {
              component: "badge",
              tone: "neutral",
              label: { source: "host", field: "machine_name" },
            },
          ],
        },
      ],
    },
    loading: activityNode,
    setup: {
      component: "stack",
      direction: "column",
      gap: "sm",
      children: [
        {
          component: "alert",
          tone: "primary",
          title: { source: "literal", value: `Connect ${raw.display.name}` },
          body: {
            source: "literal",
            value: `Authenticate ${raw.display.vendor} credentials on the target machine to start sessions.`,
          },
        },
        {
          component: "button",
          label: { source: "literal", value: `Sign in to ${raw.display.name}` },
          style: "primary",
          emit: { message: "start_auth", payload: {} },
        },
      ],
    },
    settings: {
      component: "stack",
      direction: "column",
      gap: "sm",
      children: [
        {
          component: "text",
          variant: "title",
          value: { source: "literal", value: `${raw.display.name} Runtime` },
        },
        {
          component: "text",
          variant: "caption",
          value: { source: "host", field: "provider_version" },
        },
        { component: "divider" },
        {
          component: "stack",
          direction: "row",
          gap: "sm",
          wrap: true,
          children: [
            {
              component: "button",
              label: { source: "literal", value: "Refresh status" },
              style: "secondary",
              emit: { message: "refresh", payload: {} },
            },
            {
              component: "button",
              label: { source: "literal", value: "Sign out" },
              style: "destructive",
              emit: { message: "sign_out", payload: {} },
            },
          ],
        },
      ],
    },
    information: {
      component: "stack",
      direction: "column",
      gap: "xs",
      children: [
        {
          component: "text",
          variant: "body",
          value: { source: "literal", value: raw.display.summary },
        },
        {
          component: "text",
          variant: "code",
          value: { source: "literal", value: `${raw.id}@${raw.version} (SDK ${raw.sdk_version})` },
        },
      ],
    },
    empty: {
      component: "stack",
      direction: "column",
      gap: "sm",
      children: [
        {
          component: "text",
          variant: "title",
          value: { source: "literal", value: `No ${raw.display.name} sessions yet` },
        },
        {
          component: "text",
          variant: "body",
          tone: "neutral",
          value: {
            source: "literal",
            value: `Start a new isolated worktree session backed by ${raw.display.name}.`,
          },
        },
      ],
    },
    error: {
      component: "alert",
      tone: "error",
      title: { source: "literal", value: `${raw.display.name} attention required` },
      body: { source: "host", field: "error_detail" },
    },
    session: activityNode,
  };

  return {
    id: raw.id,
    version: raw.version,
    publisher: raw.publisher,
    sdk_version: raw.sdk_version,
    display: {
      name: raw.display.name,
      vendor: raw.display.vendor,
      summary: raw.display.summary,
      accent: raw.display.accent,
      secondary_accent: raw.display.secondary_accent,
      logo_asset: "mark",
      icon_asset: "mark",
    },
    ui: {
      schema_version: 2,
      assets: [iconAsset],
      surfaces,
    },
    logic: {
      schema_version: 1,
      state: [],
      messages: [
        { id: "start_auth", payload: {} },
        { id: "refresh", payload: {} },
        { id: "sign_out", payload: {} },
      ],
      reducers: [],
      effects: [],
    },
    configuration: {
      schema_version: 1,
      presets: raw.configuration_presets,
      options: [],
    },
    host: {
      schema_version: 2,
      features: ["cache_protection_v1"],
      tool_presentations: [],
      ...(raw.host?.account_usage ? { account_usage: raw.host.account_usage } : {}),
      transcript: { schema_version: 1, thought },
    },
    authentication: {
      schema_version: raw.authentication.schema_version,
      required: raw.authentication.required,
      presentation: raw.authentication.methods.some((m) => m.flow !== "secret_input")
        ? "account"
        : "api_key",
      methods: raw.authentication.methods.map((m) => ({
        id: m.id,
        label: m.label,
        flow: m.flow,
      })),
    },
    compatibility: {
      min_controller_contract: 1,
      max_controller_contract: 2,
      min_machine_contract: 1,
      max_machine_contract: 2,
      ui_component_fingerprint: `story-ui-${raw.id}`,
      auth_contract_fingerprint: `story-auth-${raw.id}`,
    },
  };
}

export const PROVIDER_MANIFESTS = {
  claudeCode: projectProviderManifest(claudeRaw as RawProviderJson, {
    variant: "timeline",
    density: "comfortable",
    active_label: "Thinking",
    current_surface: "plain",
  }),
  codex: projectProviderManifest(codexRaw as RawProviderJson, {
    variant: "terminal",
    density: "compact",
    active_label: "Reasoning",
    current_surface: "soft",
  }),
  antigravity: projectProviderManifest(antigravityRaw as RawProviderJson, {
    variant: "signal",
    density: "comfortable",
    active_label: "Charting orbits",
    current_surface: "soft",
  }),
  grok: projectProviderManifest(grokRaw as RawProviderJson, {
    variant: "workcell",
    density: "compact",
    active_label: "Working",
    current_surface: "plain",
  }),
  deepseek: projectProviderManifest(deepseekRaw as RawProviderJson, {
    variant: "terminal",
    density: "compact",
    active_label: "Inspecting",
    current_surface: "plain",
  }),
} as const;

export const ALL_PROVIDER_MANIFESTS: readonly ProviderUiManifest[] = Object.values(
  PROVIDER_MANIFESTS,
);

export const DEFAULT_HOST_CONTEXT: ProviderHostContext = {
  provider_version: "3.20.96",
  installation_state: "active",
  authentication_state: "ready",
  distribution_state: "synced",
  machine_name: "hawk",
  error_detail: "OAuth session expired on hawk. Sign in again to resume managed calls.",
  installed: true,
  auth_ready: true,
  auth_required: true,
  machine_online: true,
  upgrade_available: false,
};
