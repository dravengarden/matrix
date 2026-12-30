import { machineName } from "./names.ts";
import type { T_SettingsSnapshot } from "../crates/service/account/contract.generated.ts";

// Only the new release path installs programs. There is no legacy plugin
// catalog, reconciliation queue or ACP generation selector in this service.
export function upgrades(snapshot: T_SettingsSnapshot, now: number, choice?: unknown): Response {
  if (snapshot.about === undefined || snapshot.machines === undefined) throw new Error("Missing release evidence");
  const [version, digest] = snapshot.about.split(" ");
  if (version === undefined || version.length === 0 || digest === undefined || !/^[0-9a-f]{64}$/.test(digest)) throw new Error("Invalid release");
  const drift = {
    plugins_outdated: 0, plugins_missing: 0, plugins_extra: 0, components_attention: 0,
    blocked: 0, draining: 0, requires_reconciliation: 0,
  };
  const machines = snapshot.machines.map(m => ({
    id: m.machine, display_name: machineName(choice, m.machine), connected: m.connected, local: false,
    platform: "Not reported", architecture: "Not reported",
    status: m.connected ? "connected" : "offline", active_sessions: m.used,
    plugin_lifecycle: "manual", active_acp_generation: m.generation ?? null, plugin_sdk: null,
    summary: drift, plugins: [],
    components: m.version === undefined ? [] : [{
      id: { kind: "machine_host" }, version: m.version, active_leases: m.used,
      state: "active", attention: false, generation: "", digest: "",
    }],
  }));
  return Response.json({
    schema: "cowboy.upgrade-overview/v1", generated_at_ms: now,
    service: {
      controller_version: version, component_release: "Service sha256:" + digest,
      convergence_freeze: { frozen: false, reason: null, frozen_at_ms: null },
      desired_manifest_errors: { components: null, plugins: null },
      catalog_coverage: { total: 0, ready: 0, expected: 0, covered: 0, missing_plugin_ids: [] },
    },
    machines, summary: { ...drift, machines_total: machines.length,
      machines_online: machines.filter(m => m.connected).length,
      operations_attention: 0, unresolved_operations: 0, trailing_sessions: 0 },
    catalog_plugins: [], operations: [], unresolved_operations: [],
    trailing_sessions: { total: 0, busy: 0, idle: 0, exited: 0, other: 0, when_idle: 0, items: [] },
    truncated: false,
    omitted: { plugins: 0, components: 0, operations: 0, trailing_sessions: 0, machines: 0, catalog_plugins: 0 },
  });
}
