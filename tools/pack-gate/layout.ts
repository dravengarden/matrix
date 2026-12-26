import { existsSync, readFileSync, readdirSync } from "node:fs";
import { pinnedDirectories } from "./pinned.ts";
import { check } from "./bundle.ts";
import { join, resolve } from "node:path";

const today = new Date().toISOString().slice(0, 10);
function inspect(directory: string): void {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (entry.name === "node_modules") continue;
    const path = join(directory, entry.name);
    if (entry.isDirectory()) {
      inspect(path);
      continue;
    }
    if (path === "actors/tsconfig.json" || path === "actors/oxlint.json") continue;
    if (/^(?:tsconfig.*\.json|\.?oxlint(?:rc|\.config).*|oxlint\.json)$/.test(entry.name))
      throw new Error(`${path}: use the shared actor configuration`);
    if (!/\.[cm]?tsx?$/.test(path)) continue;
    if (path.startsWith("actors/")) {
      const [, component] = path.split("/");
      if (component === undefined || !existsSync(join("actors", component, "actor.toml")))
        throw new Error(`${path}: TypeScript must belong to a component with actor.toml`);
    }
    if (!path.endsWith(".ts") || entry.isSymbolicLink())
      throw new Error(`${path}: actor sources must be regular .ts files`);
    const lines = readFileSync(path, "utf8").split("\n");
    for (const [i, line] of lines.entries()) {
      if (!/@ts-(?:ignore|expect-error|nocheck)|(?:eslint|oxlint)-disable|biome-ignore/.test(line))
        continue;
      const until = /owner=\S+\s+until=(\d{4}-\d\d-\d\d)\b/.exec(line)?.[1];
      if (
        path.startsWith("actors/") ||
        until === undefined ||
        until <= today ||
        new Date(until).toISOString().slice(0, 10) !== until
      )
        throw new Error(`${path}:${i + 1}: unapproved or expired suppression`);
    }
  }
}
export function select(directory: string, stored: string): readonly string[] {
  inspect("actors");
  inspect("contracts/actor-sdk-v1");
  const components = readdirSync("actors", { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && entry.name !== "node_modules")
    .map((entry) => {
      check(/^[a-z][a-z0-9-]{0,63}$/.test(entry.name), "invalid component directory");
      const root = resolve("actors", entry.name);
      check(existsSync(join(root, "actor.toml")), "missing manifest: " + root);
      check(
        Array.from(new Bun.Glob("tests/**/*.test.ts").scanSync({ cwd: root })).length > 0,
        "missing Pack tests: " + root,
      );
      return root;
    })
    .sort();
  if (directory === "") {
    check(stored === "", "select one contract Pack to supply stored samples");
    return [...components, ...pinnedDirectories];
  }
  const dir = resolve(directory);
  check(components.includes(dir) || pinnedDirectories.includes(dir), "unknown Pack directory");
  check(
    stored === "" || components.includes(dir),
    "stored preflight requires a generated contract",
  );
  return [dir];
}

if (import.meta.main) console.log(select(process.argv[2] ?? "", process.argv[3] ?? "").join("\n"));
