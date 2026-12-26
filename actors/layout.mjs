import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const today = new Date().toISOString().slice(0, 10);
function check(directory) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (entry.name === "node_modules") continue;
    const path = join(directory, entry.name);
    if (entry.isDirectory()) {
      check(path);
      continue;
    }
    if (path === "actors/tsconfig.json" || path === "actors/oxlint.json") continue;
    if (/^(?:tsconfig.*\.json|\.?oxlint(?:rc|\.config).*|oxlint\.json)$/.test(entry.name))
      throw new Error(`${path}: use the shared actor configuration`);
    if (!/\.[cm]?tsx?$/.test(path)) continue;
    if (path.startsWith("actors/")) {
      const [, component] = path.split("/");
      if (!existsSync(join("actors", component, "actor.toml")))
        throw new Error(`${path}: TypeScript must belong to a component with actor.toml`);
    }
    if (!path.endsWith(".ts") || entry.isSymbolicLink())
      throw new Error(`${path}: actor sources must be regular .ts files`);
    const lines = readFileSync(path, "utf8").split("\n");
    for (const [i, line] of lines.entries()) {
      if (!/@ts-(?:ignore|expect-error|nocheck)|(?:eslint|oxlint)-disable|biome-ignore/.test(line))
        continue;
      const until = /owner=\S+\s+until=(\d{4}-\d\d-\d\d)\b/.exec(line)?.[1];
      if (!until || until <= today || new Date(until).toISOString().slice(0, 10) !== until)
        throw new Error(
          `${path}:${i + 1}: suppression requires owner=NAME until=YYYY-MM-DD in the future`,
        );
    }
  }
}
check("actors");
check("contracts/actor-sdk-v1");
