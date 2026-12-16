export { UPGRADE_OPERATIONS_LIMIT } from "../api/upgradesApi";
import type {
  CatalogPlugin,
  ComponentId,
  ComponentRow,
  DriftStatus,
  Initiator,
  MachineRow,
  OperationRow,
  PluginRow,
  TrailingSession,
  UpgradeOverview,
} from "../api/upgradesApi";
import type { UiTone } from "../ui/tokens/designTokens";

export const UPGRADE_TABS = [
  { value: "fleet", label: "Fleet", shortcut: "f" },
  { value: "plugins", label: "Plugins", shortcut: "p" },
  { value: "runtime", label: "Runtime & Sessions", shortcut: "r" },
  { value: "timeline", label: "Timeline & Receipts", shortcut: "t" },
] as const;
export type UpgradesTab = (typeof UPGRADE_TABS)[number]["value"];
export type UpgradeStatusFilter = "all" | "attention";

export type UpgradeHandoffTarget =
  | { kind: "fleet" }
  | { kind: "machine"; machineId: string }
  | { kind: "plugin"; machineId: string; pluginId: string; fenced?: boolean }
  | { kind: "component"; machineId: string; component: { kind: string; slot?: string } }
  | { kind: "session"; machineId: string; sessionId: string; provider: string }
  | { kind: "operation"; row: OperationRow }
  | { kind: "freeze" }
  | { kind: "catalog" };

export const AI_MANAGED_UPGRADES = "Managed by AI via /matrix:upgrade";

const quoted = (value: string) => JSON.stringify(value);

/** Clipboard-only, targeting durable identifiers (not free-form journal
 * details or session titles). A handoff starts with a fresh audit and never
 * confers authorization to execute a rollout. */
export function buildUpgradeHandoffPrompt(target: UpgradeHandoffTarget): string {
  const start =
    '/matrix:upgrade Start with matrix.control.read("diagnostics.upgrade_overview", {}) and review live evidence.';
  const end =
    " Report the plan and blockers before any authorized changes; preserve active sessions.";
  switch (target.kind) {
    case "fleet":
      return (
        start +
        " Audit fleet release coverage, drift, unresolved operations and trailing sessions." +
        end
      );
    case "freeze":
      return (
        start +
        " Inspect the Service convergence freeze and its reason. Do not lift the freeze automatically." +
        end
      );
    case "catalog":
      return start + " Inspect Service Catalog coverage and desired manifests." + end;
    case "machine":
      return start + ` Audit machine_id=${quoted(target.machineId)}.` + end;
    case "plugin":
      return (
        start +
        ` Inspect plugin_id=${quoted(target.pluginId)} on machine_id=${quoted(target.machineId)}.` +
        (target.fenced
          ? " Inspect plugins.machine_receipt and plugins.recovery_assessment for the original operation; do not retry under a new operation ID."
          : "") +
        end
      );
    case "component":
      return (
        start +
        ` Inspect component kind=${quoted(target.component.kind)}, slot=${quoted(target.component.slot ?? "")} on machine_id=${quoted(target.machineId)}. Assess host rollout or matrix operator component maintenance.` +
        end
      );
    case "session":
      return (
        start +
        ` Inspect the Provider update offer for session_id=${quoted(target.sessionId)}, machine_id=${quoted(target.machineId)}, provider=${quoted(target.provider)}. Read sessions.reload_plan; retain the executor and wait for idle.` +
        end
      );
    case "operation": {
      const row = target.row;
      const context = ` Inspect operation_id=${quoted(row.operation_id)} (${row.kind}, machine_id=${quoted(row.machine_id)}, plugin_id=${quoted(row.plugin_id)}).`;
      return (
        start +
        context +
        (row.phase === "authentication_pending"
          ? " Authentication sync is pending; this is not a reconciliation request. Do not perform login."
          : " Inspect plugins.machine_receipt and plugins.recovery_assessment; reconcile the original operation only when assessment allows it, without creating a duplicate operation ID.") +
        end
      );
    }
  }
}

export interface ReadingStatus {
  label: string;
  tone: UiTone;
}

const DRIFT: Record<DriftStatus, ReadingStatus> = {
  current: { label: "Current", tone: "success" },
  update_available: { label: "Update available", tone: "warning" },
  missing_desired: { label: "Missing", tone: "warning" },
  extra_undesired: { label: "Extra", tone: "warning" },
  ahead_of_catalog: { label: "Ahead of catalog", tone: "warning" },
  draining_leases: { label: "Draining", tone: "accent" },
  sdk_incompatible: { label: "SDK unsupported", tone: "warning" },
  no_admission_target: { label: "No admission target", tone: "warning" },
  no_platform_release: { label: "No platform release", tone: "warning" },
  unmanaged: { label: "Unmanaged", tone: "neutral" },
  digest_mismatch: { label: "Digest mismatch", tone: "error" },
  installing: { label: "Installing", tone: "accent" },
  uninstalling: { label: "Uninstalling", tone: "accent" },
  failed: { label: "Failed", tone: "error" },
  incompatible: { label: "Incompatible", tone: "error" },
};

export function pluginStatus(row: PluginRow): ReadingStatus {
  return row.requires_reconciliation
    ? { label: "Needs reconcile", tone: "error" }
    : DRIFT[row.drift_status];
}

export function pluginAttention(row: PluginRow): boolean {
  return row.requires_reconciliation || row.drift_status !== "current";
}

function pluginPriority(row: PluginRow): number {
  if (row.requires_reconciliation) return 4;
  switch (row.drift_status) {
    case "ahead_of_catalog":
    case "sdk_incompatible":
    case "no_admission_target":
    case "no_platform_release":
    case "digest_mismatch":
    case "failed":
    case "incompatible":
      return 3;
    case "draining_leases":
    case "installing":
    case "uninstalling":
      return 2;
    case "current":
      return 0;
    default:
      return 1;
  }
}

export function humanLabel(value: string): string {
  return value.charAt(0).toUpperCase() + value.slice(1).replaceAll("_", " ");
}

const COMPONENT_NAMES: Record<ComponentId["kind"], string> = {
  machine_host: "Machine host",
  acp_runtime: "ACP runtime",
  provider_adapter: "Provider adapter",
  provider_cli: "Provider CLI",
  code_adapter: "Code adapter",
  zed_server: "Zed server",
  zed_adapter: "Zed adapter",
  managed_node: "Managed Node",
};

export function componentName(id: ComponentId) {
  return COMPONENT_NAMES[id.kind] + (id.slot ? ` · ${id.slot}` : "");
}

export function componentStatus(row: ComponentRow): ReadingStatus {
  if (row.convergence) {
    const { state } = row.convergence;
    return {
      label: humanLabel(state),
      tone:
        state === "blocked"
          ? "error"
          : state === "frozen" || state === "retrying"
            ? "warning"
            : "accent",
    };
  }
  if (row.state === "failed") return { label: "Failed", tone: "error" };
  if (row.update?.available) return { label: "Update available", tone: "warning" };
  if (row.attention && row.state === "active") return { label: "Attention", tone: "warning" };
  return { label: humanLabel(row.state), tone: row.state === "active" ? "success" : "neutral" };
}

export function operationAttention(row: OperationRow): boolean {
  return row.phase !== "authentication_pending" && (row.needs_attention || !row.terminal);
}

export function operationStatus(row: OperationRow): ReadingStatus {
  if (row.phase === "authentication_pending") return { label: "Auth sync pending", tone: "neutral" };
  if (row.needs_attention) return { label: "Needs attention", tone: "error" };
  return {
    label: humanLabel(row.phase),
    tone:
      row.phase === "completed"
        ? "success"
        : row.phase === "aborted" || row.phase === "compensated"
          ? "warning"
          : "accent",
  };
}

export const INITIATOR_LABEL: Record<Initiator, string> = {
  self: "Self",
  other_product: "Other",
  admin: "Admin",
  host_operator: "Host operator",
};

export function sessionStatus(row: TrailingSession): ReadingStatus {
  switch (row.status) {
    case "busy":
      return { label: "Busy", tone: "accent" };
    case "starting":
      return { label: "Starting", tone: "accent" };
    case "running":
      return { label: "Idle", tone: "success" };
    case "exited":
      return { label: "Exited", tone: "neutral" };
    case "crashed":
    case "interrupted":
      return { label: humanLabel(row.status), tone: "warning" };
  }
}

export function formatTime(value: number | null | undefined): string {
  return value == null ? "Not reported" : new Date(value).toLocaleString();
}

export interface UpgradeFilters {
  machineId: string | null;
  status: UpgradeStatusFilter;
}

export function machineMatches(filters: UpgradeFilters, id: string): boolean {
  return filters.machineId === null || filters.machineId === id;
}

export function machineName(report: UpgradeOverview, id: string): string {
  return report.machines.find((row) => row.id === id)?.display_name ?? id;
}

export function machineOptions(report: UpgradeOverview) {
  // History can refer to a disconnected/removed Machine with no live row.
  const names = new Map(report.machines.map((row) => [row.id, row.display_name]));
  for (const row of [
    ...(report.operations ?? []),
    ...report.unresolved_operations,
    ...report.trailing_sessions.items,
  ]) {
    if (!names.has(row.machine_id)) names.set(row.machine_id, row.machine_id);
  }
  return [...names].map(([id, label]) => ({ id, label }));
}

export function machineAttention(report: UpgradeOverview, machine: MachineRow): boolean {
  return (
    !machine.connected ||
    machine.plugins.some(pluginAttention) ||
    machine.components.some((row) => row.attention) ||
    report.trailing_sessions.items.some((row) => row.machine_id === machine.id) ||
    report.unresolved_operations.some((row) => row.machine_id === machine.id)
  );
}

interface PluginGroup {
  id: string;
  catalog?: CatalogPlugin;
  cells: { machine: MachineRow; row: PluginRow }[];
  priority: number;
}

export function pluginGroups(report: UpgradeOverview, filters: UpgradeFilters): PluginGroup[] {
  const groups = new Map<string, PluginGroup>();
  for (const catalog of report.catalog_plugins ?? [])
    groups.set(catalog.plugin_id, { id: catalog.plugin_id, catalog, cells: [], priority: 0 });
  for (const machine of report.machines) {
    if (!machineMatches(filters, machine.id)) continue;
    for (const row of machine.plugins) {
      if (filters.status === "attention" && !pluginAttention(row)) continue;
      const group = groups.get(row.plugin_id) ?? { id: row.plugin_id, cells: [], priority: 0 };
      group.cells.push({ machine, row });
      group.priority = Math.max(group.priority, pluginPriority(row));
      groups.set(row.plugin_id, group);
    }
  }
  return [...groups.values()]
    .filter(
      (group) => group.cells.length > 0 || (filters.machineId === null && filters.status === "all"),
    )
    .sort((a, b) => b.priority - a.priority || a.id.localeCompare(b.id))
    .map((group) => ({
      ...group,
      cells: group.cells.sort(
        (a, b) =>
          pluginPriority(b.row) - pluginPriority(a.row) || a.machine.id.localeCompare(b.machine.id),
      ),
    }));
}

const operationKey = (row: OperationRow) => JSON.stringify([row.kind, row.operation_id]);
function newestFirst(a: OperationRow, b: OperationRow) {
  return (
    b.updated_at_ms - a.updated_at_ms ||
    b.created_at_ms - a.created_at_ms ||
    b.operation_id.localeCompare(a.operation_id)
  );
}

/** The timeline is bounded by the HTTP history limit. Independently queried
 * unresolved rows remain visible even when they predate that window; prefer
 * their fresh projection and don't render a second copy from cached history. */
export function timelineRows(report: UpgradeOverview, filters: UpgradeFilters) {
  const unresolved = new Map(report.unresolved_operations.map((row) => [operationKey(row), row]));
  const matches = (row: OperationRow) => machineMatches(filters, row.machine_id);
  return {
    unresolved: [...unresolved.values()].filter(matches).sort(newestFirst),
    recent: (report.operations ?? [])
      .filter(
        (row) =>
          matches(row) &&
          !unresolved.has(operationKey(row)) &&
          (filters.status === "all" ||
            row.problem !== null ||
            operationAttention(row) ||
            row.phase === "authentication_pending"),
      )
      .sort(newestFirst),
  };
}

export interface WebBundleStatus {
  worker:
    | "checking"
    | "unsupported"
    | "uncontrolled"
    | "active"
    | "installing"
    | "waiting"
    | "unknown";
  loadedVersion?: string;
  availableVersion?: string;
  reloadMode: "automatic" | "manual";
  countdownSecs: number;
}
