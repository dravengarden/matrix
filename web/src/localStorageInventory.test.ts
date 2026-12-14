import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { parsers } from "prettier/plugins/typescript";

const root = join(import.meta.dir, "../..");
const methods = ["getItem", "setItem", "removeItem", "persisted", "useThemeMode"];
type Node = {
  type: string;
  range: [number, number];
  name?: string;
  value?: string;
  id?: Node;
  init?: Node;
  property?: Node;
  object?: Node;
  callee?: Node;
  arguments?: Node[];
  imported?: Node;
  local?: Node;
  properties?: Node[];
  key?: Node;
  computed?: boolean;
};
function nodes(node: unknown, result: Node[]) {
  if (!node || typeof node !== "object") return;
  if (Array.isArray(node)) {
    for (const child of node) nodes(child, result);
    return;
  }
  if (!("type" in node)) return;
  result.push(node as Node);
  for (const [key, child] of Object.entries(node))
    if (!["loc", "range", "comments", "tokens"].includes(key)) nodes(child, result);
}
function accesses(source: string, filepath: string) {
  const ast: Node[] = [];
  nodes(parsers.typescript.parse(source, { filepath }), ast);
  const name = (n?: Node) => n?.name ?? n?.value ?? "";
  const text = (n?: Node) =>
    n
      ? source
          .slice(...n.range)
          .replace(/\s+/g, " ")
          .trim()
      : "";
  const aliases = new Map(methods.map((m) => [m, m]));
  const storage = new Set(["localStorage"]);
  const constants = new Map<string, string>();
  const target = (n?: Node) => name(n?.property ?? n);
  const entries: string[] = [];
  for (const n of ast) {
    if (n.type === "ImportSpecifier" && aliases.has(name(n.imported)))
      aliases.set(name(n.local), name(n.imported));
    if (n.type !== "VariableDeclarator" || !n.init) continue;
    const key = name(n.id);
    if (key) constants.set(key, text(n.init));
    if (storage.has(target(n.init))) storage.add(key);
    const alias = aliases.get(target(n.init));
    if (key && alias) aliases.set(key, alias);
    if (n.id?.type === "ObjectPattern") {
      for (const prop of n.id.properties ?? []) {
        const method = name(prop.key);
        if (aliases.has(method)) aliases.set(text(prop).split(":").at(-1)!.trim(), method);
      }
    }
  }
  for (const n of ast) {
    if (n.type === "CallExpression") {
      const method = aliases.get(target(n.callee));
      if (method) {
        const arg = n.arguments?.[0];
        entries.push(
          method +
            " " +
            text(arg) +
            (arg?.type === "Identifier" && constants.has(name(arg))
              ? " = " + constants.get(name(arg))
              : ""),
        );
      }
    }
    if (
      n.type === "MemberExpression" &&
      ((n.computed && storage.has(target(n.object))) || target(n) === "localStorage")
    )
      entries.push("access " + text(n));
    if (n.type === "Identifier" && n.name === "localStorage") entries.push("localStorage");
    if (
      (n.type === "Literal" || n.type === "TemplateLiteral") &&
      /^['"` ](?:cowboy|matrix)[.:-]/.test(text(n))
    )
      entries.push("key " + text(n));
  }
  return entries.sort();
}
function scriptAccesses(source: string, file: string) {
  if (!file.endsWith(".html")) return accesses(source, file);
  const scripts: string[] = [];
  new HTMLRewriter()
    .on("script", {
      element(element) {
        const type = element.getAttribute("type")?.toLowerCase().trim();
        if (type && type !== "module" && !/(?:java|ecma)script/.test(type)) element.remove();
        scripts.push("");
      },
      text(chunk) {
        scripts[scripts.length - 1] += chunk.text;
      },
    })
    .transform(source);
  return scripts.flatMap((body, index) => accesses(body, file + "." + index + ".js"));
}
function inventory() {
  const entries: string[] = [];
  for (const base of ["web", "components"]) {
    for (const path of new Bun.Glob("**/*.{ts,tsx,mts,cts,js,mjs,jsx,cjs,html}").scanSync({
      cwd: join(root, base),
    })) {
      if (
        /\.test\.|\.isolated\.|(?:^|\/)(?:fixtures|node_modules|dist|target|vendor|generated)\//.test(
          path,
        )
      )
        continue;
      const file = base + "/" + path;
      const source = readFileSync(join(root, file), "utf8");
      if (!/\b(?:localStorage|persisted|useThemeMode|getItem|setItem|removeItem)\b/.test(source))
        continue;
      for (const key of scriptAccesses(source, file)) entries.push(file + " | " + key.trimEnd());
    }
  }
  return entries.sort();
}
test("localStorage access and persisted prefixes have explicit owners", () => {
  const manifest = readFileSync(join(import.meta.dir, "localStorageInventory.txt"), "utf8")
    .trimEnd()
    .split("\n");
  const expected = manifest
    .map((line) => {
      assert.match(line, /^(?:durable-local|device-cache) /);
      return line.slice(line.indexOf(" ") + 1);
    })
    .sort();
  const actual = inventory();
  assert.deepEqual(actual, expected);
  assert.notDeepEqual(actual, expected.slice(1));
  for (const key of [
    "cowboy:theme-settings",
    "cowboy:vim",
    "cowboy:reading-pad",
    "components/app-shell/theme-mode.ts | getItem",
  ])
    assert.ok(manifest.some((line) => line.startsWith("durable-local ") && line.includes(key)));
  assert.ok(actual.some((line) => line.startsWith("components/state-store/store.ts | setItem")));
}, 30000);
test("storage aliases and dynamic keys cannot evade the manifest", () => {
  const calls = accesses(
    'import {persisted as keep} from "state";const cache=localStorage;const save=keep;save(dynamic());cache["setItem"](key,value);cache[other]',
    "fixture.ts",
  );
  for (const key of ["persisted dynamic()", "setItem key", "access cache[other]"])
    assert.ok(calls.includes(key), key);
});

test("inline bootstrap scripts inventory dynamic accesses", () => {
  const html =
    '<script>const cache=window.localStorage;cache.setItem(key(),value)</script><script type="module">localStorage.getItem(other)</script>';
  const entries = scriptAccesses(html, "web/index.html");
  assert.ok(entries.includes("setItem key()"));
  assert.ok(entries.includes("getItem other"));
});
