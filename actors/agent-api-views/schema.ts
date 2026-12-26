import type { T_Kind, T_Query } from "./contract.generated";

export const index: readonly string[] = ["ref", "kind", "name", "summary", "state", "rev"];
export function bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

const shapes: Readonly<Record<string, Readonly<Record<string, string>>>> = {
  placement: {
    agent_mode: "string",
    hosts_projects: "boolean",
    required_filters: "object",
    preferences: "object[]",
    site_roles: "object",
    evidence_freshness: "object",
    profile: "object|null",
  },
  eligibility: {
    state: "string",
    selectable: "boolean",
    reasons: "string[]",
    unmet_gates: "string[]",
    manual_only: "boolean",
    tool_only: "boolean",
    live_facts: "object",
  },
  budget: {
    applicable_limits: "object",
    settled: "number",
    reserved: "number",
    unknown: "number",
    remaining: "number",
    pools: "object[]",
    admission_counts: "object",
    live_cutover_enabled: "boolean",
  },
  projects: {
    id: "string",
    machine: "string",
  },
  quota_pools: {
    ids: "string[]",
    more: "boolean",
  },
  bindings: {
    agent: "string",
    revision: "number",
  },
  usage: {
    sessions: "number",
    bindings: "number",
  },
  stream: {
    position: "number",
    status: "string",
  },
  workspaceEnvironment: {
    document: "string|null, edit with admission.profile_plan kind project_environment",
    revision: "number|null",
    profile: "standard|heavy-build|host-admin",
    toolchain: "{kind:auto|host}",
    access: "string[], names the Machine grants to an isolated session",
    write: "string[], further directories an isolated session may change",
    limits: "{memory_mib,cpu_weight,tasks_max}, requested; the Machine may lower them",
    overridden: "string[]",
    writable: "boolean",
    access_writable: "boolean, for host-admin, access and write",
  },
  environment: {
    covered: "boolean",
    reason: "string",
    profile: "standard|heavy-build|host-admin",
    toolchain: "{kind:host|nix,state:pending|ready|active|failed|stale,reason,dropped}",
    overridden: "string[]",
    limits_enforced: "boolean",
    limits: "{memory_mib,cpu_weight,tasks_max}",
    memory_peak_mib: "number",
    out_of_memory_kills: "number",
    outside_limits: "string[]",
    isolated: "boolean, whether only listed paths can be changed",
    access: "string[], granted names",
    write: "string[], the project's own further directories; write_total when shortened",
    machine_writable: "number, caches the Machine keeps writable",
    security_boundary: "boolean, false: isolation stops accidents only",
  },
};
function title(name: string): string {
  return name.charAt(0).toUpperCase() + name.slice(1);
}

function stubs(k: T_Kind): string {
  const n = title(k.name);
  const fields = k.facts.map((f) => f.name + "?:" + f.type).join(";");
  const paths = [...index, ...k.facts.map((f) => "facts." + f.name)]
    .map((x) => "'" + x + "'")
    .join("|");
  const expand = k.links
    .map(
      (l) =>
        l.name +
        "?:{select:" +
        title(l.name) +
        "Select[],take:" +
        Array.from({ length: Math.min(l.take, 32) }, (_, i) => i + 1).join("|") +
        "}",
    )
    .join(";");
  const expanded = k.links.map((l) => l.name + "?:" + title(l.name) + "Card[]").join(";");
  const prop = expanded === "" ? "" : ",expand?:{" + expanded + "}";
  const link =
    expand === ""
      ? ""
      : "&{link?:{rel:keyof " + n + "Expand,where:{[P in keyof " + n + "Index]?:Predicate}}}";
  return (
    "type " +
    n +
    "Index={" +
    index.map((x) => x + ":string").join(";") +
    "}\n" +
    "type " +
    n +
    "Card=" +
    n +
    "Index&{api_rev:'matrix.card.v1',view_rev:string,live_rev?:string,facts:{" +
    fields +
    "},links:string[],facets:object,actions:string[]" +
    prop +
    "}\n" +
    "type " +
    n +
    "Where={[P in keyof " +
    n +
    "Index]?:Predicate}" +
    link +
    "\n" +
    "type " +
    n +
    "Select=" +
    paths +
    "\ntype " +
    n +
    "Expand={" +
    expand +
    "}\n"
  );
}

export function facets(k: T_Kind): readonly string[] {
  return [
    ...new Set([...k.facets, ...k.sections.flatMap((s) => s.name.split(".").slice(1, 2))]),
  ].sort();
}

function section(k: T_Kind, facet: string) {
  return k.sections.flatMap((s) => {
    const [, group, ...rest] = s.name.split(".");
    const path = rest.join(".");
    return rest.length > 0 &&
      (group === facet || (facet === "declared_budgets" && path.includes("budget")))
      ? [{ path, type: s.type, activation: s.activation }]
      : [];
  });
}
export function leaf(k: T_Kind, f: string, path: string): boolean {
  if (f === "environment")
    return [
      "covered",
      "reason",
      "profile",
      "toolchain",
      "limits_enforced",
      "limits",
      "memory_peak_mib",
      "out_of_memory_kills",
      "outside_limits",
      "isolated",
      "security_boundary",
      "overridden",
      "document",
      "revision",
      "writable",
    ].includes(path);
  if (Object.hasOwn(shapes, f)) return Object.hasOwn(shapes[f] ?? {}, path);
  const dot = path.lastIndexOf(".");
  const attr = path.slice(dot + 1);
  return (
    dot > 0 &&
    (attr === "effective" ||
      attr === "activation" ||
      (k.name === "service" && attr === "persisted") ||
      (k.name === "machine" && ["declared", "observed_at_ms"].includes(attr))) &&
    section(k, f).some((s) => s.path === path.slice(0, dot))
  );
}

// Assemble the declaration in key order, including nested configuration paths.
type Tree = string | ReadonlyMap<string, Tree>;
function treeFor(k: T_Kind, f: string | undefined): Tree {
  const tree = new Map<string, Tree>();
  if (f === undefined) {
    for (const key of index) tree.set(key, "string");
    if (k.facts.length > 0) tree.set("facts", new Map(k.facts.map((x) => [x.name, x.type])));
    return tree;
  }
  const name = f === "environment" && k.name === "workspace" ? "workspaceEnvironment" : f;
  if (Object.hasOwn(shapes, name)) {
    for (const [key, value] of Object.entries(shapes[name] ?? {})) tree.set(key, value);
    if (f === "placement" && k.name !== "workspace") {
      tree.delete("agent_mode");
      tree.delete("hosts_projects");
    }
    return tree;
  }
  for (const field of section(k, f)) {
    let parent = tree;
    const parts = field.path.split(".");
    for (const part of parts.slice(0, -1)) {
      const current = parent.get(part);
      const child = new Map<string, Tree>(typeof current === "string" ? undefined : current);
      parent.set(part, child);
      parent = child;
    }
    parent.set(
      parts.at(-1) ?? "",
      new Map([
        ["activation", field.activation ?? ""],
        ["type", field.type],
      ]),
    );
  }
  return tree;
}
function display(tree: Tree): string {
  if (typeof tree === "string") return JSON.stringify(tree);
  return (
    "{" +
    [...tree.keys()]
      .sort()
      .map((key) => JSON.stringify(key) + ":" + display(tree.get(key) ?? ""))
      .join(",") +
    "}"
  );
}
export function describe(k: T_Kind, q: T_Query): unknown {
  const f = q.facet;
  let tree = treeFor(k, f);
  let text: string;
  let cap = 1536;
  if (q.pointer !== undefined) {
    if (q.pointer !== "" && !q.pointer.startsWith("/")) return { error: "unknown_field" };
    for (const part of q.pointer.split("/").slice(1)) {
      const child: Tree | undefined =
        typeof tree === "string"
          ? undefined
          : tree.get(part.replaceAll("~1", "/").replaceAll("~0", "~"));
      if (child === undefined) return { error: "unknown_field" };
      tree = child;
    }
    text = display(tree);
    cap = 512;
  } else if (f !== undefined) {
    const observation =
      k.name === "machine"
        ? "; Hello snapshot: declared, effective (CLI capacity), observed_at_ms"
        : "";
    text =
      "type " +
      title(k.name) +
      "Facet=" +
      display(tree) +
      "\n// " +
      f +
      " take 1..32, 8192 bytes" +
      observation;
    cap = 2048;
  } else {
    const sources = ["agent", "route"].includes(k.name)
      ? "live accepted main proposal/<name> commit:<oid>"
      : "live";
    text =
      stubs(k) +
      "// facets " +
      facets(k).join(" ") +
      "\n// sources " +
      sources +
      "\n// limits take 8/32, bulk 8, leaves 32, expand 1 hop, 8192 bytes";
  }
  return bytes(text) > cap ? { error: "query_too_expensive" } : { text };
}
