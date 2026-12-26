import { environment, placement, policy, projectFields } from "./profiles.ts";
import { list, object, type ObjectValue } from "./json.ts";

const layouts: ReadonlyMap<string, readonly [string, string?]> = new Map([
  ["skills", ["skill.json", "SKILL.md"]],
  ["automations", ["automation.json", "intent.md"]],
  ["overlays", ["overlay.json", "instructions.md"]],
  ["resources", ["resource.json"]],
  ["agents", ["agent.json"]],
  ["routes", ["route.json"]],
  ["preferences", ["preference.json"]],
  ["notifications", ["notification.json"]],
  ["defaults", ["default.json"]],
  ["placement-profiles", ["placement-profile.json"]],
  ["call-policies", ["call-policy.json"]],
  ["environment-profiles", ["environment-profile.json"]],
  ["project-environments", ["project-environment.json"]],
]);

export function layout(kind: string): readonly [string, string?] | undefined {
  return layouts.get(kind);
}
export function keyParts(key: string): readonly [string, string] | undefined {
  const parts = key.split("/");
  const [kind, id] = parts;
  if (
    parts.length !== 2 ||
    kind === undefined ||
    !layouts.has(kind) ||
    id === undefined ||
    id.length > 64 ||
    !/^[a-z0-9]+(-[a-z0-9]+)*$/.test(id)
  )
    return undefined;
  return [kind, id];
}
export function strings(v: unknown): v is readonly string[] {
  return list(v) && v.every((s) => typeof s === "string");
}
function allowed(fields: ObjectValue, keys: readonly string[]): boolean {
  return Object.keys(fields).every((k) => keys.includes(k));
}
function positive(v: unknown): v is number {
  return typeof v === "number" && Number.isSafeInteger(v) && v > 0;
}
function definition(v: unknown): boolean {
  if (!object(v) || Object.keys(v).length !== 1) return false;
  return Object.entries(v).every(([k, value]) =>
    ["catalog_ref", "mcp_ref"].includes(k)
      ? typeof value === "string"
      : ["profile", "defaults", "skill", "mcp", "explicit"].includes(k) && object(value),
  );
}
function agent(k: string, v: unknown): boolean {
  switch (k) {
    case "name":
      return typeof v === "string";
    case "model":
    case "effort":
      return v === null || typeof v === "string";
    case "concurrency":
      return positive(v);
    case "tools":
    case "skills":
    case "mcp_bindings":
      return strings(v);
    case "bindings":
      return (
        list(v) &&
        v.length > 0 &&
        v.every((pin) => {
          if (
            !object(pin) ||
            !allowed(pin, ["selection", "definition"]) ||
            !definition(pin["definition"])
          )
            return false;
          const s = pin["selection"];
          return (
            object(s) &&
            allowed(s, ["id", "revision", "constraints"]) &&
            typeof s["id"] === "string" &&
            positive(s["revision"])
          );
        })
      );
    default:
      return false;
  }
}
function defaults(k: string, v: unknown): boolean {
  if (!["turn_budget", "review_effort", "agent_tools"].includes(k)) return false;
  if (v === null) return true;
  if (k === "turn_budget") return positive(v) && v <= 256;
  if (!object(v) || Object.keys(v).length === 0) return false;
  return Object.entries(v).every(([name, value]) => {
    if (k === "review_effort")
      return (
        ["gpt_effort", "claude_effort"].includes(name) && (value === "standard" || value === "max")
      );
    if (name === "max_concurrent") return value === 0 || positive(value);
    return (
      ["enabled", "memory_tools", "memory_recall", "images", "self_images"].includes(name) &&
      typeof value === "boolean"
    );
  });
}
function preference(scope: string, k: string, v: unknown): boolean {
  switch (scope) {
    case "about": {
      if (
        !["usage_order", "machine_order", "usage_windows", "usage_top_bar_hidden"].includes(k) ||
        !strings(v) ||
        v.length > 256 ||
        new Set(v).size !== v.length ||
        !v.every((id) => /^[A-Za-z0-9_.:-]{1,128}$/.test(id))
      )
        return false;
      if (k !== "usage_windows") return true;
      return (
        v.every((id) => /^idn-[0-9a-hjkmnp-tv-z]{8}::[^:]+::(5h::W|W::5h)$/.test(id)) &&
        new Set(v.map((id) => id.split("::")[0])).size === v.length
      );
    }
    case "trash":
      return k === "retention_days" && positive(v) && v <= 365;
    case "skills":
      return ["delegation", "review"].includes(k) && object(v);
    case "context-rollover":
      return k === "enabled"
        ? typeof v === "boolean"
        : k === "min_context_tokens"
          ? positive(v) && v >= 8000 && v <= 2000000
          : k === "idle_minutes" &&
            object(v) &&
            Object.keys(v).length <= 64 &&
            Object.values(v).every((n) => n === null || (positive(n) && n <= 10080));
    case "doc-translation":
      return k === "enabled"
        ? typeof v === "boolean"
        : ["default_mode", "model", "provider", "reasoning_effort", "target_lang"].includes(k) &&
            (typeof v === "string" || v === null);
    default:
      return false;
  }
}

// The enforcing Rust readers check nested resource types, account and policy
// restrictions, P10 limits and live references before supplying a snapshot.
function validFields(kind: string, id: string, f: ObjectValue): boolean {
  const fields = Object.entries(f);
  if (fields.length === 0) return false;
  switch (kind) {
    case "skills":
    case "automations":
    case "overlays":
      return (
        fields.length === 1 &&
        typeof f["description"] === "string" &&
        f["description"].length > 0 &&
        new TextEncoder().encode(f["description"]).length <= 1024
      );
    case "resources":
      return (
        fields.length === 3 &&
        positive(f["revision"]) &&
        typeof f["archived"] === "boolean" &&
        definition(f["definition"])
      );
    case "agents":
      return f["delete"] === true ? fields.length === 1 : fields.every(([k, v]) => agent(k, v));
    case "routes":
      return (
        allowed(f, ["agent_ids", "overlay", "pin_heads"]) &&
        (!Object.hasOwn(f, "pin_heads") || f["pin_heads"] === true) &&
        strings(f["agent_ids"]) &&
        f["agent_ids"].length > 0
      );
    case "notifications":
      return (
        allowed(f, ["completed", "failed", "needs_attention"]) &&
        fields.every(([, v]) => typeof v === "boolean")
      );
    case "preferences":
      return fields.every(([k, v]) => preference(id, k, v));
    case "defaults":
      return fields.every(([k, v]) => defaults(k, v));
    case "project-environments":
      return projectFields(f);
    case "placement-profiles":
      return placement(f);
    case "environment-profiles":
      return environment(f);
    case "call-policies":
      return policy(f);
    default:
      return false;
  }
}

export type Document = {
  readonly kind: string;
  readonly id: string;
  readonly fields: ObjectValue;
  readonly dependencies?: readonly string[];
  readonly version: 1;
};
export function valid(kind: string, id: string, v: unknown): v is Document {
  return (
    object(v) &&
    allowed(v, ["version", "kind", "id", "fields", "dependencies"]) &&
    v["version"] === 1 &&
    v["kind"] === kind &&
    v["id"] === id &&
    (!Object.hasOwn(v, "dependencies") ||
      (kind !== "project-environments" && strings(v["dependencies"]))) &&
    object(v["fields"]) &&
    validFields(kind, id, v["fields"])
  );
}
