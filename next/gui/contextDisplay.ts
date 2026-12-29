import { record } from "../crates/service/contract.generated.ts";

// The old reader and composer resolve their meter through the public provider
// catalog. This entry is presentation only, with no installable artifact.
export function contextProviders(choice: unknown): readonly unknown[] {
  if (!record(choice) || choice["settings_quota"] !== true || choice["compact"] !== true) return [];
  const source = choice["context_display"];
  if (!record(source)) return [];
  const surfaces = Object.fromEntries(
    ["card", "setup", "settings", "information", "empty", "loading", "error", "session"].map(
      slot => [slot, { component: "stack", direction: "column", gap: "sm", children: [] }],
    ),
  );
  return [{
    provider_id: "codex", provider_version: source["version"], publisher: source["publisher"],
    package_digest: source["package_digest"], artifact_digest: null,
    authentication_scope: "codex", release_state: "unbound", supported_platforms: [],
    contract_fingerprint: source["contract_fingerprint"],
    manifest: {
      id: "codex", version: source["version"], publisher: source["publisher"],
      sdk_version: source["sdk_version"], display: source["display"],
      compatibility: source["compatibility"],
      ui: { schema_version: source["schema"], assets: source["assets"], surfaces },
      logic: { schema_version: 1, state: [], messages: [], reducers: [], effects: [] },
      configuration: { schema_version: 1, presets: [], options: [] },
      authentication: { schema_version: 1, required: false, methods: [] },
      host: { schema_version: 2, features: [], tool_presentations: [],
        conversation_compaction: { aliases: ["compact"], fallback_command: "compact" } },
    },
  }];
}
