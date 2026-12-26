// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Filter, decodeFilter, type T_Time, decodeTime, type T_Label, decodeLabel, type T_Flag, decodeFlag, type T_StatusFilter, decodeStatusFilter, type T_MaybeTime, decodeMaybeTime, type T_Schema, decodeSchema, type T_Service, decodeService, type T_Summary, decodeSummary, type T_Machines, decodeMachines, type T_Catalog, decodeCatalog, type T_Operations, decodeOperations, type T_Trailing, decodeTrailing, type T_MaybeLabel, decodeMaybeLabel, type T_Platforms, decodePlatforms, array, type T_Id, decodeId, type T_Condition, decodeCondition, type T_Update, decodeUpdate, type T_Convergence, decodeConvergence, type T_Installation, decodeInstallation, type T_Admission, decodeAdmission, type T_MaybeSdk, decodeMaybeSdk, type T_Operation, decodeOperation, type T_Freeze, decodeFreeze, type T_Errors, decodeErrors, type T_Sessions, decodeSessions } from "./contract.part1.generated.ts";


export type T_Filters = { readonly machines: T_Filter; readonly plugins: T_Filter; readonly drift_status: T_Filter; readonly layers: T_Filter };

export function decodeFilters(raw: unknown): T_Filters | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["machines", "plugins", "drift_status", "layers"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "machines")) return refusal;
  const v_machines = decodeFilter(raw["machines"]);
  if (v_machines instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugins")) return refusal;
  const v_plugins = decodeFilter(raw["plugins"]);
  if (v_plugins instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "drift_status")) return refusal;
  const v_drift_status = decodeFilter(raw["drift_status"]);
  if (v_drift_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "layers")) return refusal;
  const v_layers = decodeFilter(raw["layers"]);
  if (v_layers instanceof Refusal) return refusal;
  return { machines: v_machines, plugins: v_plugins, drift_status: v_drift_status, layers: v_layers };
}

export type T_Range = { readonly from_ms: T_Time; readonly to_ms: T_Time; readonly duration_ms: T_Time; readonly bucket_ms: T_Time; readonly source: T_Label; readonly window: T_Label; readonly canonical: T_Label };

export function decodeRange(raw: unknown): T_Range | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["from_ms", "to_ms", "duration_ms", "bucket_ms", "source", "window", "canonical"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "duration_ms")) return refusal;
  const v_duration_ms = decodeTime(raw["duration_ms"]);
  if (v_duration_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "bucket_ms")) return refusal;
  const v_bucket_ms = decodeTime(raw["bucket_ms"]);
  if (v_bucket_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "window")) return refusal;
  const v_window = decodeLabel(raw["window"]);
  if (v_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "canonical")) return refusal;
  const v_canonical = decodeLabel(raw["canonical"]);
  if (v_canonical instanceof Refusal) return refusal;
  return { from_ms: v_from_ms, to_ms: v_to_ms, duration_ms: v_duration_ms, bucket_ms: v_bucket_ms, source: v_source, window: v_window, canonical: v_canonical };
}

export type T_MaybeRange = T_Range | null;

export function decodeMaybeRange(raw: unknown): T_MaybeRange | Refusal {
  return raw === null ? null : decodeRange(raw);
}

export type T_Window = { readonly from_ms: T_Time; readonly to_ms: T_Time; readonly source: T_Label; readonly range: T_MaybeRange };

export function decodeWindow(raw: unknown): T_Window | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["from_ms", "to_ms", "source", "range"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "from_ms")) return refusal;
  const v_from_ms = decodeTime(raw["from_ms"]);
  if (v_from_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_ms")) return refusal;
  const v_to_ms = decodeTime(raw["to_ms"]);
  if (v_to_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "range")) return refusal;
  const v_range = decodeMaybeRange(raw["range"]);
  if (v_range instanceof Refusal) return refusal;
  return { from_ms: v_from_ms, to_ms: v_to_ms, source: v_source, range: v_range };
}

export type T_MaybeWindow = T_Window | null;

export function decodeMaybeWindow(raw: unknown): T_MaybeWindow | Refusal {
  return raw === null ? null : decodeWindow(raw);
}

export type T_Query = { readonly compact: T_Flag; readonly status: T_StatusFilter; readonly filters: T_Filters; readonly include_operations: T_Flag; readonly operations_window: T_MaybeWindow; readonly operations_limit: T_MaybeTime };

export function decodeQuery(raw: unknown): T_Query | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["compact", "status", "filters", "include_operations", "operations_window", "operations_limit"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "compact")) return refusal;
  const v_compact = decodeFlag(raw["compact"]);
  if (v_compact instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeStatusFilter(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "filters")) return refusal;
  const v_filters = decodeFilters(raw["filters"]);
  if (v_filters instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "include_operations")) return refusal;
  const v_include_operations = decodeFlag(raw["include_operations"]);
  if (v_include_operations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operations_window")) return refusal;
  const v_operations_window = decodeMaybeWindow(raw["operations_window"]);
  if (v_operations_window instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operations_limit")) return refusal;
  const v_operations_limit = decodeMaybeTime(raw["operations_limit"]);
  if (v_operations_limit instanceof Refusal) return refusal;
  return { compact: v_compact, status: v_status, filters: v_filters, include_operations: v_include_operations, operations_window: v_operations_window, operations_limit: v_operations_limit };
}

export type T_Omitted = { readonly plugins: T_Time; readonly components: T_Time; readonly operations: T_Time; readonly trailing_sessions: T_Time; readonly machines: T_Time; readonly catalog_plugins: T_Time };

export function decodeOmitted(raw: unknown): T_Omitted | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugins", "components", "operations", "trailing_sessions", "machines", "catalog_plugins"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "plugins")) return refusal;
  const v_plugins = decodeTime(raw["plugins"]);
  if (v_plugins instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "components")) return refusal;
  const v_components = decodeTime(raw["components"]);
  if (v_components instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operations")) return refusal;
  const v_operations = decodeTime(raw["operations"]);
  if (v_operations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "trailing_sessions")) return refusal;
  const v_trailing_sessions = decodeTime(raw["trailing_sessions"]);
  if (v_trailing_sessions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machines")) return refusal;
  const v_machines = decodeTime(raw["machines"]);
  if (v_machines instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "catalog_plugins")) return refusal;
  const v_catalog_plugins = decodeTime(raw["catalog_plugins"]);
  if (v_catalog_plugins instanceof Refusal) return refusal;
  return { plugins: v_plugins, components: v_components, operations: v_operations, trailing_sessions: v_trailing_sessions, machines: v_machines, catalog_plugins: v_catalog_plugins };
}

export type T_Answer = { readonly schema: T_Schema; readonly generated_at_ms: T_Time; readonly service: T_Service; readonly summary: T_Summary; readonly machines: T_Machines; readonly catalog_plugins?: T_Catalog; readonly operations?: T_Operations; readonly unresolved_operations: T_Operations; readonly trailing_sessions: T_Trailing; readonly resolved_query: T_Query; readonly operations_next_cursor: T_MaybeLabel; readonly next_hint?: T_Label; readonly truncated: T_Flag; readonly omitted: T_Omitted };

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["schema", "generated_at_ms", "service", "summary", "machines", "catalog_plugins", "operations", "unresolved_operations", "trailing_sessions", "resolved_query", "operations_next_cursor", "next_hint", "truncated", "omitted"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "schema")) return refusal;
  const v_schema = decodeSchema(raw["schema"]);
  if (v_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "generated_at_ms")) return refusal;
  const v_generated_at_ms = decodeTime(raw["generated_at_ms"]);
  if (v_generated_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "service")) return refusal;
  const v_service = decodeService(raw["service"]);
  if (v_service instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeSummary(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machines")) return refusal;
  const v_machines = decodeMachines(raw["machines"]);
  if (v_machines instanceof Refusal) return refusal;
  const v_catalog_plugins = Object.hasOwn(raw, "catalog_plugins") ? decodeCatalog(raw["catalog_plugins"]) : undefined;
  if (v_catalog_plugins instanceof Refusal) return refusal;
  const v_operations = Object.hasOwn(raw, "operations") ? decodeOperations(raw["operations"]) : undefined;
  if (v_operations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unresolved_operations")) return refusal;
  const v_unresolved_operations = decodeOperations(raw["unresolved_operations"]);
  if (v_unresolved_operations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "trailing_sessions")) return refusal;
  const v_trailing_sessions = decodeTrailing(raw["trailing_sessions"]);
  if (v_trailing_sessions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "resolved_query")) return refusal;
  const v_resolved_query = decodeQuery(raw["resolved_query"]);
  if (v_resolved_query instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operations_next_cursor")) return refusal;
  const v_operations_next_cursor = decodeMaybeLabel(raw["operations_next_cursor"]);
  if (v_operations_next_cursor instanceof Refusal) return refusal;
  const v_next_hint = Object.hasOwn(raw, "next_hint") ? decodeLabel(raw["next_hint"]) : undefined;
  if (v_next_hint instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "truncated")) return refusal;
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "omitted")) return refusal;
  const v_omitted = decodeOmitted(raw["omitted"]);
  if (v_omitted instanceof Refusal) return refusal;
  return { schema: v_schema, generated_at_ms: v_generated_at_ms, service: v_service, summary: v_summary, machines: v_machines, ...(v_catalog_plugins === undefined ? {} : { catalog_plugins: v_catalog_plugins }), ...(v_operations === undefined ? {} : { operations: v_operations }), unresolved_operations: v_unresolved_operations, trailing_sessions: v_trailing_sessions, resolved_query: v_resolved_query, operations_next_cursor: v_operations_next_cursor, ...(v_next_hint === undefined ? {} : { next_hint: v_next_hint }), truncated: v_truncated, omitted: v_omitted };
}

export type T_Release = { readonly plugin_id: T_Label; readonly plugin_kind: T_Label; readonly plugin_version: T_Label; readonly publisher: T_Label; readonly ready: T_Flag; readonly artifact_digest: T_MaybeLabel; readonly min_plugin_sdk: T_MaybeLabel; readonly supported_platforms: T_Platforms };

export function decodeRelease(raw: unknown): T_Release | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugin_id", "plugin_kind", "plugin_version", "publisher", "ready", "artifact_digest", "min_plugin_sdk", "supported_platforms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "plugin_id")) return refusal;
  const v_plugin_id = decodeLabel(raw["plugin_id"]);
  if (v_plugin_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugin_kind")) return refusal;
  const v_plugin_kind = decodeLabel(raw["plugin_kind"]);
  if (v_plugin_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugin_version")) return refusal;
  const v_plugin_version = decodeLabel(raw["plugin_version"]);
  if (v_plugin_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "publisher")) return refusal;
  const v_publisher = decodeLabel(raw["publisher"]);
  if (v_publisher instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ready")) return refusal;
  const v_ready = decodeFlag(raw["ready"]);
  if (v_ready instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "artifact_digest")) return refusal;
  const v_artifact_digest = decodeMaybeLabel(raw["artifact_digest"]);
  if (v_artifact_digest instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "min_plugin_sdk")) return refusal;
  const v_min_plugin_sdk = decodeMaybeLabel(raw["min_plugin_sdk"]);
  if (v_min_plugin_sdk instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "supported_platforms")) return refusal;
  const v_supported_platforms = decodePlatforms(raw["supported_platforms"]);
  if (v_supported_platforms instanceof Refusal) return refusal;
  return { plugin_id: v_plugin_id, plugin_kind: v_plugin_kind, plugin_version: v_plugin_version, publisher: v_publisher, ready: v_ready, artifact_digest: v_artifact_digest, min_plugin_sdk: v_min_plugin_sdk, supported_platforms: v_supported_platforms };
}

export type T_Releases = readonly T_Release[];

export function decodeReleases(raw: unknown): T_Releases | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Release>();
  for (const item of raw) {
    const value = decodeRelease(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Manifest = { readonly id: T_Label; readonly version: T_Label; readonly publisher: T_Label };

export function decodeManifest(raw: unknown): T_Manifest | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "version", "publisher"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "version")) return refusal;
  const v_version = decodeLabel(raw["version"]);
  if (v_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "publisher")) return refusal;
  const v_publisher = decodeLabel(raw["publisher"]);
  if (v_publisher instanceof Refusal) return refusal;
  return { id: v_id, version: v_version, publisher: v_publisher };
}

export type T_Manifests = readonly T_Manifest[];

export function decodeManifests(raw: unknown): T_Manifests | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Manifest>();
  for (const item of raw) {
    const value = decodeManifest(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Desired = { readonly id: T_Id; readonly version: T_Label };

export function decodeDesired(raw: unknown): T_Desired | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "version"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "version")) return refusal;
  const v_version = decodeLabel(raw["version"]);
  if (v_version instanceof Refusal) return refusal;
  return { id: v_id, version: v_version };
}

export type T_Targets = readonly T_Desired[];

export function decodeTargets(raw: unknown): T_Targets | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Desired>();
  for (const item of raw) {
    const value = decodeDesired(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_ComponentFact = { readonly id: T_Id; readonly state: T_Condition; readonly version: T_Label; readonly generation: T_Label; readonly digest: T_Label; readonly rollback_generation?: T_Label; readonly active_leases: T_Time; readonly update?: T_Update; readonly superseded: T_Flag };

export function decodeComponentFact(raw: unknown): T_ComponentFact | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "state", "version", "generation", "digest", "rollback_generation", "active_leases", "update", "superseded"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeCondition(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "version")) return refusal;
  const v_version = decodeLabel(raw["version"]);
  if (v_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "generation")) return refusal;
  const v_generation = decodeLabel(raw["generation"]);
  if (v_generation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "digest")) return refusal;
  const v_digest = decodeLabel(raw["digest"]);
  if (v_digest instanceof Refusal) return refusal;
  const v_rollback_generation = Object.hasOwn(raw, "rollback_generation") ? decodeLabel(raw["rollback_generation"]) : undefined;
  if (v_rollback_generation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "active_leases")) return refusal;
  const v_active_leases = decodeTime(raw["active_leases"]);
  if (v_active_leases instanceof Refusal) return refusal;
  const v_update = Object.hasOwn(raw, "update") ? decodeUpdate(raw["update"]) : undefined;
  if (v_update instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "superseded")) return refusal;
  const v_superseded = decodeFlag(raw["superseded"]);
  if (v_superseded instanceof Refusal) return refusal;
  return { id: v_id, state: v_state, version: v_version, generation: v_generation, digest: v_digest, ...(v_rollback_generation === undefined ? {} : { rollback_generation: v_rollback_generation }), active_leases: v_active_leases, ...(v_update === undefined ? {} : { update: v_update }), superseded: v_superseded };
}

export type T_Components = readonly T_ComponentFact[];

export function decodeComponents(raw: unknown): T_Components | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_ComponentFact>();
  for (const item of raw) {
    const value = decodeComponentFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Convergences = readonly T_Convergence[];

export function decodeConvergences(raw: unknown): T_Convergences | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Convergence>();
  for (const item of raw) {
    const value = decodeConvergence(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Ids = readonly T_Id[];

export function decodeIds(raw: unknown): T_Ids | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Inventory = { readonly plugin_id: T_Label; readonly plugin_kind: T_Label; readonly state: T_Installation; readonly plugin_version: T_Label; readonly generation_digest: T_Label; readonly rollback_generation_digest?: T_Label; readonly active_session_leases: T_Time };

export function decodeInventory(raw: unknown): T_Inventory | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugin_id", "plugin_kind", "state", "plugin_version", "generation_digest", "rollback_generation_digest", "active_session_leases"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "plugin_id")) return refusal;
  const v_plugin_id = decodeLabel(raw["plugin_id"]);
  if (v_plugin_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugin_kind")) return refusal;
  const v_plugin_kind = decodeLabel(raw["plugin_kind"]);
  if (v_plugin_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeInstallation(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugin_version")) return refusal;
  const v_plugin_version = decodeLabel(raw["plugin_version"]);
  if (v_plugin_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "generation_digest")) return refusal;
  const v_generation_digest = decodeLabel(raw["generation_digest"]);
  if (v_generation_digest instanceof Refusal) return refusal;
  const v_rollback_generation_digest = Object.hasOwn(raw, "rollback_generation_digest") ? decodeLabel(raw["rollback_generation_digest"]) : undefined;
  if (v_rollback_generation_digest instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "active_session_leases")) return refusal;
  const v_active_session_leases = decodeTime(raw["active_session_leases"]);
  if (v_active_session_leases instanceof Refusal) return refusal;
  return { plugin_id: v_plugin_id, plugin_kind: v_plugin_kind, state: v_state, plugin_version: v_plugin_version, generation_digest: v_generation_digest, ...(v_rollback_generation_digest === undefined ? {} : { rollback_generation_digest: v_rollback_generation_digest }), active_session_leases: v_active_session_leases };
}

export type T_Installed = readonly T_Inventory[];

export function decodeInstalled(raw: unknown): T_Installed | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Inventory>();
  for (const item of raw) {
    const value = decodeInventory(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Plan = "none" | "install" | "upgrade" | "remove" | "ahead" | "leases" | "kept" | "no_platform";

export function decodePlan(raw: unknown): T_Plan | Refusal {
  return raw === "none" || raw === "install" || raw === "upgrade" || raw === "remove" || raw === "ahead" || raw === "leases" || raw === "kept" || raw === "no_platform" ? raw : refusal;
}

export type T_Observation = { readonly plugin_id: T_Label; readonly plan: T_Plan; readonly admission?: T_Admission };

export function decodeObservation(raw: unknown): T_Observation | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugin_id", "plan", "admission"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "plugin_id")) return refusal;
  const v_plugin_id = decodeLabel(raw["plugin_id"]);
  if (v_plugin_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plan")) return refusal;
  const v_plan = decodePlan(raw["plan"]);
  if (v_plan instanceof Refusal) return refusal;
  const v_admission = Object.hasOwn(raw, "admission") ? decodeAdmission(raw["admission"]) : undefined;
  if (v_admission instanceof Refusal) return refusal;
  return { plugin_id: v_plugin_id, plan: v_plan, ...(v_admission === undefined ? {} : { admission: v_admission }) };
}

export type T_Observations = readonly T_Observation[];

export function decodeObservations(raw: unknown): T_Observations | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Observation>();
  for (const item of raw) {
    const value = decodeObservation(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_MachineFact = { readonly id: T_Label; readonly display_name: T_Label; readonly platform: T_Label; readonly architecture: T_Label; readonly local: T_Flag; readonly status: T_Label; readonly connected: T_Flag; readonly plugin_lifecycle: T_Label; readonly plugin_sdk: T_MaybeSdk; readonly active_sessions: T_Time; readonly components: T_Components; readonly convergence: T_Convergences; readonly pending_updates: T_Ids; readonly plugins: T_Installed; readonly declared: T_Filter; readonly observations: T_Observations };

export function decodeMachineFact(raw: unknown): T_MachineFact | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "display_name", "platform", "architecture", "local", "status", "connected", "plugin_lifecycle", "plugin_sdk", "active_sessions", "components", "convergence", "pending_updates", "plugins", "declared", "observations"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "display_name")) return refusal;
  const v_display_name = decodeLabel(raw["display_name"]);
  if (v_display_name instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "platform")) return refusal;
  const v_platform = decodeLabel(raw["platform"]);
  if (v_platform instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "architecture")) return refusal;
  const v_architecture = decodeLabel(raw["architecture"]);
  if (v_architecture instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "local")) return refusal;
  const v_local = decodeFlag(raw["local"]);
  if (v_local instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeLabel(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "connected")) return refusal;
  const v_connected = decodeFlag(raw["connected"]);
  if (v_connected instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugin_lifecycle")) return refusal;
  const v_plugin_lifecycle = decodeLabel(raw["plugin_lifecycle"]);
  if (v_plugin_lifecycle instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugin_sdk")) return refusal;
  const v_plugin_sdk = decodeMaybeSdk(raw["plugin_sdk"]);
  if (v_plugin_sdk instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "active_sessions")) return refusal;
  const v_active_sessions = decodeTime(raw["active_sessions"]);
  if (v_active_sessions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "components")) return refusal;
  const v_components = decodeComponents(raw["components"]);
  if (v_components instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "convergence")) return refusal;
  const v_convergence = decodeConvergences(raw["convergence"]);
  if (v_convergence instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "pending_updates")) return refusal;
  const v_pending_updates = decodeIds(raw["pending_updates"]);
  if (v_pending_updates instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugins")) return refusal;
  const v_plugins = decodeInstalled(raw["plugins"]);
  if (v_plugins instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "declared")) return refusal;
  const v_declared = decodeFilter(raw["declared"]);
  if (v_declared instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "observations")) return refusal;
  const v_observations = decodeObservations(raw["observations"]);
  if (v_observations instanceof Refusal) return refusal;
  return { id: v_id, display_name: v_display_name, platform: v_platform, architecture: v_architecture, local: v_local, status: v_status, connected: v_connected, plugin_lifecycle: v_plugin_lifecycle, plugin_sdk: v_plugin_sdk, active_sessions: v_active_sessions, components: v_components, convergence: v_convergence, pending_updates: v_pending_updates, plugins: v_plugins, declared: v_declared, observations: v_observations };
}

export type T_Fleet = readonly T_MachineFact[];

export function decodeFleet(raw: unknown): T_Fleet | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_MachineFact>();
  for (const item of raw) {
    const value = decodeMachineFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Lifecycle = "installing" | "uninstalling" | "needs_reconcile";

export function decodeLifecycle(raw: unknown): T_Lifecycle | Refusal {
  return raw === "installing" || raw === "uninstalling" || raw === "needs_reconcile" ? raw : refusal;
}

export type T_Fence = { readonly machine_id: T_Label; readonly plugin_id: T_Label; readonly state: T_Lifecycle };

export function decodeFence(raw: unknown): T_Fence | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["machine_id", "plugin_id", "state"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "machine_id")) return refusal;
  const v_machine_id = decodeLabel(raw["machine_id"]);
  if (v_machine_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugin_id")) return refusal;
  const v_plugin_id = decodeLabel(raw["plugin_id"]);
  if (v_plugin_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeLifecycle(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  return { machine_id: v_machine_id, plugin_id: v_plugin_id, state: v_state };
}

export type T_Fences = readonly T_Fence[];

export function decodeFences(raw: unknown): T_Fences | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Fence>();
  for (const item of raw) {
    const value = decodeFence(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_HistoryRow = { readonly row: T_Operation; readonly cursor: T_Label };

export function decodeHistoryRow(raw: unknown): T_HistoryRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["row", "cursor"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "row")) return refusal;
  const v_row = decodeOperation(raw["row"]);
  if (v_row instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "cursor")) return refusal;
  const v_cursor = decodeLabel(raw["cursor"]);
  if (v_cursor instanceof Refusal) return refusal;
  return { row: v_row, cursor: v_cursor };
}

export type T_History = readonly T_HistoryRow[];

export function decodeHistory(raw: unknown): T_History | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_HistoryRow>();
  for (const item of raw) {
    const value = decodeHistoryRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Fact = { readonly generated_at_ms: T_Time; readonly query: T_Query; readonly component_release: T_Label; readonly controller_version: T_Label; readonly convergence_freeze: T_Freeze; readonly desired_manifest_errors: T_Errors; readonly catalog: T_Releases; readonly enabled: T_Manifests; readonly desired: T_Targets; readonly loaded_at_ms: T_Time; readonly machines: T_Fleet; readonly fences: T_Fences; readonly history: T_History; readonly unresolved: T_Operations; readonly unresolved_total: T_Time; readonly trailing: T_Sessions };

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["generated_at_ms", "query", "component_release", "controller_version", "convergence_freeze", "desired_manifest_errors", "catalog", "enabled", "desired", "loaded_at_ms", "machines", "fences", "history", "unresolved", "unresolved_total", "trailing"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "generated_at_ms")) return refusal;
  const v_generated_at_ms = decodeTime(raw["generated_at_ms"]);
  if (v_generated_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "query")) return refusal;
  const v_query = decodeQuery(raw["query"]);
  if (v_query instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "component_release")) return refusal;
  const v_component_release = decodeLabel(raw["component_release"]);
  if (v_component_release instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "controller_version")) return refusal;
  const v_controller_version = decodeLabel(raw["controller_version"]);
  if (v_controller_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "convergence_freeze")) return refusal;
  const v_convergence_freeze = decodeFreeze(raw["convergence_freeze"]);
  if (v_convergence_freeze instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "desired_manifest_errors")) return refusal;
  const v_desired_manifest_errors = decodeErrors(raw["desired_manifest_errors"]);
  if (v_desired_manifest_errors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "catalog")) return refusal;
  const v_catalog = decodeReleases(raw["catalog"]);
  if (v_catalog instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "enabled")) return refusal;
  const v_enabled = decodeManifests(raw["enabled"]);
  if (v_enabled instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "desired")) return refusal;
  const v_desired = decodeTargets(raw["desired"]);
  if (v_desired instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "loaded_at_ms")) return refusal;
  const v_loaded_at_ms = decodeTime(raw["loaded_at_ms"]);
  if (v_loaded_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machines")) return refusal;
  const v_machines = decodeFleet(raw["machines"]);
  if (v_machines instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fences")) return refusal;
  const v_fences = decodeFences(raw["fences"]);
  if (v_fences instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "history")) return refusal;
  const v_history = decodeHistory(raw["history"]);
  if (v_history instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unresolved")) return refusal;
  const v_unresolved = decodeOperations(raw["unresolved"]);
  if (v_unresolved instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unresolved_total")) return refusal;
  const v_unresolved_total = decodeTime(raw["unresolved_total"]);
  if (v_unresolved_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "trailing")) return refusal;
  const v_trailing = decodeSessions(raw["trailing"]);
  if (v_trailing instanceof Refusal) return refusal;
  return { generated_at_ms: v_generated_at_ms, query: v_query, component_release: v_component_release, controller_version: v_controller_version, convergence_freeze: v_convergence_freeze, desired_manifest_errors: v_desired_manifest_errors, catalog: v_catalog, enabled: v_enabled, desired: v_desired, loaded_at_ms: v_loaded_at_ms, machines: v_machines, fences: v_fences, history: v_history, unresolved: v_unresolved, unresolved_total: v_unresolved_total, trailing: v_trailing };
}

export type T_Facts = readonly T_Fact[];

export function decodeFacts(raw: unknown): T_Facts | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Fact>();
  for (const item of raw) {
    const value = decodeFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Command = { readonly nowMs: T_Time; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeTime(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeFacts(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  return { nowMs: v_nowMs, facts: v_facts };
}

export type T_Contract = { readonly command: T_Command };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  return { command: v_command };
}
