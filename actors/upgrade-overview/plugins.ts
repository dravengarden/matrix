import type {
  T_Plan,
  T_Admission,
  T_Drift,
  T_Installation,
  T_Release,
  T_Fact,
  T_MachineFact,
  T_Fence,
  T_Plugin,
} from "./contract.generated.ts";

// Rust orders valid UTF-8 by scalar value, not UTF-16 code units.
export function compare(a: string, b: string): number {
  if (a === b) return 0;
  const right = b[Symbol.iterator]();
  for (const c of a) {
    const next = right.next();
    if (next.done === true) return 1;
    if (c !== next.value) return (c.codePointAt(0) ?? 0) - (next.value.codePointAt(0) ?? 0);
  }
  return -1;
}

function part(value: string | undefined): bigint {
  if (value === undefined || !/^\+?[0-9]+$/.test(value)) return 0n;
  const digits = value.replace(/^\+?0*/, "");
  if (digits.length > 20) return 0n;
  const n = BigInt(digits);
  return n > 18446744073709551615n ? 0n : n;
}

function version(a: string, b: string): number {
  const left = a.split("."),
    right = b.split(".");
  for (let i = 0; i < Math.max(left.length, right.length); i++) {
    const x = part(left[i]),
      y = part(right[i]);
    if (x !== y) return x > y ? 1 : -1;
  }
  return 0;
}

export function drift(
  state: T_Installation | undefined,
  plan: T_Plan,
  admission: T_Admission,
  leases: number,
  installed: string,
  digest: string,
  target: string | undefined,
  artifact: string | null | undefined,
): T_Drift {
  if (state !== undefined && state !== "active" && state !== "missing") return state;
  switch (plan) {
    case "upgrade":
    case "install":
      if (admission === "no_target") return "no_admission_target";
      if (admission === "incompatible") return "sdk_incompatible";
      if (leases > 0) return "draining_leases";
      return plan === "install" ? "missing_desired" : "update_available";
    case "remove":
      return "extra_undesired";
    case "ahead":
      return "ahead_of_catalog";
    case "leases":
      return "draining_leases";
    case "kept":
      return "unmanaged";
    case "no_platform":
      return "no_platform_release";
    case "none":
      if (
        state !== undefined &&
        target !== undefined &&
        version(installed, target) === 0 &&
        digest !== artifact
      )
        return "digest_mismatch";
      return state === undefined || state === "missing" ? "unmanaged" : "current";
  }
}

type PluginStatus = Pick<T_Plugin, "requires_reconciliation" | "drift_status">;
export function priority(p: PluginStatus): number {
  if (p.requires_reconciliation) return 4;
  switch (p.drift_status) {
    case "current":
      return 0;
    case "missing_desired":
    case "unmanaged":
    case "extra_undesired":
    case "update_available":
      return 1;
    case "draining_leases":
    case "installing":
    case "uninstalling":
      return 2;
    case "ahead_of_catalog":
    case "sdk_incompatible":
    case "no_admission_target":
    case "no_platform_release":
    case "digest_mismatch":
    case "failed":
    case "incompatible":
      return 3;
  }
}

function ready(r: T_Release): boolean {
  return r.ready && r.artifact_digest !== null && r.artifact_digest.length > 0;
}

function latest(entries: readonly T_Release[], machine?: T_MachineFact) {
  const found = new Map<string, T_Release>();
  for (const r of entries) {
    if (
      machine !== undefined &&
      (!ready(r) ||
        !r.supported_platforms.some(
          (p) => p.os === machine.platform && p.architecture === machine.architecture,
        ))
    )
      continue;
    const current = found.get(r.plugin_id);
    if (
      current === undefined ||
      (ready(r) !== ready(current)
        ? ready(r)
        : version(r.plugin_version, current.plugin_version) > 0)
    )
      found.set(r.plugin_id, r);
  }
  return found;
}

export function catalog(f: T_Fact): {
  readonly plugins: readonly import("./contract.generated.ts").T_CatalogPlugin[];
  readonly coverage: {
    readonly total: number;
    readonly ready: number;
    readonly expected: number;
    readonly covered: number;
    readonly missing_plugin_ids: readonly string[];
  };
} {
  const plugins = [...latest(f.catalog).values()]
    .sort((a, b) => compare(a.plugin_id, b.plugin_id))
    .map((r) => ({
      plugin_id: r.plugin_id,
      plugin_kind: r.plugin_kind,
      latest_ready_version: ready(r) ? r.plugin_version : null,
      latest_ready_digest: ready(r) ? r.artifact_digest : null,
      min_plugin_sdk: r.min_plugin_sdk,
      supported_platforms: r.supported_platforms,
    }));
  const missing = f.enabled
    .filter(
      (m) =>
        !f.catalog.some(
          (r) =>
            r.plugin_id === m.id &&
            r.plugin_version === m.version &&
            r.publisher === m.publisher &&
            ready(r),
        ),
    )
    .map((m) => m.id)
    .sort(compare);
  return {
    plugins,
    coverage: {
      total: plugins.length,
      ready: plugins.filter((r) => r.latest_ready_version !== null).length,
      expected: f.enabled.length,
      covered: f.enabled.length - missing.length,
      missing_plugin_ids: missing,
    },
  };
}

export type Plugin = Omit<
  T_Plugin,
  | "active_session_leases"
  | "generation_digest"
  | "rollback_generation_digest"
  | "latest_ready_digest"
> & {
  readonly active_session_leases: number;
  readonly generation_digest?: string;
  readonly rollback_generation_digest?: string;
  readonly latest_ready_digest?: string;
};
export function plugins(
  m: T_MachineFact,
  entries: readonly T_Release[],
  fences: readonly T_Fence[],
): readonly Plugin[] {
  const targets = latest(entries, m);
  const ids = new Set([...m.plugins.map((p) => p.plugin_id), ...(m.declared ?? [])]);
  const byId = new Map(fences.map((f) => [f.plugin_id, f.state]));
  const all = new Set([...ids, ...byId.keys()]);
  return [...all]
    .map((id): Plugin => {
      const inv = m.plugins.find((p) => p.plugin_id === id);
      const obs = m.observations.find((o) => o.plugin_id === id);
      const fence = byId.get(id);
      const target = ids.has(id) ? targets.get(id) : undefined;
      const kind = ids.has(id)
        ? (inv?.plugin_kind ?? entries.find((e) => e.plugin_id === id)?.plugin_kind)
        : undefined;
      const leases = inv?.active_session_leases ?? 0;
      const status = ids.has(id)
        ? drift(
            inv?.state,
            obs?.plan ?? "none",
            obs?.admission ?? "no_target",
            leases,
            inv?.plugin_version ?? "",
            inv?.generation_digest ?? "",
            target?.plugin_version,
            target?.artifact_digest,
          )
        : "unmanaged";
      return {
        plugin_id: id,
        ...(kind === undefined ? {} : { plugin_kind: kind }),
        ...(m.declared === null || !ids.has(id) ? {} : { desired: m.declared.includes(id) }),
        state: inv?.state ?? "missing",
        ...(inv === undefined || inv.state === "missing"
          ? {}
          : { installed_version: inv.plugin_version, generation_digest: inv.generation_digest }),
        ...(inv?.rollback_generation_digest === undefined
          ? {}
          : { rollback_generation_digest: inv.rollback_generation_digest }),
        ...(target === undefined || target.artifact_digest === null
          ? {}
          : {
              latest_ready_version: target.plugin_version,
              latest_ready_digest: target.artifact_digest,
              ...(target.min_plugin_sdk === null ? {} : { min_plugin_sdk: target.min_plugin_sdk }),
            }),
        active_session_leases: leases,
        drift_status: fence === "installing" || fence === "uninstalling" ? fence : status,
        requires_reconciliation: fence === "needs_reconcile",
      };
    })
    .sort((a, b) =>
      priority(b) === priority(a) ? compare(a.plugin_id, b.plugin_id) : priority(b) - priority(a),
    );
}
