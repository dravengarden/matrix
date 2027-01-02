// Adapted from contract/ir.ts at 68e580ad7ad79c634f211474a3e522253b27a265.
// Every edge is a name within one namespace. Never expand references into a tree.
export type Field = {
  readonly name: string;
  readonly type: string;
  readonly optional: boolean;
};

export type Shape =
  | { readonly kind: "json"; readonly max: number }
  | { readonly kind: "text"; readonly max: number; readonly nonblank?: boolean; readonly secret?: boolean }
  | { readonly kind: "token"; readonly max: number; readonly first: string; readonly rest: string }
  | { readonly kind: "int"; readonly min: number; readonly max: number }
  | { readonly kind: "bool" | "int64" | "finite" }
  | { readonly kind: "const"; readonly value: string }
  | { readonly kind: "enum"; readonly values: readonly string[] }
  | { readonly kind: "ref" | "nullable"; readonly item: string }
  | { readonly kind: "list" | "map"; readonly item: string; readonly max: number }
  | { readonly kind: "object"; readonly fields: readonly Field[] }
  | { readonly kind: "union"; readonly variants: readonly string[] };

export interface Descriptor {
  readonly version: 1;
  readonly namespace: string;
  readonly types: Readonly<Record<string, Shape>>;
}

export function check(ok: boolean, why: string): asserts ok {
  if (!ok) throw new Error(why);
}

export function identifier(name: string): string {
  check(
    /^[A-Za-z][A-Za-z0-9_]*$/.test(name) && !Object.hasOwn(Object.prototype, name),
    "invalid name: " + name,
  );
  return name;
}

export function variant(types: Descriptor["types"], name: string): string {
  const obj = types[name];
  check(obj?.kind === "object", "variant must be an object");
  const tag = obj.fields[0];
  check(tag?.name === "tag" && !tag.optional, "tag must come first");
  const value = types[tag.type];
  check(value?.kind === "const", "expected a literal tag");
  return value.value;
}

// A union may start with one string enum alongside tagged objects.
// Their wire shapes are disjoint and no state may have two encodings.
export function unionParts(types: Descriptor["types"], variants: readonly string[]): {
  readonly strings: string | undefined;
  readonly objects: readonly string[];
} {
  const first = variants[0];
  if (first !== undefined && types[first]?.kind === "enum")
    return { strings: first, objects: variants.slice(1) };
  return { strings: undefined, objects: variants };
}

export function validate(d: Descriptor): void {
  const names = Object.keys(d.types);
  check(names.length <= 1024, "too many types");
  const root = d.types["Contract"];
  check(root?.kind === "object" && root.fields.length > 0, "missing Contract");
  for (const f of root.fields) {
    check(!f.optional && ["state", "command", "effects"].includes(f.name), "unknown entry point");
  }
  let nodes = names.length;
  const fractions = new Set<string>();
  const depth = new Map<string, number>();
  function visit(name: string, level: number): number {
    check(level <= 24, "too deep");
    const cached = depth.get(name);
    if (cached !== undefined) {
      check(cached > 0, "cyclic contract");
      return cached;
    }
    depth.set(name, 0);
    const t = d.types[identifier(name)];
    check(t !== undefined, "unknown type: " + name);
    if ("max" in t) {
      check(
        Number.isSafeInteger(t.max) && t.max >= (t.kind === "int" ? t.min : 0),
        "invalid maximum",
      );
    }
    let children: readonly string[] = [];
    switch (t.kind) {
      case "token":
        check(
          t.max > 0 && /^[!-~]+$/.test(t.first) && /^[!-~]+$/.test(t.rest),
          "invalid ASCII alphabet",
        );
        break;
      case "int":
        check(Number.isSafeInteger(t.min), "invalid minimum");
        break;
      case "list":
      case "map":
      case "nullable":
      case "ref":
        children = [t.item];
        break;
      case "object":
        check(
          t.fields.length <= 256 &&
            new Set(t.fields.map((f) => identifier(f.name))).size === t.fields.length,
          "invalid fields",
        );
        children = t.fields.map((f) => f.type);
        break;
      case "union": {
        const { strings, objects } = unionParts(d.types, t.variants);
        const plain = strings === undefined ? undefined : d.types[strings];
        const tags = objects.map((v) => variant(d.types, v));
        if (plain?.kind === "enum") tags.push(...plain.values);
        check(objects.length > 0 && new Set(tags).size === tags.length, "invalid tags");
        children = t.variants;
        break;
      }
      case "enum":
        nodes += t.values.length;
        check(t.values.length > 0 && new Set(t.values).size === t.values.length, "invalid enum");
        break;
      case "finite":
        fractions.add(name);
        break;
      case "json":
      case "text":
      case "bool":
      case "int64":
      case "const":
        break;
    }
    nodes += children.length;
    check(nodes <= 8192, "too many nodes");
    let size = 1;
    for (const child of children) size = Math.max(size, 1 + visit(child, level + 1));
    if (children.some((child) => fractions.has(child))) fractions.add(name);
    check(size <= 24, "too deep");
    depth.set(name, size);
    return size;
  }
  // Traverse the input graph first so a shared alias cannot smuggle
  // fractions into a command, stored state or effect.
  visit("Contract", 1);
  check(fractions.size === 0, "finite numbers require a view answer");
  if (names.includes("Answer")) visit("Answer", 1);
  const inAnswer = new Set(depth.keys());
  for (const name of names) visit(name, 1);
  if (fractions.size > 0) {
    check(
      root.fields.length === 1 &&
        root.fields[0]?.name === "command" &&
        root.fields[0].type === "Command" &&
        fractions.has("Answer") &&
        [...fractions].every((id) => inAnswer.has(id)),
      "finite numbers require a view answer",
    );
  }
  check(new TextEncoder().encode(JSON.stringify(d)).length <= 262144, "descriptor too large");
}
