// Public projection only. A Machine name or executor never belongs here.
export interface BackendMethod {
  id: string;
  kind: "subscription" | "api_key";
  credential_schema: string;
  custody: "portable" | "machine_native";
  requires_host_placement_pin: boolean;
  service_admission_required: boolean;
  network_constraints: string[];
  identity_extractor: string;
}

export interface ProviderBackend {
  id: string;
  vendor: string;
  available: boolean;
  methods: BackendMethod[];
}

const record = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const token = (s: unknown): s is string =>
  typeof s === "string" && /^[a-z0-9][a-z0-9_-]{0,127}$/.test(s);

function validateMethod(method: unknown, backend: string, ids: Set<string>) {
  if (
    !record(method) ||
    Object.keys(method).length !== 8 ||
    !token(method.id) ||
    ids.has(method.id) ||
    !token(method.credential_schema) ||
    !token(method.identity_extractor) ||
    (method.kind !== "subscription" && method.kind !== "api_key") ||
    (method.custody !== "portable" && method.custody !== "machine_native") ||
    typeof method.requires_host_placement_pin !== "boolean" ||
    typeof method.service_admission_required !== "boolean" ||
    !Array.isArray(method.network_constraints) ||
    !method.network_constraints.every(token) ||
    (backend === "claude-code.anthropic" &&
      method.kind === "subscription" &&
      (!method.requires_host_placement_pin || method.custody !== "machine_native"))
  )
    throw new Error("Invalid Backend method");
  ids.add(method.id);
}

export function validateBackends(
  manifest: Record<string, unknown>,
  current: boolean,
  compare: (a: string, b: string) => number,
) {
  if (!("backends" in manifest)) return;
  const c = manifest.compatibility;
  if (
    !record(manifest.authentication) ||
    manifest.authentication.schema_version !== 2 ||
    typeof manifest.sdk_version !== "string" ||
    !manifest.sdk_version.startsWith("3.") ||
    compare(manifest.sdk_version, "3.11.0") < 0 ||
    (current && compare(manifest.sdk_version, "3.11.0") > 0) ||
    !record(c) ||
    typeof c.min_controller_contract !== "number" ||
    c.min_controller_contract > 3 ||
    typeof c.max_controller_contract !== "number" ||
    c.max_controller_contract < 3 ||
    typeof c.min_machine_contract !== "number" ||
    c.min_machine_contract > 4 ||
    typeof c.max_machine_contract !== "number" ||
    c.max_machine_contract < 4 ||
    !Array.isArray(manifest.backends) ||
    !manifest.backends.length
  )
    throw new Error("Invalid Backend contract");
  const ids = new Set<string>();
  for (const b of manifest.backends) {
    if (
      !record(b) ||
      Object.keys(b).length !== 4 ||
      typeof b.id !== "string" ||
      ids.has(b.id) ||
      !/^[a-z0-9]+(?:-[a-z0-9]+)*\.[a-z0-9]+(?:-[a-z0-9]+)*$/.test(b.id) ||
      b.id.split(".")[0] !== manifest.id ||
      b.id.split(".").some((s) => s.length > 128) ||
      !token(b.vendor) ||
      typeof b.available !== "boolean" ||
      !Array.isArray(b.methods) ||
      !b.methods.length
    )
      throw new Error("Invalid Provider Backend");
    ids.add(b.id);
    const methods = new Set<string>();
    for (const method of b.methods) validateMethod(method, b.id, methods);
  }
}

export function packageSchema(entry: {
  provider_package_schema?: number;
  manifest: { authentication: { schema_version: number }; backends?: unknown };
}) {
  const schema = "provider_package_schema" in entry ? entry.provider_package_schema : 2;
  const extended = "backends" in entry.manifest;
  if (
    schema !== (extended ? 3 : 2) ||
    entry.manifest.authentication.schema_version !== (extended ? 2 : 1)
  )
    throw new Error("Invalid Provider package schema");
  return schema;
}
