import { realpathSync } from "node:fs";
import { join, resolve } from "node:path";
import { strictJson } from "../../contracts/strict-json.ts";
import { bundle, type Bundle, check, digest, record } from "./bundle.ts";

// These four pre-contract Packs can only reproduce a pinned v1 artifact.
// Never use this list as a fallback for a missing or invalid actor.toml.
const sdk = resolve("contracts/actor-sdk-v1");
const shared = new Set(["transition", "types", "refusal"].map((name) => join(sdk, name + ".ts")));
const entries = new Map([
  [join(sdk, "automation"), { name: "automation", worker: "automation-worker.ts" }],
  [join(sdk, "provider-packs"), { name: "quota-hold", worker: "quota-hold-worker.ts" }],
  [
    join(sdk, "session-supervisor-pack"),
    { name: "session-supervisor", worker: "supervisor-worker.ts" },
  ],
  [join(sdk, "swarm"), { name: "swarm", worker: "swarm-worker.ts" }],
]);

export const pinnedDirectories: readonly string[] = [...entries.keys()];

export async function rebuild(
  dir: string,
): Promise<Bundle & { readonly name: string; readonly pinned: string }> {
  const root = realpathSync(dir);
  const entry = entries.get(root);
  check(entry !== undefined && root === resolve(dir), "unknown pinned Pack");
  const pinned = await Bun.file(join(root, entry.name + ".pack.json")).text();
  // The deployment target belongs to the existing pin. Never choose a new host.
  const metadata = strictJson(pinned, 1024 * 1024, 8);
  check(record(metadata) && typeof metadata["host_id"] === "string", "missing pinned host");
  const result = await bundle(root, entry.worker, entry.name, metadata["host_id"], shared);
  return { ...result, name: entry.name, pinned };
}

// Explicit maintenance command. The check recipe never writes a source pin.
if (import.meta.main) {
  const [dir] = process.argv.slice(2);
  check(dir !== undefined && process.argv.length === 3, "expected one pinned Pack directory");
  const { name, artifact } = await rebuild(dir);
  await Bun.write(join(dir, name + ".pack.json"), artifact);
  console.log(digest(artifact));
}
