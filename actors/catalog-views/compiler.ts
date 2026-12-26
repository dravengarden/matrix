import { digest } from "./digest.ts";
import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Compile,
  type T_Files,
} from "./contract.generated.ts";
import { canonical, object, parse, sensitive, text, type ObjectValue } from "./json.ts";
import { keyParts, layout, strings, valid, type Document } from "./schema.ts";

function names() {
  return new Set<string>();
}

type Resource = {
  readonly key: string;
  readonly doc: Document;
  readonly sibling: string | undefined;
  readonly revision: string;
};

function candidate(files: T_Files): readonly Resource[] | Refusal {
  const paths = new Map<string, string>();
  const keys = new Set<string>();
  let remaining = 2 * 1024 * 1024;
  for (const file of files) {
    const slash = file.path.lastIndexOf("/");
    const key = file.path.slice(0, slash);
    const name = file.path.slice(slash + 1);
    const parts = keyParts(key);
    if (slash < 0 || parts === undefined || paths.has(file.path)) return new Refusal();
    const spec = layout(parts[0]);
    if (spec === undefined || !spec.includes(name)) return new Refusal();
    const bytes = new TextEncoder().encode(file.text).length;
    const limit = name === "SKILL.md" ? 65536 : name.endsWith(".md") ? 16384 : remaining;
    remaining -= bytes;
    if (bytes > limit || remaining < 0 || !text(file.text)) return new Refusal();
    paths.set(file.path, file.text);
    keys.add(key);
  }
  const result = new Map<string, Resource>();
  for (const key of [...keys].sort()) {
    const parts = keyParts(key);
    if (parts === undefined) return new Refusal();
    const [kind, id] = parts;
    const spec = layout(kind);
    if (spec === undefined) return new Refusal();
    const source = paths.get(key + "/" + spec[0]);
    if (source === undefined) return new Refusal();
    const doc = parse(source);
    if (!valid(kind, id, doc)) return new Refusal();
    const sibling = spec[1] === undefined ? undefined : paths.get(key + "/" + spec[1]);
    if (
      (spec[1] !== undefined && sibling === undefined) ||
      (sibling !== undefined && (sibling.trimStart().startsWith("---") || sensitive(sibling)))
    )
      return new Refusal();
    const sideHash = sibling === undefined ? null : digest(sibling);
    const revision = digest(canonical([doc, sideHash]));
    result.set(key, { key, doc, sibling, revision });
  }
  return [...result.values()];
}

// Count unresolved internal dependencies. A current, unchanged candidate
// already has its references resolved, just as in the Rust compiler.
function resolved(resources: readonly Resource[], current: ReadonlyMap<string, string>): boolean {
  const internal = new Set(resources.map((r) => r.key));
  const waiting = new Map<string, number>();
  const dependents = new Map<string, ReturnType<typeof names>>();
  const ready = new Set<string>();
  for (const r of resources) {
    if (r.sibling !== undefined) return false;
    if (current.get(r.key) === r.revision) {
      ready.add(r.key);
      continue;
    }
    const deps = new Set(r.doc.dependencies);
    if (deps.size !== (r.doc.dependencies?.length ?? 0)) return false;
    const agents = r.doc.fields["agent_ids"];
    if (
      r.doc.kind === "routes" &&
      (!strings(agents) || agents.some((id) => !deps.has("agents/" + id)))
    )
      return false;
    let count = 0;
    for (const dep of deps) {
      if (keyParts(dep) === undefined) return false;
      if (!internal.has(dep)) {
        if (!current.has(dep)) return false;
        continue;
      }
      const next = dependents.get(dep) ?? new Set<string>();
      next.add(r.key);
      dependents.set(dep, next);
      count++;
    }
    if (count === 0) ready.add(r.key);
    else waiting.set(r.key, count);
  }
  for (const key of ready) {
    for (const child of dependents.get(key) ?? []) {
      const count = (waiting.get(child) ?? 0) - 1;
      waiting.set(child, count);
      if (count === 0) ready.add(child);
    }
  }
  return ready.size === resources.length;
}

function semantic(r: Resource, previous: ObjectValue | undefined, affected: readonly string[]) {
  const changes = new Map<string, { readonly before: string; readonly after: string }>();
  const fields = r.doc.fields;
  const merged = new Map(Object.entries(previous ?? {}));
  for (const [field, value] of Object.entries(fields)) {
    const before = merged.get(field);
    const after =
      r.doc.kind === "defaults" && object(before) && object(value)
        ? { ...before, ...value }
        : value;
    if (!merged.has(field) || canonical(before) !== canonical(after)) {
      changes.set(field, { before: canonical(before), after: canonical(after) });
      merged.set(field, after);
    }
  }
  if (r.doc.kind === "project-environments") {
    for (const [field, before] of merged) {
      if (!Object.hasOwn(fields, field)) {
        changes.set(field, { before: canonical(before), after: "null" });
        merged.delete(field);
      }
    }
  }
  if (changes.size === 0) return undefined;
  const deletion = fields["delete"] === true;
  return {
    key: r.key,
    action: deletion ? "delete" : previous === undefined ? "add" : "edit",
    changes: [...changes.keys()].sort().map((field) => ({ field, ...changes.get(field) })),
    affected,
    dependencies: r.doc.dependencies ?? null,
    effective_revision: deletion ? null : digest(canonical(Object.fromEntries(merged))),
  };
}

export function compile(input: T_Compile): T_Answer | Refusal {
  const resources = candidate(input.files);
  if (resources instanceof Refusal) return resources;
  const current = new Map<string, string>();
  for (const row of input.current) {
    if (keyParts(row.key) === undefined || current.has(row.key)) return new Refusal();
    current.set(row.key, row.revision);
  }
  const previous = new Map<string, ObjectValue>();
  const uses = new Map<string, ReturnType<typeof names>>();
  for (const row of input.originals) {
    const fields = parse(row.fields);
    if (
      keyParts(row.key) === undefined ||
      previous.has(row.key) ||
      !object(fields) ||
      fields instanceof Refusal
    )
      return new Refusal();
    previous.set(row.key, fields);
    for (const dependency of row.dependencies) {
      const refs = uses.get(dependency) ?? new Set<string>();
      refs.add(row.key);
      uses.set(dependency, refs);
    }
  }
  const revisions = resources.map(({ key, revision, doc, sibling }) => {
    if (doc.kind !== "skills" || sibling === undefined) return { key, revision };
    const header =
      "---\nname: " +
      canonical(doc.id) +
      "\ndescription: " +
      canonical(doc.fields["description"]) +
      "\n---\n";
    return { key, revision, runtime_skill: header + sibling };
  });
  const impact = [];
  if (input.mode === "preview") {
    if (!resolved(resources, current)) return new Refusal();
    for (const r of resources) {
      if (current.get(r.key) === r.revision) continue;
      const affected = [...(uses.get(r.key) ?? [])].sort();
      const old = previous.get(r.key);
      if (r.doc.fields["delete"] === true && (old === undefined || affected.length > 0))
        return new Refusal();
      const diff = semantic(r, old, affected);
      if (diff !== undefined) impact.push(diff);
    }
  }
  return decodeAnswer({ tag: "compile", revisions, impact });
}
