import { list, object, type ObjectValue } from "./json.ts";

// Structural preview only. Rust resolves resources and compares concrete
// requirements with the current ceilings, even on an unchanged preview.
function keys(v: ObjectValue, fields: readonly string[]): boolean {
  return Object.keys(v).every((k) => fields.includes(k));
}
function integer(n: unknown, min = 0, max = Number.MAX_SAFE_INTEGER): boolean {
  return typeof n === "number" && Number.isSafeInteger(n) && n >= min && n <= max;
}
function names(v: unknown): boolean {
  return (
    list(v) &&
    new Set(v).size <= 128 &&
    v.every((s) => typeof s === "string" && /^[a-zA-Z0-9_.:/-]{1,128}$/.test(s))
  );
}
function enumeration(v: unknown, values: readonly string[]): boolean {
  return list(v) && v.every((s) => typeof s === "string" && values.includes(s));
}
function requirement(v: unknown): boolean {
  if (!object(v) || !keys(v, ["required", "preferred", "resources"])) return false;
  const required = v["required"],
    preferred = v["preferred"],
    resources = v["resources"];
  if (required !== undefined && required !== null && !names(required)) return false;
  if (
    preferred !== undefined &&
    (!list(preferred) ||
      preferred.length > 64 ||
      !preferred.every(
        (p) =>
          object(p) &&
          keys(p, ["enrollment", "weight"]) &&
          names([p["enrollment"]]) &&
          integer(p["weight"], 0, 100),
      ))
  )
    return false;
  return (
    resources === undefined ||
    (object(resources) &&
      keys(resources, ["cpu_millis", "memory_mib", "slots"]) &&
      Object.values(resources).every((n) => integer(n)))
  );
}
export function placement(f: ObjectValue): boolean {
  const d = f["descendants"];
  return (
    keys(f, ["runtime", "execution", "descendants"]) &&
    object(d) &&
    keys(d, ["runtime", "execution"]) &&
    [f["runtime"], f["execution"], d["runtime"], d["execution"]].every(requirement)
  );
}

function environmentEntry(v: unknown): boolean {
  if (v === null) return true;
  if (
    !object(v) ||
    !keys(v, ["classes", "drivers", "isolated", "mounts", "network", "mediated_egress"])
  )
    return false;
  const classes = v["classes"],
    drivers = v["drivers"],
    net = v["network"];
  return (
    list(classes) &&
    classes.length > 0 &&
    enumeration(classes, ["host_process", "host_confined", "guest_v_m", "isolate"]) &&
    list(drivers) &&
    drivers.length > 0 &&
    enumeration(drivers, ["systemd", "firecracker", "e2b", "cf_sandbox"]) &&
    typeof v["isolated"] === "boolean" &&
    typeof v["mediated_egress"] === "boolean" &&
    names(v["mounts"]) &&
    object(net) &&
    keys(net, ["allow", "deny", "require"]) &&
    (net["allow"] === undefined || net["allow"] === null || names(net["allow"])) &&
    (net["deny"] === undefined || names(net["deny"])) &&
    (net["require"] === undefined ||
      enumeration(net["require"], ["no_inet6_sockets", "no_public_ipv6", "static_ipv4"]))
  );
}

export function environment(f: ObjectValue): boolean {
  return keys(f, ["runtime", "execution"]) && Object.values(f).every(environmentEntry);
}
export function policy(f: ObjectValue): boolean {
  const sets = ["targets", "tiers", "risks", "efforts", "lineages", "offerings"];
  const limits = ["max_depth", "design_rounds", "implementation_rounds"];
  const percentages = ["defer_above_used_percent", "remaining_floor_percent"];
  const age = f["max_age_seconds"];
  return (
    keys(f, ["classes", ...sets, ...limits, ...percentages, "max_age_seconds"]) &&
    enumeration(f["classes"], [
      "interactive",
      "delegated",
      "automation",
      "fork",
      "managed",
      "workflow",
    ]) &&
    sets.every((k) => names(f[k])) &&
    limits.every((k) => integer(f[k], 0, 4294967295)) &&
    percentages.every((k) => f[k] === undefined || f[k] === null || integer(f[k], 0, 100)) &&
    (age === undefined || age === null || integer(age, 1, 900))
  );
}

function limits(v: unknown): boolean {
  if (v === undefined) return true;
  if (!object(v) || !keys(v, ["memory_mib", "cpu_weight", "tasks_max"])) return false;
  return Object.entries(v).every(
    ([k, n]) =>
      n === null ||
      (k === "memory_mib"
        ? integer(n, 1024, 1048576)
        : k === "cpu_weight"
          ? integer(n, 10, 10000)
          : integer(n, 128, 4194304)),
  );
}
function plain(s: unknown, max: number): s is string {
  return typeof s === "string" && !/\p{Cc}/u.test(s) && new TextEncoder().encode(s).length <= max;
}
export function projectFields(f: ObjectValue): boolean {
  const id = f["project"],
    access = f["access"],
    write = f["write"],
    env = f["env"];
  if (
    !keys(f, ["project", "profile", "toolchain", "resources", "env", "access", "write"]) ||
    !plain(id, 256) ||
    id.length === 0 ||
    id.trim() !== id ||
    !limits(f["resources"])
  )
    return false;
  if (
    f["profile"] !== undefined &&
    !enumeration([f["profile"]], ["standard", "heavy-build", "host-admin"])
  )
    return false;
  if (f["toolchain"] !== undefined && !enumeration([f["toolchain"]], ["auto", "host"]))
    return false;
  if (
    access !== undefined &&
    (!list(access) ||
      new Set(access).size > 16 ||
      !access.every((a) => typeof a === "string" && /^[a-z0-9-]{1,32}$/.test(a)))
  )
    return false;
  if (
    write !== undefined &&
    (!list(write) ||
      new Set(write).size > 16 ||
      !write.every(
        (p) =>
          plain(p, 512) &&
          p.startsWith("/") &&
          p
            .slice(1)
            .split("/")
            .every((part) => !["", ".", ".."].includes(part)),
      ))
  )
    return false;
  // Environment names are filtered by the host. Never accept raw secret values.
  return (
    env === undefined ||
    (object(env) &&
      Object.keys(env).length <= 32 &&
      Object.entries(env).every(
        ([key, value]) => /^[A-Z][A-Z0-9_]{0,63}$/.test(key) && plain(value, 4096),
      ))
  );
}
