import { validate, variant, type Descriptor, type Shape } from "./ir.ts";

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
      return `typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= ${t.max}`;
    case "token":
      return `typeof raw === "string" && raw.length > 0 && raw.length <= ${t.max} && ${quote(t.first)}.includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => ${quote(t.rest)}.includes(c))`;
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

function objectBody(t: Extract<Shape, { kind: "object" }>): string {
  const lines = ["if (!record(raw)) return refusal;"];
  const names = t.fields.map((f) => quote(f.name));
  lines.push(
    `const keys: readonly string[] = [${names.join(", ")}];`,
    "if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;",
  );
  const result: string[] = [];
  for (const f of t.fields) {
    const key = quote(f.name);
    const local = "v_" + f.name;
    const read = decode(f.type) + "(raw[" + key + "])";
    const has = "Object.hasOwn(raw, " + key + ")";
    if (!f.optional) lines.push("if (!" + has + ") return refusal;");
    lines.push(
      "const " + local + " = " + (f.optional ? has + " ? " + read + " : undefined" : read) + ";",
      "if (" + local + " instanceof Refusal) return refusal;",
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
    case "bool":
      return 'return typeof raw === "boolean" ? raw : refusal;';
    case "int64":
      return `if (typeof raw !== "string" || raw.length > 20 || !/^(?:0|-?[1-9][0-9]*)$/.test(raw)) return refusal;
  const n = BigInt(raw);
  return n >= -9223372036854775808n && n <= 9223372036854775807n ? n : refusal;`;
    case "enum":
      return (
        "return " + t.values.map((v) => "raw === " + quote(v)).join(" || ") + " ? raw : refusal;"
      );
    case "const":
      return "return raw === " + quote(t.value) + " ? raw : refusal;";
    case "ref":
      return `return ${decode(t.item)}(raw);`;
    case "nullable":
      return `return raw === null ? null : ${decode(t.item)}(raw);`;
    case "list":
      return `if (!array(raw) || raw.length > ${t.max}) return refusal;
  const values = new Array<${typeName(t.item)}>();
  for (const item of raw) {
    const value = ${decode(t.item)}(item);
    if (value instanceof Refusal) return refusal;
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
    case "union":
      return `if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
${t.variants.map((v) => "    case " + quote(variant(d.types, v)) + ": return " + decode(v) + "(raw);").join("\n")}
    default: return refusal;
  }`;
    case "object":
      return objectBody(t);
  }
}

export function generate(d: Descriptor): string {
  validate(d);
  const out = [
    `// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
}
const refusal = new Refusal();
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}`,
  ];
  const entries = Object.entries(d.types);
  if (entries.some(([, t]) => t.kind === "list"))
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
  return is${name}(raw) ? raw : refusal;
}`);
    }
    out.push(`export function ${decode(name)}(raw: unknown): ${type} | Refusal {
  ${body(d, t, name)}
}`);
  }
  return out.join("\n\n") + "\n";
}
