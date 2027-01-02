// Adapted from contract/lower.ts at 68e580ad7ad79c634f211474a3e522253b27a265.
import { parse, SyntaxKind as K, type Node } from "@typespec/compiler/ast";
import { check, identifier, validate, type Descriptor, type Shape } from "./ir.ts";

const reserved = new Set([
  "NonBlankText",
  "SecretText",
  "Text",
  "Json",
  "Finite",
  "Int",
  "Token",
  "Bool",
  "Int64",
  "Nullable",
  "List",
  "Map",
]);

function bare(n: Node): void {
  check(
    (n.directives?.length ?? 0) === 0 &&
      !("decorators" in n && n.decorators.length > 0) &&
      !("templateParameters" in n && n.templateParameters.length > 0),
    "unsupported annotation or template",
  );
}

function reference(n: Node | undefined): string {
  check(
    n?.kind === K.TypeReference && n.target.kind === K.Identifier && n.arguments.length === 0,
    "expected named type",
  );
  return identifier(n.target.sv);
}

function number(n: Node | undefined): number {
  check(
    n?.kind === K.NumericLiteral &&
      /^-?(0|[1-9][0-9]*)$/.test(n.valueAsString) &&
      Number.isSafeInteger(n.value),
    "expected plain integer",
  );
  return n.value;
}

function literal(n: Node | undefined): string {
  check(n?.kind === K.StringLiteral && n.value.isWellFormed(), "expected string");
  return n.value;
}

function alias(n: Node): Shape {
  if (n.kind === K.StringLiteral) return { kind: "const", value: literal(n) };
  check(n.kind === K.TypeReference && n.target.kind === K.Identifier, "unsupported alias");
  const args = n.arguments.map((a) => {
    check(a.name === undefined, "named argument");
    return a.argument;
  });
  const arity = (count: number): void => check(args.length === count, "wrong argument count");
  switch (n.target.sv) {
    case "NonBlankText":
      arity(1);
      return { kind: "text", max: number(args[0]), nonblank: true };
    // Text that no debug output may show.
    case "SecretText":
      arity(1);
      return { kind: "text", max: number(args[0]), secret: true };
    case "Text":
      arity(1);
      return { kind: "text", max: number(args[0]) };
    case "Token":
      arity(3);
      return {
        kind: "token",
        first: literal(args[0]),
        rest: literal(args[1]),
        max: number(args[2]),
      };
    case "Json":
      arity(1);
      return { kind: "json", max: number(args[0]) };
    case "Finite":
      arity(0);
      return { kind: "finite" };
    case "Int":
      arity(2);
      return { kind: "int", min: number(args[0]), max: number(args[1]) };
    case "Bool":
      arity(0);
      return { kind: "bool" };
    case "Int64":
      arity(0);
      return { kind: "int64" };
    case "Nullable":
      arity(1);
      return { kind: "nullable", item: reference(args[0]) };
    case "List":
    case "Map":
      arity(2);
      return {
        kind: n.target.sv === "List" ? "list" : "map",
        item: reference(args[0]),
        max: number(args[1]),
      };
    default:
      return { kind: "ref", item: reference(n) };
  }
}

function shape(
  n: Extract<
    Node,
    { kind: K.AliasStatement | K.ModelStatement | K.UnionStatement | K.EnumStatement }
  >,
): Shape {
  bare(n);
  switch (n.kind) {
    case K.AliasStatement:
      return alias(n.value);
    case K.ModelStatement:
      check(n.extends === undefined && n.is === undefined, "model inheritance");
      return {
        kind: "object",
        fields: n.properties.map((p) => {
          bare(p);
          check(p.kind === K.ModelProperty && p.default === undefined, "spread or default");
          return { name: identifier(p.id.sv), type: reference(p.value), optional: p.optional };
        }),
      };
    case K.UnionStatement:
      return {
        kind: "union",
        variants: n.options.map((o) => {
          bare(o);
          check(o.id === undefined, "named variant");
          return reference(o.value);
        }),
      };
    case K.EnumStatement:
      return {
        kind: "enum",
        values: n.members.map((m) => {
          bare(m);
          check(m.kind === K.EnumMember && m.value === undefined, "expected simple enum");
          return identifier(m.id.sv);
        }),
      };
    default:
      throw new Error("unsupported declaration");
  }
}

export function lower(source: string): Descriptor {
  check(new TextEncoder().encode(source).length <= 262144, "source too large");
  const ast = parse(source);
  check(ast.parseDiagnostics.length === 0, ast.parseDiagnostics[0]?.message ?? "invalid TypeSpec");
  const [ns, ...rest] = ast.statements;
  check(ns?.kind === K.NamespaceStatement && ns.statements === undefined, "expected namespace");
  bare(ns);
  const entries = new Map<string, Shape>();
  for (const n of rest) {
    check(
      n.kind === K.ModelStatement ||
        n.kind === K.UnionStatement ||
        n.kind === K.EnumStatement ||
        n.kind === K.AliasStatement,
      "unsupported declaration",
    );
    const name = identifier(n.id.sv);
    check(!reserved.has(name) && !entries.has(name), "duplicate or reserved name");
    entries.set(name, shape(n));
  }
  const types = Object.fromEntries([...entries].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
  const d: Descriptor = { version: 1, namespace: identifier(ns.id.sv), types };
  validate(d);
  return d;
}
