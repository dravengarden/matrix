// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
}
export const refusal: Refusal = new Refusal();
export function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

export function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

export declare const brand: unique symbol;

export type T_Admission = "ready" | "incompatible" | "no_target";

export function decodeAdmission(raw: unknown): T_Admission | Refusal {
  return raw === "ready" || raw === "incompatible" || raw === "no_target" ? raw : refusal;
}

export type T_Schema = "matrix.upgrade-overview/v1";

export function decodeSchema(raw: unknown): T_Schema | Refusal {
  return raw === "matrix.upgrade-overview/v1" ? raw : refusal;
}

export type T_Time = number & { readonly [brand]: "UpgradeOverview.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Label = string & { readonly [brand]: "UpgradeOverview.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 65536;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_MaybeLabel = T_Label | null;

export function decodeMaybeLabel(raw: unknown): T_MaybeLabel | Refusal {
  return raw === null ? null : decodeLabel(raw);
}

export type T_MaybeTime = T_Time | null;

export function decodeMaybeTime(raw: unknown): T_MaybeTime | Refusal {
  return raw === null ? null : decodeTime(raw);
}

export type T_Freeze = { readonly frozen: T_Flag; readonly reason: T_MaybeLabel; readonly frozen_at_ms: T_MaybeTime };

export function decodeFreeze(raw: unknown): T_Freeze | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["frozen", "reason", "frozen_at_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "frozen")) return refusal;
  const v_frozen = decodeFlag(raw["frozen"]);
  if (v_frozen instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reason")) return refusal;
  const v_reason = decodeMaybeLabel(raw["reason"]);
  if (v_reason instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "frozen_at_ms")) return refusal;
  const v_frozen_at_ms = decodeMaybeTime(raw["frozen_at_ms"]);
  if (v_frozen_at_ms instanceof Refusal) return refusal;
  return { frozen: v_frozen, reason: v_reason, frozen_at_ms: v_frozen_at_ms };
}

export type T_Errors = { readonly components: T_MaybeLabel; readonly plugins: T_MaybeLabel };

export function decodeErrors(raw: unknown): T_Errors | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["components", "plugins"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "components")) return refusal;
  const v_components = decodeMaybeLabel(raw["components"]);
  if (v_components instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugins")) return refusal;
  const v_plugins = decodeMaybeLabel(raw["plugins"]);
  if (v_plugins instanceof Refusal) return refusal;
  return { components: v_components, plugins: v_plugins };
}

export type T_Labels = readonly T_Label[];

export function decodeLabels(raw: unknown): T_Labels | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Coverage = { readonly total: T_Time; readonly ready: T_Time; readonly expected: T_Time; readonly covered: T_Time; readonly missing_plugin_ids: T_Labels };

export function decodeCoverage(raw: unknown): T_Coverage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["total", "ready", "expected", "covered", "missing_plugin_ids"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeTime(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "ready")) return refusal;
  const v_ready = decodeTime(raw["ready"]);
  if (v_ready instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "expected")) return refusal;
  const v_expected = decodeTime(raw["expected"]);
  if (v_expected instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "covered")) return refusal;
  const v_covered = decodeTime(raw["covered"]);
  if (v_covered instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "missing_plugin_ids")) return refusal;
  const v_missing_plugin_ids = decodeLabels(raw["missing_plugin_ids"]);
  if (v_missing_plugin_ids instanceof Refusal) return refusal;
  return { total: v_total, ready: v_ready, expected: v_expected, covered: v_covered, missing_plugin_ids: v_missing_plugin_ids };
}

export type T_Service = { readonly component_release: T_Label; readonly controller_version: T_Label; readonly convergence_freeze: T_Freeze; readonly desired_manifest_errors: T_Errors; readonly catalog_coverage: T_Coverage };

export function decodeService(raw: unknown): T_Service | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["component_release", "controller_version", "convergence_freeze", "desired_manifest_errors", "catalog_coverage"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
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
  if (!Object.hasOwn(raw, "catalog_coverage")) return refusal;
  const v_catalog_coverage = decodeCoverage(raw["catalog_coverage"]);
  if (v_catalog_coverage instanceof Refusal) return refusal;
  return { component_release: v_component_release, controller_version: v_controller_version, convergence_freeze: v_convergence_freeze, desired_manifest_errors: v_desired_manifest_errors, catalog_coverage: v_catalog_coverage };
}

export type T_Summary = { readonly machines_total: T_Time; readonly machines_online: T_Time; readonly operations_attention: T_Time; readonly unresolved_operations: T_Time; readonly trailing_sessions: T_Time; readonly plugins_outdated: T_Time; readonly plugins_missing: T_Time; readonly plugins_extra: T_Time; readonly components_attention: T_Time; readonly blocked: T_Time; readonly draining: T_Time; readonly requires_reconciliation: T_Time };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["machines_total", "machines_online", "operations_attention", "unresolved_operations", "trailing_sessions", "plugins_outdated", "plugins_missing", "plugins_extra", "components_attention", "blocked", "draining", "requires_reconciliation"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "machines_total")) return refusal;
  const v_machines_total = decodeTime(raw["machines_total"]);
  if (v_machines_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machines_online")) return refusal;
  const v_machines_online = decodeTime(raw["machines_online"]);
  if (v_machines_online instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operations_attention")) return refusal;
  const v_operations_attention = decodeTime(raw["operations_attention"]);
  if (v_operations_attention instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "unresolved_operations")) return refusal;
  const v_unresolved_operations = decodeTime(raw["unresolved_operations"]);
  if (v_unresolved_operations instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "trailing_sessions")) return refusal;
  const v_trailing_sessions = decodeTime(raw["trailing_sessions"]);
  if (v_trailing_sessions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugins_outdated")) return refusal;
  const v_plugins_outdated = decodeTime(raw["plugins_outdated"]);
  if (v_plugins_outdated instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugins_missing")) return refusal;
  const v_plugins_missing = decodeTime(raw["plugins_missing"]);
  if (v_plugins_missing instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugins_extra")) return refusal;
  const v_plugins_extra = decodeTime(raw["plugins_extra"]);
  if (v_plugins_extra instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "components_attention")) return refusal;
  const v_components_attention = decodeTime(raw["components_attention"]);
  if (v_components_attention instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "blocked")) return refusal;
  const v_blocked = decodeTime(raw["blocked"]);
  if (v_blocked instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "draining")) return refusal;
  const v_draining = decodeTime(raw["draining"]);
  if (v_draining instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "requires_reconciliation")) return refusal;
  const v_requires_reconciliation = decodeTime(raw["requires_reconciliation"]);
  if (v_requires_reconciliation instanceof Refusal) return refusal;
  return { machines_total: v_machines_total, machines_online: v_machines_online, operations_attention: v_operations_attention, unresolved_operations: v_unresolved_operations, trailing_sessions: v_trailing_sessions, plugins_outdated: v_plugins_outdated, plugins_missing: v_plugins_missing, plugins_extra: v_plugins_extra, components_attention: v_components_attention, blocked: v_blocked, draining: v_draining, requires_reconciliation: v_requires_reconciliation };
}

export type T_Pair = readonly T_Time[];

export function decodePair(raw: unknown): T_Pair | Refusal {
  if (!array(raw) || raw.length > 2) return refusal;
  const values = new Array<T_Time>();
  for (const item of raw) {
    const value = decodeTime(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Sdk = { readonly plugin_sdk_version: T_Label; readonly manifest_schema: T_Pair; readonly package_schema: T_Pair; readonly release_schema: T_Pair };

export function decodeSdk(raw: unknown): T_Sdk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugin_sdk_version", "manifest_schema", "package_schema", "release_schema"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "plugin_sdk_version")) return refusal;
  const v_plugin_sdk_version = decodeLabel(raw["plugin_sdk_version"]);
  if (v_plugin_sdk_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "manifest_schema")) return refusal;
  const v_manifest_schema = decodePair(raw["manifest_schema"]);
  if (v_manifest_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "package_schema")) return refusal;
  const v_package_schema = decodePair(raw["package_schema"]);
  if (v_package_schema instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "release_schema")) return refusal;
  const v_release_schema = decodePair(raw["release_schema"]);
  if (v_release_schema instanceof Refusal) return refusal;
  return { plugin_sdk_version: v_plugin_sdk_version, manifest_schema: v_manifest_schema, package_schema: v_package_schema, release_schema: v_release_schema };
}

export type T_MaybeSdk = T_Sdk | null;

export function decodeMaybeSdk(raw: unknown): T_MaybeSdk | Refusal {
  return raw === null ? null : decodeSdk(raw);
}

export type T_Id = { readonly kind: T_Label; readonly slot?: T_Label };

export function decodeId(raw: unknown): T_Id | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "slot"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeLabel(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  const v_slot = Object.hasOwn(raw, "slot") ? decodeLabel(raw["slot"]) : undefined;
  if (v_slot instanceof Refusal) return refusal;
  return { kind: v_kind, ...(v_slot === undefined ? {} : { slot: v_slot }) };
}

export type T_Condition = "missing" | "downloading" | "staged" | "active" | "draining" | "rolling_back" | "failed";

export function decodeCondition(raw: unknown): T_Condition | Refusal {
  return raw === "missing" || raw === "downloading" || raw === "staged" || raw === "active" || raw === "draining" || raw === "rolling_back" || raw === "failed" ? raw : refusal;
}

export type T_Update = { readonly latest_version: T_Label; readonly available: T_Flag; readonly source: T_Label; readonly checked_at_ms: T_Time; readonly installable: T_Flag };

export function decodeUpdate(raw: unknown): T_Update | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["latest_version", "available", "source", "checked_at_ms", "installable"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "latest_version")) return refusal;
  const v_latest_version = decodeLabel(raw["latest_version"]);
  if (v_latest_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "available")) return refusal;
  const v_available = decodeFlag(raw["available"]);
  if (v_available instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "source")) return refusal;
  const v_source = decodeLabel(raw["source"]);
  if (v_source instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "checked_at_ms")) return refusal;
  const v_checked_at_ms = decodeTime(raw["checked_at_ms"]);
  if (v_checked_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "installable")) return refusal;
  const v_installable = decodeFlag(raw["installable"]);
  if (v_installable instanceof Refusal) return refusal;
  return { latest_version: v_latest_version, available: v_available, source: v_source, checked_at_ms: v_checked_at_ms, installable: v_installable };
}

export type T_Progress = "pending" | "draining" | "retrying" | "verifying" | "blocked" | "frozen";

export function decodeProgress(raw: unknown): T_Progress | Refusal {
  return raw === "pending" || raw === "draining" || raw === "retrying" || raw === "verifying" || raw === "blocked" || raw === "frozen" ? raw : refusal;
}

export type T_Convergence = { readonly id: T_Id; readonly state: T_Progress; readonly attempts: T_Time; readonly next_attempt_at_ms?: T_Time; readonly detail?: T_Label };

export function decodeConvergence(raw: unknown): T_Convergence | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "state", "attempts", "next_attempt_at_ms", "detail"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeProgress(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attempts")) return refusal;
  const v_attempts = decodeTime(raw["attempts"]);
  if (v_attempts instanceof Refusal) return refusal;
  const v_next_attempt_at_ms = Object.hasOwn(raw, "next_attempt_at_ms") ? decodeTime(raw["next_attempt_at_ms"]) : undefined;
  if (v_next_attempt_at_ms instanceof Refusal) return refusal;
  const v_detail = Object.hasOwn(raw, "detail") ? decodeLabel(raw["detail"]) : undefined;
  if (v_detail instanceof Refusal) return refusal;
  return { id: v_id, state: v_state, attempts: v_attempts, ...(v_next_attempt_at_ms === undefined ? {} : { next_attempt_at_ms: v_next_attempt_at_ms }), ...(v_detail === undefined ? {} : { detail: v_detail }) };
}

export type T_Component = { readonly id: T_Id; readonly state: T_Condition; readonly version: T_Label; readonly generation: T_Label; readonly digest: T_Label; readonly rollback_generation?: T_Label; readonly active_leases: T_Time; readonly update?: T_Update; readonly convergence?: T_Convergence; readonly attention: T_Flag };

export function decodeComponent(raw: unknown): T_Component | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "state", "version", "generation", "digest", "rollback_generation", "active_leases", "update", "convergence", "attention"];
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
  const v_convergence = Object.hasOwn(raw, "convergence") ? decodeConvergence(raw["convergence"]) : undefined;
  if (v_convergence instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attention")) return refusal;
  const v_attention = decodeFlag(raw["attention"]);
  if (v_attention instanceof Refusal) return refusal;
  return { id: v_id, state: v_state, version: v_version, generation: v_generation, digest: v_digest, ...(v_rollback_generation === undefined ? {} : { rollback_generation: v_rollback_generation }), active_leases: v_active_leases, ...(v_update === undefined ? {} : { update: v_update }), ...(v_convergence === undefined ? {} : { convergence: v_convergence }), attention: v_attention };
}

export type T_Rows = readonly T_Component[];

export function decodeRows(raw: unknown): T_Rows | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Component>();
  for (const item of raw) {
    const value = decodeComponent(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Installation = "active" | "missing" | "installing" | "uninstalling" | "failed" | "incompatible";

export function decodeInstallation(raw: unknown): T_Installation | Refusal {
  return raw === "active" || raw === "missing" || raw === "installing" || raw === "uninstalling" || raw === "failed" || raw === "incompatible" ? raw : refusal;
}

export type T_Drift = "current" | "update_available" | "missing_desired" | "extra_undesired" | "ahead_of_catalog" | "draining_leases" | "sdk_incompatible" | "no_admission_target" | "no_platform_release" | "unmanaged" | "digest_mismatch" | "installing" | "uninstalling" | "failed" | "incompatible";

export function decodeDrift(raw: unknown): T_Drift | Refusal {
  return raw === "current" || raw === "update_available" || raw === "missing_desired" || raw === "extra_undesired" || raw === "ahead_of_catalog" || raw === "draining_leases" || raw === "sdk_incompatible" || raw === "no_admission_target" || raw === "no_platform_release" || raw === "unmanaged" || raw === "digest_mismatch" || raw === "installing" || raw === "uninstalling" || raw === "failed" || raw === "incompatible" ? raw : refusal;
}

export type T_Plugin = { readonly plugin_id: T_Label; readonly plugin_kind?: T_Label; readonly desired?: T_Flag; readonly state: T_Installation; readonly installed_version?: T_Label; readonly generation_digest?: T_Label; readonly rollback_generation_digest?: T_Label; readonly latest_ready_version?: T_Label; readonly latest_ready_digest?: T_Label; readonly min_plugin_sdk?: T_Label; readonly active_session_leases: T_Time; readonly drift_status: T_Drift; readonly requires_reconciliation: T_Flag };

export function decodePlugin(raw: unknown): T_Plugin | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugin_id", "plugin_kind", "desired", "state", "installed_version", "generation_digest", "rollback_generation_digest", "latest_ready_version", "latest_ready_digest", "min_plugin_sdk", "active_session_leases", "drift_status", "requires_reconciliation"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "plugin_id")) return refusal;
  const v_plugin_id = decodeLabel(raw["plugin_id"]);
  if (v_plugin_id instanceof Refusal) return refusal;
  const v_plugin_kind = Object.hasOwn(raw, "plugin_kind") ? decodeLabel(raw["plugin_kind"]) : undefined;
  if (v_plugin_kind instanceof Refusal) return refusal;
  const v_desired = Object.hasOwn(raw, "desired") ? decodeFlag(raw["desired"]) : undefined;
  if (v_desired instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeInstallation(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  const v_installed_version = Object.hasOwn(raw, "installed_version") ? decodeLabel(raw["installed_version"]) : undefined;
  if (v_installed_version instanceof Refusal) return refusal;
  const v_generation_digest = Object.hasOwn(raw, "generation_digest") ? decodeLabel(raw["generation_digest"]) : undefined;
  if (v_generation_digest instanceof Refusal) return refusal;
  const v_rollback_generation_digest = Object.hasOwn(raw, "rollback_generation_digest") ? decodeLabel(raw["rollback_generation_digest"]) : undefined;
  if (v_rollback_generation_digest instanceof Refusal) return refusal;
  const v_latest_ready_version = Object.hasOwn(raw, "latest_ready_version") ? decodeLabel(raw["latest_ready_version"]) : undefined;
  if (v_latest_ready_version instanceof Refusal) return refusal;
  const v_latest_ready_digest = Object.hasOwn(raw, "latest_ready_digest") ? decodeLabel(raw["latest_ready_digest"]) : undefined;
  if (v_latest_ready_digest instanceof Refusal) return refusal;
  const v_min_plugin_sdk = Object.hasOwn(raw, "min_plugin_sdk") ? decodeLabel(raw["min_plugin_sdk"]) : undefined;
  if (v_min_plugin_sdk instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "active_session_leases")) return refusal;
  const v_active_session_leases = decodeTime(raw["active_session_leases"]);
  if (v_active_session_leases instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "drift_status")) return refusal;
  const v_drift_status = decodeDrift(raw["drift_status"]);
  if (v_drift_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "requires_reconciliation")) return refusal;
  const v_requires_reconciliation = decodeFlag(raw["requires_reconciliation"]);
  if (v_requires_reconciliation instanceof Refusal) return refusal;
  return { plugin_id: v_plugin_id, ...(v_plugin_kind === undefined ? {} : { plugin_kind: v_plugin_kind }), ...(v_desired === undefined ? {} : { desired: v_desired }), state: v_state, ...(v_installed_version === undefined ? {} : { installed_version: v_installed_version }), ...(v_generation_digest === undefined ? {} : { generation_digest: v_generation_digest }), ...(v_rollback_generation_digest === undefined ? {} : { rollback_generation_digest: v_rollback_generation_digest }), ...(v_latest_ready_version === undefined ? {} : { latest_ready_version: v_latest_ready_version }), ...(v_latest_ready_digest === undefined ? {} : { latest_ready_digest: v_latest_ready_digest }), ...(v_min_plugin_sdk === undefined ? {} : { min_plugin_sdk: v_min_plugin_sdk }), active_session_leases: v_active_session_leases, drift_status: v_drift_status, requires_reconciliation: v_requires_reconciliation };
}

export type T_Plugins = readonly T_Plugin[];

export function decodePlugins(raw: unknown): T_Plugins | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Plugin>();
  for (const item of raw) {
    const value = decodePlugin(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Counts = { readonly plugins_outdated: T_Time; readonly plugins_missing: T_Time; readonly plugins_extra: T_Time; readonly components_attention: T_Time; readonly blocked: T_Time; readonly draining: T_Time; readonly requires_reconciliation: T_Time };

export function decodeCounts(raw: unknown): T_Counts | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugins_outdated", "plugins_missing", "plugins_extra", "components_attention", "blocked", "draining", "requires_reconciliation"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "plugins_outdated")) return refusal;
  const v_plugins_outdated = decodeTime(raw["plugins_outdated"]);
  if (v_plugins_outdated instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugins_missing")) return refusal;
  const v_plugins_missing = decodeTime(raw["plugins_missing"]);
  if (v_plugins_missing instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugins_extra")) return refusal;
  const v_plugins_extra = decodeTime(raw["plugins_extra"]);
  if (v_plugins_extra instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "components_attention")) return refusal;
  const v_components_attention = decodeTime(raw["components_attention"]);
  if (v_components_attention instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "blocked")) return refusal;
  const v_blocked = decodeTime(raw["blocked"]);
  if (v_blocked instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "draining")) return refusal;
  const v_draining = decodeTime(raw["draining"]);
  if (v_draining instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "requires_reconciliation")) return refusal;
  const v_requires_reconciliation = decodeTime(raw["requires_reconciliation"]);
  if (v_requires_reconciliation instanceof Refusal) return refusal;
  return { plugins_outdated: v_plugins_outdated, plugins_missing: v_plugins_missing, plugins_extra: v_plugins_extra, components_attention: v_components_attention, blocked: v_blocked, draining: v_draining, requires_reconciliation: v_requires_reconciliation };
}

export type T_Machine = { readonly id: T_Label; readonly display_name: T_Label; readonly platform: T_Label; readonly architecture: T_Label; readonly local: T_Flag; readonly status: T_Label; readonly connected: T_Flag; readonly plugin_lifecycle: T_Label; readonly plugin_sdk: T_MaybeSdk; readonly active_sessions: T_Time; readonly active_acp_generation: T_MaybeLabel; readonly components: T_Rows; readonly plugins: T_Plugins; readonly summary: T_Counts };

export function decodeMachine(raw: unknown): T_Machine | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "display_name", "platform", "architecture", "local", "status", "connected", "plugin_lifecycle", "plugin_sdk", "active_sessions", "active_acp_generation", "components", "plugins", "summary"];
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
  if (!Object.hasOwn(raw, "active_acp_generation")) return refusal;
  const v_active_acp_generation = decodeMaybeLabel(raw["active_acp_generation"]);
  if (v_active_acp_generation instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "components")) return refusal;
  const v_components = decodeRows(raw["components"]);
  if (v_components instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugins")) return refusal;
  const v_plugins = decodePlugins(raw["plugins"]);
  if (v_plugins instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeCounts(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  return { id: v_id, display_name: v_display_name, platform: v_platform, architecture: v_architecture, local: v_local, status: v_status, connected: v_connected, plugin_lifecycle: v_plugin_lifecycle, plugin_sdk: v_plugin_sdk, active_sessions: v_active_sessions, active_acp_generation: v_active_acp_generation, components: v_components, plugins: v_plugins, summary: v_summary };
}

export type T_Machines = readonly T_Machine[];

export function decodeMachines(raw: unknown): T_Machines | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Machine>();
  for (const item of raw) {
    const value = decodeMachine(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Platform = { readonly os: T_Label; readonly architecture: T_Label };

export function decodePlatform(raw: unknown): T_Platform | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["os", "architecture"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "os")) return refusal;
  const v_os = decodeLabel(raw["os"]);
  if (v_os instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "architecture")) return refusal;
  const v_architecture = decodeLabel(raw["architecture"]);
  if (v_architecture instanceof Refusal) return refusal;
  return { os: v_os, architecture: v_architecture };
}

export type T_Platforms = readonly T_Platform[];

export function decodePlatforms(raw: unknown): T_Platforms | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Platform>();
  for (const item of raw) {
    const value = decodePlatform(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_CatalogPlugin = { readonly plugin_id: T_Label; readonly plugin_kind: T_Label; readonly latest_ready_version: T_MaybeLabel; readonly latest_ready_digest: T_MaybeLabel; readonly min_plugin_sdk: T_MaybeLabel; readonly supported_platforms: T_Platforms };

export function decodeCatalogPlugin(raw: unknown): T_CatalogPlugin | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["plugin_id", "plugin_kind", "latest_ready_version", "latest_ready_digest", "min_plugin_sdk", "supported_platforms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "plugin_id")) return refusal;
  const v_plugin_id = decodeLabel(raw["plugin_id"]);
  if (v_plugin_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugin_kind")) return refusal;
  const v_plugin_kind = decodeLabel(raw["plugin_kind"]);
  if (v_plugin_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "latest_ready_version")) return refusal;
  const v_latest_ready_version = decodeMaybeLabel(raw["latest_ready_version"]);
  if (v_latest_ready_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "latest_ready_digest")) return refusal;
  const v_latest_ready_digest = decodeMaybeLabel(raw["latest_ready_digest"]);
  if (v_latest_ready_digest instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "min_plugin_sdk")) return refusal;
  const v_min_plugin_sdk = decodeMaybeLabel(raw["min_plugin_sdk"]);
  if (v_min_plugin_sdk instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "supported_platforms")) return refusal;
  const v_supported_platforms = decodePlatforms(raw["supported_platforms"]);
  if (v_supported_platforms instanceof Refusal) return refusal;
  return { plugin_id: v_plugin_id, plugin_kind: v_plugin_kind, latest_ready_version: v_latest_ready_version, latest_ready_digest: v_latest_ready_digest, min_plugin_sdk: v_min_plugin_sdk, supported_platforms: v_supported_platforms };
}

export type T_Catalog = readonly T_CatalogPlugin[];

export function decodeCatalog(raw: unknown): T_Catalog | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_CatalogPlugin>();
  for (const item of raw) {
    const value = decodeCatalogPlugin(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Kind = "install" | "uninstall";

export function decodeKind(raw: unknown): T_Kind | Refusal {
  return raw === "install" || raw === "uninstall" ? raw : refusal;
}

export type T_Initiator = "self" | "other_product" | "admin" | "host_operator";

export function decodeInitiator(raw: unknown): T_Initiator | Refusal {
  return raw === "self" || raw === "other_product" || raw === "admin" || raw === "host_operator" ? raw : refusal;
}

export type T_Problem = "interrupted" | "preconditions_changed" | "authentication_sync_failed" | "transport_not_sent" | "machine_rejected" | "unknown_machine_outcome" | "storage_failure" | "machine_unavailable" | "compensation_failed" | "worker_recovery_unverified";

export function decodeProblem(raw: unknown): T_Problem | Refusal {
  return raw === "interrupted" || raw === "preconditions_changed" || raw === "authentication_sync_failed" || raw === "transport_not_sent" || raw === "machine_rejected" || raw === "unknown_machine_outcome" || raw === "storage_failure" || raw === "machine_unavailable" || raw === "compensation_failed" || raw === "worker_recovery_unverified" ? raw : refusal;
}

export type T_MaybeProblem = T_Problem | null;

export function decodeMaybeProblem(raw: unknown): T_MaybeProblem | Refusal {
  return raw === null ? null : decodeProblem(raw);
}

export type T_Operation = { readonly kind: T_Kind; readonly operation_id: T_Label; readonly machine_id: T_Label; readonly plugin_id: T_Label; readonly target_version: T_Label; readonly generation_digest: T_Label; readonly phase: T_Label; readonly terminal: T_Flag; readonly needs_attention: T_Flag; readonly initiator: T_Initiator; readonly problem: T_MaybeProblem; readonly created_at_ms: T_Time; readonly updated_at_ms: T_Time };

export function decodeOperation(raw: unknown): T_Operation | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "operation_id", "machine_id", "plugin_id", "target_version", "generation_digest", "phase", "terminal", "needs_attention", "initiator", "problem", "created_at_ms", "updated_at_ms"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeKind(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "operation_id")) return refusal;
  const v_operation_id = decodeLabel(raw["operation_id"]);
  if (v_operation_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machine_id")) return refusal;
  const v_machine_id = decodeLabel(raw["machine_id"]);
  if (v_machine_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "plugin_id")) return refusal;
  const v_plugin_id = decodeLabel(raw["plugin_id"]);
  if (v_plugin_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "target_version")) return refusal;
  const v_target_version = decodeLabel(raw["target_version"]);
  if (v_target_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "generation_digest")) return refusal;
  const v_generation_digest = decodeLabel(raw["generation_digest"]);
  if (v_generation_digest instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "phase")) return refusal;
  const v_phase = decodeLabel(raw["phase"]);
  if (v_phase instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "terminal")) return refusal;
  const v_terminal = decodeFlag(raw["terminal"]);
  if (v_terminal instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "needs_attention")) return refusal;
  const v_needs_attention = decodeFlag(raw["needs_attention"]);
  if (v_needs_attention instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "initiator")) return refusal;
  const v_initiator = decodeInitiator(raw["initiator"]);
  if (v_initiator instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "problem")) return refusal;
  const v_problem = decodeMaybeProblem(raw["problem"]);
  if (v_problem instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "created_at_ms")) return refusal;
  const v_created_at_ms = decodeTime(raw["created_at_ms"]);
  if (v_created_at_ms instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "updated_at_ms")) return refusal;
  const v_updated_at_ms = decodeTime(raw["updated_at_ms"]);
  if (v_updated_at_ms instanceof Refusal) return refusal;
  return { kind: v_kind, operation_id: v_operation_id, machine_id: v_machine_id, plugin_id: v_plugin_id, target_version: v_target_version, generation_digest: v_generation_digest, phase: v_phase, terminal: v_terminal, needs_attention: v_needs_attention, initiator: v_initiator, problem: v_problem, created_at_ms: v_created_at_ms, updated_at_ms: v_updated_at_ms };
}

export type T_Operations = readonly T_Operation[];

export function decodeOperations(raw: unknown): T_Operations | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Operation>();
  for (const item of raw) {
    const value = decodeOperation(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Status = "busy" | "starting" | "running" | "exited" | "crashed" | "interrupted";

export function decodeStatus(raw: unknown): T_Status | Refusal {
  return raw === "busy" || raw === "starting" || raw === "running" || raw === "exited" || raw === "crashed" || raw === "interrupted" ? raw : refusal;
}

export type T_Session = { readonly session_id: T_Label; readonly title: T_Label; readonly machine_id: T_Label; readonly provider: T_Label; readonly from_version: T_Label; readonly to_version: T_Label; readonly from_digest: T_Label; readonly to_digest: T_Label; readonly status: T_Status; readonly when_idle: T_Flag; readonly on_open: T_Flag };

export function decodeSession(raw: unknown): T_Session | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session_id", "title", "machine_id", "provider", "from_version", "to_version", "from_digest", "to_digest", "status", "when_idle", "on_open"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "session_id")) return refusal;
  const v_session_id = decodeLabel(raw["session_id"]);
  if (v_session_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "title")) return refusal;
  const v_title = decodeLabel(raw["title"]);
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "machine_id")) return refusal;
  const v_machine_id = decodeLabel(raw["machine_id"]);
  if (v_machine_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "provider")) return refusal;
  const v_provider = decodeLabel(raw["provider"]);
  if (v_provider instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "from_version")) return refusal;
  const v_from_version = decodeLabel(raw["from_version"]);
  if (v_from_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_version")) return refusal;
  const v_to_version = decodeLabel(raw["to_version"]);
  if (v_to_version instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "from_digest")) return refusal;
  const v_from_digest = decodeLabel(raw["from_digest"]);
  if (v_from_digest instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "to_digest")) return refusal;
  const v_to_digest = decodeLabel(raw["to_digest"]);
  if (v_to_digest instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "status")) return refusal;
  const v_status = decodeStatus(raw["status"]);
  if (v_status instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "when_idle")) return refusal;
  const v_when_idle = decodeFlag(raw["when_idle"]);
  if (v_when_idle instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "on_open")) return refusal;
  const v_on_open = decodeFlag(raw["on_open"]);
  if (v_on_open instanceof Refusal) return refusal;
  return { session_id: v_session_id, title: v_title, machine_id: v_machine_id, provider: v_provider, from_version: v_from_version, to_version: v_to_version, from_digest: v_from_digest, to_digest: v_to_digest, status: v_status, when_idle: v_when_idle, on_open: v_on_open };
}

export type T_Sessions = readonly T_Session[];

export function decodeSessions(raw: unknown): T_Sessions | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Session>();
  for (const item of raw) {
    const value = decodeSession(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Trailing = { readonly total: T_Time; readonly busy: T_Time; readonly idle: T_Time; readonly exited: T_Time; readonly other: T_Time; readonly when_idle: T_Time; readonly items: T_Sessions };

export function decodeTrailing(raw: unknown): T_Trailing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["total", "busy", "idle", "exited", "other", "when_idle", "items"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeTime(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "busy")) return refusal;
  const v_busy = decodeTime(raw["busy"]);
  if (v_busy instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "idle")) return refusal;
  const v_idle = decodeTime(raw["idle"]);
  if (v_idle instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "exited")) return refusal;
  const v_exited = decodeTime(raw["exited"]);
  if (v_exited instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "other")) return refusal;
  const v_other = decodeTime(raw["other"]);
  if (v_other instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "when_idle")) return refusal;
  const v_when_idle = decodeTime(raw["when_idle"]);
  if (v_when_idle instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeSessions(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  return { total: v_total, busy: v_busy, idle: v_idle, exited: v_exited, other: v_other, when_idle: v_when_idle, items: v_items };
}

export type T_StatusFilter = "all" | "attention";

export function decodeStatusFilter(raw: unknown): T_StatusFilter | Refusal {
  return raw === "all" || raw === "attention" ? raw : refusal;
}

export type T_Filter = T_Labels | null;

export function decodeFilter(raw: unknown): T_Filter | Refusal {
  return raw === null ? null : decodeLabels(raw);
}
