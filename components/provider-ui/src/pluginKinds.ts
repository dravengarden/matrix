import type { PluginCompatibilityRequirements, PluginContractInventory } from "./index.ts";

/** Closed Plugin vocabulary shared by inventory and compatibility readers. */
export const MACHINE_PLUGIN_KINDS = [
  "agent_provider",
  "code_intelligence",
  "telemetry_backend",
  "workspace_extension",
  "review_extension",
  "memory_backend",
  "call_profile",
  "mcp_server",
  "machine_browser",
] as const;
export const PLUGIN_KINDS = [
  ...MACHINE_PLUGIN_KINDS,
  "authentication_provider",
  "eval_metric_pack",
  "document_translator",
] as const;
export type MachinePluginKind = (typeof MACHINE_PLUGIN_KINDS)[number];
export type PluginKind = (typeof PLUGIN_KINDS)[number];
export const machinePluginKinds = new Set<string>(MACHINE_PLUGIN_KINDS);
export const pluginKinds = new Set<string>(PLUGIN_KINDS);

type CompareVersions = (left: string, right: string) => number;
export const REVIEW_EXTENSION_SDK_VERSION = "1.26.0";

function exactSdkVersion(value: unknown): value is string {
  return (
    typeof value === "string" && /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.test(value)
  );
}

/** Match the Rust SDK's exact schema reservations for data-only packages.
 * Schema 8 is the rollback boundary: it MUST NOT be used to relabel a
 * historical workspace payload, and old envelopes must never carry schema 3.
 * Unknown future envelopes are otherwise left for compatibility negotiation. */
export function reviewReleaseSchemaMatches(
  requirements: Record<string, unknown>,
  compareVersions: CompareVersions,
): boolean {
  const {
    plugin_kind: kind,
    payload_schema: payload,
    release_schema: release,
    plugin_sdk_version: sdk,
    host_bundle_schema: host,
  } = requirements;
  if (kind === "eval_metric_pack" || release === 9) {
    return kind === "eval_metric_pack" && release === 9 && payload === 1 && host === undefined;
  }
  if (kind === "document_translator" || release === 10) {
    return kind === "document_translator" && release === 10 && payload === 1 && host === undefined;
  }
  if (kind === "workspace_extension") {
    if (payload === 1 || payload === 2) {
      return release === 3 && host === undefined;
    }
    if (payload === 3 && release !== 8) return false;
    if (release === 3) return false;
  }
  if (
    kind === "review_extension" &&
    (typeof release !== "number" || release < 8 || (payload === 1 && release !== 8))
  ) {
    return false;
  }
  if (release === 8) {
    return (
      ((kind === "workspace_extension" && payload === 3) ||
        (kind === "review_extension" && payload === 1)) &&
      host === undefined &&
      exactSdkVersion(sdk) &&
      compareVersions(sdk, REVIEW_EXTENSION_SDK_VERSION) >= 0
    );
  }
  return true;
}

export function pluginPayloadInterval(
  requirements: PluginCompatibilityRequirements,
  inventory: PluginContractInventory,
  compareVersions: CompareVersions,
): readonly [number, number, string] {
  const sdkAtLeast = (version: string) =>
    compareVersions(inventory.plugin_sdk_version, version) >= 0;
  switch (requirements.plugin_kind) {
    case "agent_provider":
      return [
        inventory.min_agent_provider_schema,
        inventory.max_agent_provider_schema,
        "Agent Provider payload schema",
      ];
    case "authentication_provider":
      return [
        inventory.min_authentication_provider_schema,
        inventory.max_authentication_provider_schema,
        "Authentication Provider payload schema",
      ];
    case "eval_metric_pack":
      return [1, 0, "Controller-only eval metric pack schema"];
    case "document_translator":
      return [1, 0, "Controller-only document translator schema"];
    case "workspace_extension":
      return [
        1,
        sdkAtLeast(REVIEW_EXTENSION_SDK_VERSION)
          ? 3
          : sdkAtLeast("1.10.0")
            ? 2
            : sdkAtLeast("1.9.0")
              ? 1
              : 0,
        "workspace extension schema (Plugin SDK 1.9/1.10/1.26)",
      ];
    case "review_extension":
      return [
        1,
        sdkAtLeast(REVIEW_EXTENSION_SDK_VERSION) ? 1 : 0,
        "review extension payload schema (Plugin SDK 1.26)",
      ];
    case "telemetry_backend":
      return [
        1,
        sdkAtLeast("1.8.0") ? 2 : sdkAtLeast("1.7.0") ? 1 : 0,
        "telemetry payload schema (Plugin SDK 1.7/1.8)",
      ];
    case "mcp_server":
      return [1, sdkAtLeast("1.13.0") ? 1 : 0, "MCP server payload schema (Plugin SDK 1.13)"];
    case "memory_backend":
    case "call_profile":
      return [
        1,
        sdkAtLeast("1.12.0") ? 1 : 0,
        "session extension payload schema (Plugin SDK 1.12)",
      ];
    case "machine_browser":
      return [1, sdkAtLeast("1.14.0") ? 1 : 0, "machine browser payload schema (Plugin SDK 1.14)"];
    case "code_intelligence":
      return [
        inventory.min_code_intelligence_schema,
        inventory.max_code_intelligence_schema,
        "code-intelligence payload schema",
      ];
  }
}

/** Check the package binding before a non-Rust reader handles a pack. The
 * Controller separately validates terms against its fact schemas. */
export function evalMetricPackBinding(input: unknown) {
  const record = (value: unknown): Record<string, unknown> | undefined =>
    typeof value === "object" && value !== null && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : undefined;
  const plugin = record(input);
  const manifest = record(plugin?.manifest);
  const payload = record(plugin?.payload);
  const pack = record(payload?.contract);
  if (
    plugin?.package_schema !== 1 ||
    manifest?.kind !== "eval_metric_pack" ||
    manifest.entrypoint !== "pack.json" ||
    typeof manifest.id !== "string" ||
    !exactSdkVersion(manifest.version) ||
    payload?.kind !== "eval_metric_pack" ||
    Object.keys(payload).some((key) => key !== "kind" && key !== "contract") ||
    pack?.schema !== "matrix.eval_metric_pack/v1" ||
    pack.registry_api !== 1 ||
    !Array.isArray(pack.metrics) ||
    Object.keys(pack).some((key) => !["schema", "registry_api", "metrics"].includes(key))
  ) {
    throw new Error("Invalid eval metric pack binding");
  }
  return {
    plugin_id: manifest.id,
    plugin_version: manifest.version,
    plugin_kind: manifest.kind,
    payload_schema: pack.registry_api,
    release_schema: 9,
  };
}

const DOCUMENT_TRANSLATOR_FIELDS = new Set([
  "schema_version",
  "id",
  "version",
  "display_name",
  "description",
  "protocol",
  "target_languages",
]);

/** The package binding of a document translator. It names a protocol the
 * Controller implements and never an endpoint or a credential. */
export function documentTranslatorBinding(input: unknown) {
  const record = (value: unknown): Record<string, unknown> | undefined =>
    typeof value === "object" && value !== null && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : undefined;
  const plugin = record(input);
  const manifest = record(plugin?.manifest);
  const payload = record(plugin?.payload);
  const contract = record(payload?.contract);
  if (
    plugin?.package_schema !== 1 ||
    manifest?.kind !== "document_translator" ||
    manifest.entrypoint !== "contract.json" ||
    typeof manifest.id !== "string" ||
    !exactSdkVersion(manifest.version) ||
    payload?.kind !== "document_translator" ||
    Object.keys(payload).some((key) => key !== "kind" && key !== "contract") ||
    contract?.schema_version !== 1 ||
    contract.id !== manifest.id ||
    contract.version !== manifest.version ||
    contract.protocol !== "torres_http_v1" ||
    !Array.isArray(contract.target_languages) ||
    contract.target_languages.length === 0 ||
    Object.keys(contract).some((key) => !DOCUMENT_TRANSLATOR_FIELDS.has(key))
  ) {
    throw new Error("Invalid document translator binding");
  }
  return {
    plugin_id: manifest.id,
    plugin_version: manifest.version,
    plugin_kind: manifest.kind,
    payload_schema: contract.schema_version,
    release_schema: 10,
  };
}

/** The data-only package binding that non-Rust build/publication readers need.
 * The Rust Plugin SDK remains the authority for full recognizer validation
 * and signatures; these readers must not silently accept a mismatched kind,
 * payload schema, or legacy release envelope. */
export function reviewPackageBinding(input: unknown, compareVersions: CompareVersions) {
  const record = (value: unknown): Record<string, unknown> | undefined =>
    typeof value === "object" && value !== null && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : undefined;
  const plugin = record(input);
  const manifest = record(plugin?.manifest);
  const payload = record(plugin?.payload);
  const contract = record(payload?.contract);
  const kind = payload?.kind;
  const schema = contract?.schema_version;
  if (
    plugin?.package_schema !== 1 ||
    !manifest ||
    !payload ||
    !contract ||
    (kind !== "workspace_extension" && kind !== "review_extension") ||
    manifest.kind !== kind ||
    Object.keys(payload).some((key) => key !== "kind" && key !== "contract") ||
    typeof contract.id !== "string" ||
    contract.id !== manifest.id ||
    typeof contract.version !== "string" ||
    contract.version !== manifest.version ||
    (kind === "workspace_extension" ? schema !== 1 && schema !== 2 && schema !== 3 : schema !== 1)
  ) {
    throw new Error("Invalid review Plugin payload binding");
  }
  const pins = Array.isArray(manifest.components)
    ? manifest.components.map(record).filter((pin) => pin?.id === "cowboy.plugin-sdk")
    : [];
  const sdk = pins[0]?.version;
  const minimum =
    kind === "review_extension" || schema === 3
      ? REVIEW_EXTENSION_SDK_VERSION
      : schema === 2
        ? "1.10.0"
        : "1.9.0";
  if (pins.length !== 1 || !exactSdkVersion(sdk) || compareVersions(sdk, minimum) < 0) {
    throw new Error("Review Plugin payload requires a compatible Plugin SDK");
  }
  return {
    plugin_id: contract.id,
    plugin_version: contract.version,
    plugin_kind: kind,
    payload_schema: schema,
    plugin_sdk_version: sdk,
    release_schema: kind === "review_extension" || schema === 3 ? 8 : 3,
  };
}
