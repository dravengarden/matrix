// The provider catalog the original service publishes, built from the plugins
// themselves. Never take it from the adapter: a missing mark must differ.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

const surface = { component: "stack", direction: "column", gap: "sm", children: [] };

function entry(id) {
  const text = readFileSync("plugins/" + id + "/provider.json", "utf8");
  const plugin = JSON.parse(text);
  const { mark_path, mark_view_box, mark_fill, mark_gradient, ...display } = plugin.display;
  const digest = "sha256:" + createHash("sha256").update(text).digest("hex");
  const { kind, interval_ms } = plugin.activity.indicator;
  const pulse = { mark_pulse: "asset_pulse", mark_levitate: "asset_levitate" }[kind];
  return {
    provider_id: id,
    provider_version: plugin.version,
    publisher: plugin.publisher,
    package_digest: digest,
    artifact_digest: digest,
    contract_fingerprint: digest,
    authentication_scope: id,
    release_state: "ready",
    supported_platforms: [],
    manifest: {
      id,
      version: plugin.version,
      publisher: plugin.publisher,
      sdk_version: plugin.sdk_version,
      display: {
        name: display.name,
        vendor: display.vendor,
        summary: display.summary,
        accent: display.accent,
        secondary_accent: display.secondary_accent,
        logo_asset: "logo",
        icon_asset: "icon",
      },
      compatibility: {
        ...plugin.compatibility,
        ui_component_fingerprint: digest,
        auth_contract_fingerprint: digest,
      },
      ui: {
        schema_version: 2,
        assets: ["logo", "icon", "loading"].map((role) => ({
          id: role,
          role,
          media_type: "image/svg+xml",
          digest,
          accessible_label: display.name,
          content: {
            kind: "vector_path",
            view_box: mark_view_box,
            path: mark_path,
            ...(mark_fill && { fill: mark_fill }),
            ...(mark_gradient && { gradient: mark_gradient }),
          },
        })),
        surfaces: {
          ...Object.fromEntries(
            ["card", "setup", "settings", "information", "empty", "error", "session"].map(
              (slot) => [slot, surface],
            ),
          ),
          loading: {
            component: "activity",
            indicator: pulse
              ? { kind: pulse, asset: "loading", interval_ms }
              : plugin.activity.indicator,
            label: plugin.activity.label,
            accessible_label: plugin.activity.accessible_label,
          },
        },
      },
      logic: { schema_version: 1, state: [], messages: [], reducers: [], effects: [] },
      configuration: { schema_version: 1, presets: [], options: [] },
      authentication: { schema_version: 1, required: false, methods: [] },
      host: {
        schema_version: 2,
        features: [],
        tool_presentations: [],
        transcript: plugin.host.transcript,
      },
    },
  };
}

export const catalog = (...ids) => ids.map(entry);

/** The release a session is pinned to, which the original keeps in its catalog. */
export function pinned(id, { current, source }) {
  const row = entry(id);
  row.manifest.version = row.provider_version = current;
  row.package_digest = row.artifact_digest = source;
  return row;
}
