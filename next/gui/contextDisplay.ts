import { isTruthy } from "./truth.ts";
import { MARKS } from "./providerMarks.generated.ts";
import type { MARKS as GATEWAY } from "./gatewayMark.ts";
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

type Activity = (typeof MARKS | typeof GATEWAY)[number]["activity"];
/** The moving mark and words of the activity line. `asset` is the picture that
 *  moves. Without one the page's own ring turns. */
export function loading({ activity }: { readonly activity: Activity }, asset: string | undefined): unknown {
  const line = { component: "activity", label: activity.label, accessible_label: activity.accessible_label };
  const given = activity.indicator;
  switch (given.kind) {
    case "mark_pulse":
    case "mark_levitate": {
      const kind = given.kind === "mark_pulse" ? "asset_pulse" : "asset_levitate";
      return { ...line, indicator: asset === undefined ? { kind: "progress_ring" }
        : { kind, asset, interval_ms: given.interval_ms } };
    }
    case "glyph_cycle":
    case "terminal_prompt":
      return { ...line, indicator: given };
  }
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
  const mark = MARKS.find(p => p.id === id);
  const assets = array(source["assets"]) ? source["assets"].filter(record) : [];
  const moving = assets.find(a => a["role"] === "loading")?.["id"];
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
      // The service sends no surfaces. This entry replaces the mark's own, so an
      // empty loading surface would leave a running turn without any motion. A
      // page of schema 1 draws its own ring.
      ui: { schema_version: source["schema"], assets: source["assets"],
        surfaces: mark === undefined || source["schema"] === 1 ? surfaces
          : { ...surfaces, loading: loading(mark, typeof moving === "string" ? moving : undefined) } },
      logic: { schema_version: 1, state: [], messages: [], reducers: [], effects: [] },
      configuration: { schema_version: 1, presets: presets(id, choice), options: [] },
      authentication: { schema_version: 1, required: false, methods: [] },
      host: { ...(mark === undefined ? { schema_version: 1 } : { schema_version: 2, transcript: mark.transcript }),
        features: [], tool_presentations: [],
        conversation_compaction: { aliases: ["compact"], fallback_command: "compact" } },
    },
  }];
}
