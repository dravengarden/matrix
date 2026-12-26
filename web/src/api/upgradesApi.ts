// HTTP projection of src/upgrade_overview.rs (cowboy.upgrade-overview/v1).
// This is evidence, not an installation/rollout command API.
import { apiFetch, apiFetchJson } from "./httpClient";

export type DriftStatus =
  | "current"
  | "update_available"
  | "missing_desired"
  | "extra_undesired"
  | "ahead_of_catalog"
  | "draining_leases"
  | "sdk_incompatible"
  | "no_admission_target"
  | "no_platform_release"
  | "unmanaged"
  | "digest_mismatch"
  | "installing"
  | "uninstalling"
  | "failed"
  | "incompatible";

export type PluginKind =
  | "agent_provider"
  | "authentication_provider"
  | "code_intelligence"
  | "telemetry_backend"
  | "workspace_extension"
  | "review_extension"
  | "memory_backend"
  | "call_profile"
  | "mcp_server"
  | "machine_browser";

export interface PluginRow {
  plugin_id: string;
  plugin_kind?: PluginKind;
  desired?: boolean;
  state: "missing" | "installing" | "active" | "uninstalling" | "incompatible" | "failed";
  installed_version?: string;
  generation_digest?: string;
  rollback_generation_digest?: string;
  latest_ready_version?: string;
  latest_ready_digest?: string;
  min_plugin_sdk?: string;
  active_session_leases: number;
  drift_status: DriftStatus;
  requires_reconciliation: boolean;
}

export type ComponentKind =
  | "machine_host"
  | "acp_runtime"
  | "provider_adapter"
  | "provider_cli"
  | "code_adapter"
  | "zed_adapter"
  | "zed_server"
  | "managed_node";

export interface ComponentId {
  kind: ComponentKind;
  slot?: string;
}

export type ConvergenceState =
  | "pending"
  | "draining"
  | "retrying"
  | "verifying"
  | "blocked"
  | "frozen";

export interface ComponentRow {
  id: ComponentId;
  state: "missing" | "downloading" | "staged" | "active" | "draining" | "rolling_back" | "failed";
  version: string;
  generation: string;
  digest: string;
  rollback_generation?: string;
  active_leases: number;
  update?: {
    latest_version: string;
    available: boolean;
    source: string;
    checked_at_ms: number;
    installable: boolean;
  };
  convergence?: {
    id: ComponentId;
    state: ConvergenceState;
    attempts: number;
    next_attempt_at_ms?: number;
    detail?: string;
  };
  attention: boolean;
}

export interface DriftSummary {
  plugins_outdated: number;
  plugins_missing: number;
  plugins_extra: number;
  components_attention: number;
  blocked: number;
  draining: number;
  requires_reconciliation: number;
}

export interface MachineRow {
  id: string;
  display_name: string;
  platform: string;
  architecture: string;
  local: boolean;
  status: string;
  connected: boolean;
  plugin_lifecycle: "manual" | "managed";
  active_acp_generation: string | null;
  plugin_sdk: {
    plugin_sdk_version: string;
    manifest_schema: [number, number];
    package_schema: [number, number];
    release_schema: [number, number];
  } | null;
  active_sessions: number;
  components: ComponentRow[];
  plugins: PluginRow[];
  summary: DriftSummary;
}

export interface CatalogPlugin {
  plugin_id: string;
  plugin_kind: PluginKind;
  latest_ready_version: string | null;
  latest_ready_digest: string | null;
  min_plugin_sdk: string | null;
  supported_platforms: { os: "linux" | "macos"; architecture: "x86_64" | "aarch64" }[];
}

export type Initiator = "self" | "other_product" | "admin" | "host_operator";
type CommonPhase = "prepared" | "completed" | "aborted" | "needs_attention";
export type InstallPhase =
  | CommonPhase
  | "syncing_authentication"
  | "installing"
  | "machine_acknowledged"
  | "authentication_pending";
export type UninstallPhase =
  | CommonPhase
  | "stopping_sessions"
  | "uninstalling"
  | "machine_uninstalled"
  | "restoring_machine"
  | "restoring_sessions"
  | "compensated";
type CommonProblem =
  | "interrupted"
  | "preconditions_changed"
  | "machine_rejected"
  | "unknown_machine_outcome"
  | "storage_failure";
export type InstallProblem = CommonProblem | "authentication_sync_failed" | "transport_not_sent";
export type UninstallProblem =
  | CommonProblem
  | "machine_unavailable"
  | "compensation_failed"
  | "worker_recovery_unverified";

export type OperationRow = {
  operation_id: string;
  machine_id: string;
  plugin_id: string;
  target_version: string;
  generation_digest: string;
  terminal: boolean;
  needs_attention: boolean;
  initiator: Initiator;
  created_at_ms: number;
  updated_at_ms: number;
} & (
  | { kind: "install"; phase: InstallPhase; problem: InstallProblem | null }
  | { kind: "uninstall"; phase: UninstallPhase; problem: UninstallProblem | null }
);

export interface TrailingSession {
  session_id: string;
  title: string;
  machine_id: string;
  provider: string;
  from_version: string;
  to_version: string;
  from_digest: string;
  to_digest: string;
  status: "busy" | "starting" | "running" | "exited" | "crashed" | "interrupted";
  when_idle: boolean;
  on_open: boolean;
}

export interface ServiceOverview {
  component_release: string;
  controller_version: string;
  convergence_freeze: { frozen: boolean; reason: string | null; frozen_at_ms: number | null };
  desired_manifest_errors: { components: string | null; plugins: string | null };
  catalog_coverage: {
    total: number;
    ready: number;
    expected: number;
    covered: number;
    missing_plugin_ids: string[];
  };
}

export interface UpgradeOverview {
  rules?:
    | { source: "rust"; fallback?: true }
    | { source: "release"; number: number; commit: string };
  schema: "cowboy.upgrade-overview/v1";
  generated_at_ms: number;
  service: ServiceOverview;
  summary: DriftSummary & {
    machines_total: number;
    machines_online: number;
    operations_attention: number;
    unresolved_operations: number;
    trailing_sessions: number;
  };
  machines: MachineRow[];
  // These keys are optional in the wire projection. The full HTTP request
  // below always requests both, unlike the compact MCP projection.
  catalog_plugins?: CatalogPlugin[];
  operations?: OperationRow[];
  unresolved_operations: OperationRow[];
  trailing_sessions: {
    total: number;
    busy: number;
    idle: number;
    exited: number;
    other: number;
    when_idle: number;
    items: TrailingSession[];
  };
  truncated: boolean;
  omitted: {
    plugins: number;
    components: number;
    operations: number;
    trailing_sessions: number;
    machines: number;
    catalog_plugins: number;
  };
}

export const UPGRADE_OPERATIONS_LIMIT = 25;
export type UpgradeRead =
  | { status: "ready"; data: UpgradeOverview }
  | { status: "forbidden" | "controller_unavailable" | "busy" }
  | { status: "error"; message: string };

// Validate the shape before any view consumes it. In particular, a stale or
// incompatible Controller must never appear as an empty, healthy fleet.
type RecordValue = Record<string, unknown>;
function record(value: unknown): value is RecordValue {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
const string = (value: unknown) => typeof value === "string";
const number = (value: unknown) => typeof value === "number" && Number.isFinite(value);
const boolean = (value: unknown) => typeof value === "boolean";
const oneOf = (value: unknown, values: string) =>
  typeof value === "string" && values.split(" ").includes(value);
type Check = (value: unknown) => boolean;
const fields = (value: RecordValue, keys: string, check: Check) =>
  keys.split(" ").every((key) => check(value[key]));
const optional =
  (check: Check): Check =>
  (value) =>
    value === undefined || check(value);
const nullable =
  (check: Check): Check =>
  (value) =>
    value === null || check(value);
const array = (value: unknown, check: Check) => Array.isArray(value) && value.every(check);
const range = (value: unknown) => Array.isArray(value) && value.length === 2 && value.every(number);
const pluginKind = (value: unknown) =>
  oneOf(
    value,
    "agent_provider authentication_provider code_intelligence telemetry_backend workspace_extension review_extension memory_backend call_profile mcp_server machine_browser",
  );

function plugin(value: unknown): boolean {
  return (
    record(value) &&
    string(value.plugin_id) &&
    optional(pluginKind)(value.plugin_kind) &&
    optional(boolean)(value.desired) &&
    oneOf(value.state, "missing installing active uninstalling incompatible failed") &&
    fields(
      value,
      "installed_version generation_digest rollback_generation_digest latest_ready_version latest_ready_digest min_plugin_sdk",
      optional(string),
    ) &&
    number(value.active_session_leases) &&
    oneOf(
      value.drift_status,
      "current update_available missing_desired extra_undesired ahead_of_catalog draining_leases sdk_incompatible no_admission_target no_platform_release unmanaged digest_mismatch installing uninstalling failed incompatible",
    ) &&
    boolean(value.requires_reconciliation)
  );
}

function componentId(value: unknown): boolean {
  return (
    record(value) &&
    oneOf(
      value.kind,
      "machine_host acp_runtime provider_adapter provider_cli code_adapter zed_adapter zed_server managed_node",
    ) &&
    optional(string)(value.slot)
  );
}
function component(value: unknown): boolean {
  return (
    record(value) &&
    componentId(value.id) &&
    oneOf(value.state, "missing downloading staged active draining rolling_back failed") &&
    fields(value, "version generation digest", string) &&
    optional(string)(value.rollback_generation) &&
    number(value.active_leases) &&
    boolean(value.attention) &&
    (value.update === undefined ||
      (record(value.update) &&
        fields(value.update, "latest_version source", string) &&
        fields(value.update, "available installable", boolean) &&
        number(value.update.checked_at_ms))) &&
    (value.convergence === undefined ||
      (record(value.convergence) &&
        componentId(value.convergence.id) &&
        oneOf(value.convergence.state, "pending draining retrying verifying blocked frozen") &&
        number(value.convergence.attempts) &&
        optional(number)(value.convergence.next_attempt_at_ms) &&
        optional(string)(value.convergence.detail)))
  );
}

function summary(value: unknown): value is RecordValue {
  return (
    record(value) &&
    fields(
      value,
      "plugins_outdated plugins_missing plugins_extra components_attention blocked draining requires_reconciliation",
      number,
    )
  );
}

function machine(value: unknown): boolean {
  return (
    record(value) &&
    fields(value, "id display_name platform architecture status", string) &&
    fields(value, "local connected", boolean) &&
    oneOf(value.plugin_lifecycle, "manual managed") &&
    nullable(string)(value.active_acp_generation) &&
    (value.plugin_sdk === null ||
      (record(value.plugin_sdk) &&
        string(value.plugin_sdk.plugin_sdk_version) &&
        fields(value.plugin_sdk, "manifest_schema package_schema release_schema", range))) &&
    number(value.active_sessions) &&
    array(value.components, component) &&
    array(value.plugins, plugin) &&
    summary(value.summary)
  );
}

function catalog(value: unknown): boolean {
  return (
    record(value) &&
    string(value.plugin_id) &&
    pluginKind(value.plugin_kind) &&
    fields(value, "latest_ready_version latest_ready_digest min_plugin_sdk", nullable(string)) &&
    array(
      value.supported_platforms,
      (platform) =>
        record(platform) &&
        oneOf(platform.os, "linux macos") &&
        oneOf(platform.architecture, "x86_64 aarch64"),
    )
  );
}

function operation(value: unknown): boolean {
  if (
    !record(value) ||
    !fields(value, "operation_id machine_id plugin_id target_version generation_digest", string) ||
    !fields(value, "terminal needs_attention", boolean) ||
    !fields(value, "created_at_ms updated_at_ms", number) ||
    !oneOf(value.initiator, "self other_product admin host_operator")
  )
    return false;
  // Closed caller-relative identity only; reject the old/private journal shape.
  if ("actor" in value || "intent" in value) return false;
  const terminal = oneOf(value.phase, "completed authentication_pending aborted compensated");
  if (value.terminal !== terminal || value.needs_attention !== (value.phase === "needs_attention"))
    return false;
  const phases = "prepared completed aborted needs_attention";
  const problems =
    "interrupted preconditions_changed machine_rejected unknown_machine_outcome storage_failure";
  if (value.kind === "install") {
    return (
      oneOf(
        value.phase,
        phases + " syncing_authentication installing machine_acknowledged authentication_pending",
      ) &&
      nullable((v) => oneOf(v, problems + " authentication_sync_failed transport_not_sent"))(
        value.problem,
      )
    );
  }
  return (
    value.kind === "uninstall" &&
    oneOf(
      value.phase,
      phases +
        " stopping_sessions uninstalling machine_uninstalled restoring_machine restoring_sessions compensated",
    ) &&
    nullable((v) =>
      oneOf(v, problems + " machine_unavailable compensation_failed worker_recovery_unverified"),
    )(value.problem)
  );
}

function trailing(value: unknown): boolean {
  return (
    record(value) &&
    fields(value, "total busy idle exited other when_idle", number) &&
    array(
      value.items,
      (item) =>
        record(item) &&
        fields(
          item,
          "session_id title machine_id provider from_version to_version from_digest to_digest",
          string,
        ) &&
        oneOf(item.status, "busy starting running exited crashed interrupted") &&
        fields(item, "when_idle on_open", boolean),
    )
  );
}

function service(value: unknown): boolean {
  return (
    record(value) &&
    fields(value, "component_release controller_version", string) &&
    record(value.convergence_freeze) &&
    boolean(value.convergence_freeze.frozen) &&
    nullable(string)(value.convergence_freeze.reason) &&
    nullable(number)(value.convergence_freeze.frozen_at_ms) &&
    record(value.desired_manifest_errors) &&
    fields(value.desired_manifest_errors, "components plugins", nullable(string)) &&
    record(value.catalog_coverage) &&
    fields(value.catalog_coverage, "total ready expected covered", number) &&
    array(value.catalog_coverage.missing_plugin_ids, string)
  );
}

function fullOverview(value: unknown): value is UpgradeOverview {
  return (
    record(value) &&
    value.schema === "cowboy.upgrade-overview/v1" &&
    number(value.generated_at_ms) &&
    (value.rules === undefined ||
      (record(value.rules) &&
        ((value.rules.source === "rust" &&
          (value.rules.fallback === undefined || value.rules.fallback === true)) ||
          (value.rules.source === "release" &&
            typeof value.rules.number === "number" &&
            Number.isSafeInteger(value.rules.number) &&
            value.rules.number > 0 &&
            typeof value.rules.commit === "string" &&
            /^[0-9a-f]{40}$/.test(value.rules.commit))))) &&
    service(value.service) &&
    summary(value.summary) &&
    fields(
      value.summary,
      "machines_total machines_online operations_attention unresolved_operations trailing_sessions",
      number,
    ) &&
    array(value.machines, machine) &&
    array(value.catalog_plugins, catalog) &&
    array(value.operations, operation) &&
    array(
      value.unresolved_operations,
      (row) => operation(row) && record(row) && row.terminal === false,
    ) &&
    trailing(value.trailing_sessions) &&
    boolean(value.truncated) &&
    record(value.omitted) &&
    fields(
      value.omitted,
      "plugins components operations trailing_sessions machines catalog_plugins",
      number,
    )
  );
}

export async function fetchUpgradeOverview(
  refresh = false,
  signal?: AbortSignal,
): Promise<UpgradeRead> {
  const params = new URLSearchParams({
    compact: "false",
    status: "all",
    include_operations: "true",
    operations_limit: String(UPGRADE_OPERATIONS_LIMIT),
  });
  if (refresh) params.set("refresh", "true");
  try {
    const response = await apiFetch(`/api/upgrades/overview?${params}`, {
      expectedStatuses: [404, 501],
      method: "GET",
      cache: "no-store",
      ...(signal === undefined ? {} : { signal }),
    });
    if (response.status === 429 && response.headers.get("X-Matrix-View") === "busy")
      return { status: "busy" };
    if (response.status === 403) return { status: "forbidden" };
    if (response.status === 404 || response.status === 501)
      return { status: "controller_unavailable" };
    if (response.status !== 200)
      return {
        status: "error",
        message: `Upgrade evidence unavailable (HTTP ${response.status}).`,
      };
    let value: unknown;
    try {
      value = await apiFetchJson(response);
    } catch (error) {
      if (error instanceof SyntaxError) return { status: "controller_unavailable" };
      throw error;
    }
    if (!fullOverview(value))
      return { status: "error", message: "Unsupported or incomplete upgrade overview response." };
    return { status: "ready", data: value };
  } catch {
    return { status: "error", message: "Could not read upgrade evidence. Try Refresh." };
  }
}
