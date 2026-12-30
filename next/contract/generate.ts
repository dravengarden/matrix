// Adapted from contract/generate.ts at 68e580ad7ad79c634f211474a3e522253b27a265.
import { unionParts, validate, variant, type Descriptor, type Shape } from "./ir.ts";

const quote = (value: string): string => JSON.stringify(value);
const typeName = (name: string): string => "T_" + name;
const decode = (name: string): string => "decode" + name;

function typeOf(d: Descriptor, name: string, t: Shape): string {
  switch (t.kind) {
    case "text":
    case "token":
    case "finite":
    case "int":
      return (
        (t.kind === "int" || t.kind === "finite" ? "number" : "string") +
        " & { readonly [brand]: " +
        quote(d.namespace + "." + name) +
        " }"
      );
    case "json":
      return `null | boolean | number | string | readonly ${typeName(name)}[] | { readonly [key: string]: ${typeName(name)} }`;
    case "bool":
      return "boolean";
    case "int64":
      return "bigint";
    case "enum":
      return t.values.map(quote).join(" | ");
    case "const":
      return quote(t.value);
    case "nullable":
      return typeName(t.item) + " | null";
    case "ref":
      return typeName(t.item);
    case "list":
      return "readonly " + typeName(t.item) + "[]";
    case "map":
      return "Readonly<Record<string, " + typeName(t.item) + ">>";
    case "union":
      return t.variants.map(typeName).join(" | ");
    case "object":
      return (
        "{ " +
        t.fields
          .map((f) => "readonly " + f.name + (f.optional ? "?" : "") + ": " + typeName(f.type))
          .join("; ") +
        " }"
      );
  }
}

function guard(t: Shape): string | undefined {
  switch (t.kind) {
    case "finite":
      return `typeof raw === "number" && Number.isFinite(raw)`;
    case "int":
      return `typeof raw === "number" && Number.isSafeInteger(raw) && raw >= ${t.min} && raw <= ${t.max}`;
    case "text":
      return `typeof raw === "string" && raw.isWellFormed() && ${t.nonblank === true ? "/[^\\p{White_Space}]/u.test(raw) && " : ""}Array.from(raw).length <= ${t.max}`;
    case "token":
      return `typeof raw === "string" && raw.length > 0 && raw.length <= ${t.max} && ${quote(t.first)}.includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => ${quote(t.rest)}.includes(c))`;
    case "json":
    case "bool":
    case "int64":
    case "const":
    case "enum":
    case "ref":
    case "nullable":
    case "list":
    case "map":
    case "object":
    case "union":
      return undefined;
  }
}

/** Only a contract with receipts of the service has a reader that can be older. */
const answers = (d: Descriptor): boolean => Object.hasOwn(d.types, "Stored");

function objectBody(d: Descriptor, t: Extract<Shape, { kind: "object" }>): string {
  const lines = ["if (!record(raw)) return refusal;"];
  const names = t.fields.map((f) => quote(f.name));
  lines.push(
    `const keys: readonly string[] = [${names.join(", ")}];`,
    (answers(d) ? "if (!newer) " : "") +
      'for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);',
  );
  const result: string[] = [];
  for (const f of t.fields) {
    const key = quote(f.name);
    const local = "v_" + f.name;
    const read = decode(f.type) + "(raw[" + key + "])";
    const has = "Object.hasOwn(raw, " + key + ")";
    if (!f.optional) lines.push("if (!" + has + ") return new Refusal(" + key + ', "required");');
    lines.push(
      "const " + local + " = " + (f.optional ? has + " ? " + read + " : undefined" : read) + ";",
      "if (" + local + " instanceof Refusal) return " + local + ".at(" + key + ");",
    );
    const pair = f.name + ": " + local;
    result.push(f.optional ? "...(" + local + " === undefined ? {} : { " + pair + " })" : pair);
  }
  return lines.concat("return { " + result.join(", ") + " };").join("\n  ");
}

function body(d: Descriptor, t: Shape, name: string): string {
  switch (t.kind) {
    case "text":
    case "token":
    case "finite":
    case "int":
      return "return make" + name + "(raw);";
    case "json":
      return `let remaining = ${t.max};
  function valid(value: unknown, depth: number): value is ${typeName(name)} {
    if (depth > 32 || --remaining < 0) return false;
    if (value === null || typeof value === "boolean") return true;
    if (typeof value === "number") return Math.abs(value) <= Number.MAX_SAFE_INTEGER;
    if (typeof value === "string") {
      remaining -= value.length;
      return remaining >= 0 && value.isWellFormed();
    }
    if (array(value)) {
      for (const v of value) if (!valid(v, depth + 1)) return false;
      return true;
    }
    if (!record(value)) return false;
    for (const key of Object.keys(value)) {
      remaining -= key.length;
      if (!key.isWellFormed() || !valid(value[key], depth + 1)) return false;
    }
    return true;
  }
  return valid(raw, 0) && new TextEncoder().encode(JSON.stringify(raw)).length <= ${t.max} ? raw : refusal;`;
    case "bool":
      return 'return typeof raw === "boolean" ? raw : refusal;';
    case "int64":
      return `if (typeof raw !== "string" || raw.length > 20 || !/^(?:0|-?[1-9][0-9]*)$/.test(raw)) return refusal;
  const n = BigInt(raw);
  return n >= -9223372036854775808n && n <= 9223372036854775807n ? n : refusal;`;
    case "enum":
      return (
        "return " + t.values.map((v) => "raw === " + quote(v)).join(" || ") + " ? raw : new Refusal(\"\", " + quote(t.values.join(" | ")) + ", raw);"
      );
    case "const":
      return "return raw === " + quote(t.value) + " ? raw : refusal;";
    case "ref":
      return `return ${decode(t.item)}(raw);`;
    case "nullable":
      return `return raw === null ? null : ${decode(t.item)}(raw);`;
    case "list":
      return `if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > ${t.max}) return new Refusal("", "length <= ${t.max}", raw.length);
  const values = new Array<${typeName(t.item)}>();
  for (const item of raw) {
    const value = ${decode(t.item)}(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;`;
    case "map":
      return `if (!record(raw) || Object.keys(raw).length > ${t.max}) return refusal;
  const values: Record<string, ${typeName(t.item)}> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = ${decode(t.item)}(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;`;
    case "union": {
      const { strings, objects } = unionParts(d.types, t.variants);
      const prefix = strings === undefined ? "" : `if (typeof raw === "string") return ${decode(strings)}(raw);\n  `;
      return prefix + `if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
${objects.map((v) => "    case " + quote(variant(d.types, v)) + ": return " + decode(v) + "(raw);").join("\n")}
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }`;
    }
    case "object":
      return objectBody(d, t);
  }
}

function blocks(d: Descriptor): string[] {
  validate(d);
  const out = [
    `// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
  readonly field: string;
  readonly rule: string;
  readonly value: unknown;
  constructor(field: string = "", rule: string = "invalid type", value?: unknown) {
    this.field = field;
    this.rule = rule;
    this.value = value;
  }
  at(field: string): Refusal {
    return new Refusal(field + (this.field === "" ? "" : "." + this.field), this.rule, this.value);
  }
}
const refusal = new Refusal();
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}`,
  ];
  if (answers(d))
    out.push(`let newer = false;
/** Reads an answer of a service that can be newer than this page. A field that
 * only the newer one knows is left out; everything else is checked as always. */
export function fromService<T>(read: () => T): T {
  newer = true;
  try {
    return read();
  } finally {
    newer = false;
  }
}`);
  const entries = Object.entries(d.types);
  if (entries.some(([, t]) => t.kind === "list" || t.kind === "json"))
    out.push(
      "function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }",
    );
  if (entries.some(([, t]) => guard(t) !== undefined))
    out.push("declare const brand: unique symbol;");
  for (const [name, t] of entries) {
    const type = typeName(name);
    out.push(`export type ${type} = ${typeOf(d, name, t)};`);
    const condition = guard(t);
    if (condition !== undefined) {
      out.push(`export function is${name}(raw: unknown): raw is ${type} {
  return ${condition};
}
export function make${name}(raw: unknown): ${type} | Refusal {
  return is${name}(raw) ? raw : new Refusal("", ${quote(name)}, raw);
}`);
    }
    out.push(`export function ${decode(name)}(raw: unknown): ${type} | Refusal {
  ${body(d, t, name)}
}`);
  }
  return out;
}

export function generate(d: Descriptor): string {
  return blocks(d).join("\n\n") + "\n";
}

// Order dependencies before their users so each part only imports from
// the preceding part. Re-exporting it keeps one public module and one
// Refusal class for all entry points, including dynamic gate imports.
export function modules(d: Descriptor): ReadonlyMap<string, string> {
  const single = generate(d);
  const main = "contract.generated.ts";
  if (single.split("\n").length <= 800) return new Map([[main, single]]);
  const ordered = new Map<string, Shape>();
  function visit(name: string): void {
    const t = d.types[name];
    if (t === undefined || ordered.has(name)) return;
    if ("item" in t) visit(t.item);
    if ("fields" in t) for (const f of t.fields) visit(f.type);
    if ("variants" in t) for (const v of t.variants) visit(v);
    ordered.set(name, t);
  }
  for (const name of Object.keys(d.types)) visit(name);
  const source = blocks({ ...d, types: Object.fromEntries(ordered) });
  const files = new Map<string, string>();
  const start = source.findIndex((line) => line.startsWith("export type "));
  let part = source
    .slice(0, start)
    .join("\n\n")
    .replace("const refusal =", "export const refusal: Refusal =")
    .replace("function record(", "export function record(")
    .replace("function array(", "export function array(")
    .replace("let newer =", "export let newer =")
    .replace("declare const brand:", "export declare const brand:");
  const prior = new Set<string>();
  const local = new Set<string>();
  const imports = new Set<string>();
  function finish(path: string): void {
    const from = '"./contract.part' + files.size + '.generated.ts"';
    const header =
      files.size === 0
        ? ""
        : "// Generated from contract.tsp. Do not edit.\nexport * from " +
          from +
          ";\nimport { " +
          [...imports].join(", ") +
          " } from " +
          from +
          ";\n";
    files.set(path, header + part + "\n");
    for (const name of local) prior.add(name);
    local.clear();
    imports.clear();
    part = "";
  }
  let i = start;
  for (const [name, t] of ordered) {
    const end = i + (guard(t) === undefined ? 2 : 3);
    const block = source.slice(i, end).join("\n\n");
    i = end;
    if ((part + block).split("\n").length > 790)
      finish("contract.part" + (files.size + 1) + ".generated.ts");
    if (files.size > 0) {
      imports.add("Refusal");
      if (guard(t) !== undefined) imports.add("brand");
      if (t.kind === "object" || t.kind === "map" || t.kind === "union") imports.add("record");
      if (t.kind === "list" || t.kind === "json") imports.add("array");
      if (t.kind === "json") imports.add("record");
      if (block.includes(" refusal")) imports.add("refusal");
      if (block.includes("(!newer)")) imports.add("newer");
      const deps =
        "item" in t
          ? [t.item]
          : "fields" in t
            ? t.fields.map((f) => f.type)
            : "variants" in t
              ? t.variants
              : [];
      for (const dep of deps)
        if (prior.has(dep)) {
          imports.add("type " + typeName(dep));
          imports.add(decode(dep));
        }
    }
    local.add(name);
    part += "\n\n" + block;
  }
  finish(main);
  return files;
}
