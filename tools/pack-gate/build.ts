import { bundle, check, record, type Bundle } from "./bundle.ts";
export { check, digest, record } from "./bundle.ts";
import { realpathSync } from "node:fs";
import { join, resolve } from "node:path";
import { build as verifyContract } from "../../contract/build.ts";

export function manifest(raw: unknown): { readonly name: string; readonly prefix: string } {
  check(record(raw) && raw["language"] === "typescript", "expected TypeScript actor.toml");
  const name = raw["name"];
  const prefix = raw["prefix"];
  check(typeof name === "string" && /^[a-z][a-z0-9-]{0,63}$/.test(name), "invalid name");
  check(typeof prefix === "string" && /^[a-z][a-z0-9-]*:$/.test(prefix), "invalid prefix");
  check(
    JSON.stringify(raw["capabilities"]) === '["read"]' && JSON.stringify(raw["receives"]) === "[]",
    "only read-only Packs without inbound messages",
  );
  return { name, prefix };
}

export interface Candidate extends Bundle {
  readonly name: string;
  readonly prefix: string;
  readonly contract: string;
}

// Unsigned local build only. No host config, signing input or admission path.
export async function build(dir: string, target: string): Promise<Candidate> {
  const root = realpathSync(dir);
  const actor = manifest(Bun.TOML.parse(await Bun.file(join(root, "actor.toml")).text()));
  check(root === resolve("actors", actor.name), "directory must match manifest");
  const contract = await verifyContract(root, true);
  return { ...actor, contract, ...(await bundle(root, "worker.ts", actor.name, target)) };
}
