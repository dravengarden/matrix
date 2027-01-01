import { isTruthy } from "./truth.ts";
import { MARKS } from "./providerMarks.generated.ts";
import { array, record } from "../crates/service/contract.generated.ts";

// AgentPicker reads display labels from this catalog. Do not set an
// override on the agent: the service still chooses the launch options.
export function presets(id: string, choice: unknown): readonly unknown[] {
  const rows = MARKS.find(p => p.id === id)?.presets ?? [];
  if (id !== "antigravity" || !record(choice) || choice["session_options"] !== true ||
      !array(choice["accounts"])) return rows;
  // models::offer publishes the same startup pair on every Antigravity account.
  const models = choice["accounts"].filter(record).find(a => a["provider"] === id)?.["models"];
  const model = array(models) && models.filter(record).find(m => typeof m["default"] === "string");
  const others = rows.map(p => ({...p, is_default:false}));
  if (!isTruthy(model) || typeof model["value"] !== "string" || typeof model["name"] !== "string" ||
      !array(model["efforts"])) return others;
  const effort = model["efforts"].filter(record).find(e => e["value"] === model["default"]);
  if (effort == null || typeof effort["name"] !== "string") return others;
  const same = rows.findIndex(p => {
    const values: unknown = p.values;
    return record(values) && values["model"] === model["value"] && values["thought_level"] === model["default"];
  });
  if (same >= 0) return rows.map((p, n) => ({...p, is_default: n === same}));
  const name = model["name"] + " · " + effort["name"];
  return [...others, {id:model["value"] + "-" + model["default"], name, detail:name, is_default:true,
    values:{model:model["value"],thought_level:model["default"]}}];
}

// The old reader and composer resolve their meter through the public provider
// catalog. This entry is presentation only, with no installable artifact.
export function contextProviders(choice: unknown): readonly unknown[] {
  if (!record(choice) || choice["settings_quota"] !== true || choice["compact"] !== true) return [];
  return [
    ...entry("codex", choice["context_display"], choice),
    ...entry("antigravity", choice["context_display_antigravity"], choice),
  ];
}
function entry(id: string, source: unknown, choice: unknown): readonly unknown[] {
  if (!record(source)) return [];
  const surfaces = Object.fromEntries(
    ["card", "setup", "settings", "information", "empty", "loading", "error", "session"].map(
      slot => [slot, { component: "stack", direction: "column", gap: "sm", children: [] }],
    ),
  );
  return [{
    provider_id: id, provider_version: source["version"], publisher: source["publisher"],
    package_digest: source["package_digest"], artifact_digest: null,
    authentication_scope: id, release_state: "unbound", supported_platforms: [],
    contract_fingerprint: source["contract_fingerprint"],
    manifest: {
      id, version: source["version"], publisher: source["publisher"],
      sdk_version: source["sdk_version"], display: source["display"],
      compatibility: source["compatibility"],
      ui: { schema_version: source["schema"], assets: source["assets"], surfaces },
      logic: { schema_version: 1, state: [], messages: [], reducers: [], effects: [] },
      configuration: { schema_version: 1, presets: presets(id, choice), options: [] },
      authentication: { schema_version: 1, required: false, methods: [] },
      host: { schema_version: 1, features: [], tool_presentations: [],
        conversation_compaction: { aliases: ["compact"], fallback_command: "compact" } },
    },
  }];
}
