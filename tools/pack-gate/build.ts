import { createHash } from "node:crypto";
import { realpathSync } from "node:fs";
import { join, resolve } from "node:path";
import { Command } from "../lib/command.ts";

export function check(ok: unknown, message: string): asserts ok {
  if (!ok) throw new Error(message);
}

export function record(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function digest(bytes: string): string {
  return createHash("sha256").update(bytes).digest("hex");
}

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

export async function verifiedContract(dir: string): Promise<string> {
  const result = await new Command(process.execPath, {
    args: ["contract/build.ts", dir, "--check"],
    stderr: "inherit",
  }).output();
  const hash = new TextDecoder().decode(result.stdout).trim();
  check(result.success && /^[a-f0-9]{64}$/.test(hash), "contract regeneration failed");
  return hash;
}

export interface Candidate {
  readonly name: string;
  readonly prefix: string;
  readonly contract: string;
  readonly source: string;
  readonly artifact: string;
}

// Unsigned local build only. No host config, signing input or admission path.
export async function build(dir: string, target: string): Promise<Candidate> {
  const root = realpathSync(dir);
  const actor = manifest(Bun.TOML.parse(await Bun.file(join(root, "actor.toml")).text()));
  check(root === resolve("actors", actor.name), "directory must match manifest");
  check(/^[a-z][a-z0-9-]{0,63}$/.test(target), "invalid target");
  const contract = await verifiedContract(root);
  const result = await Bun.build({
    entrypoints: [join(root, "worker.ts")],
    format: "esm",
    target: "browser",
    minify: true,
    plugins: [
      {
        name: "actor-directory",
        setup(builder) {
          builder.onLoad({ filter: /.*/ }, ({ path }) => {
            const real = realpathSync(path);
            check(
              real.startsWith(root + "/") &&
                real.endsWith(".ts") &&
                !real.startsWith(root + "/tests/"),
              "unexpected Pack input",
            );
            return undefined;
          });
        },
      },
    ],
  });
  const output = result.outputs[0];
  check(
    result.success && result.outputs.length === 1 && output !== undefined,
    "expected one module",
  );
  check(output.size <= 300_000, "Pack exceeds 300 KB");
  const source = await output.text();
  const artifact =
    JSON.stringify(
      {
        schema: "dravengarden.matrix.actor-pack/v1",
        host_id: target,
        component_id: actor.name,
        generation_id: digest(source),
        origin: "FirstParty",
        capabilities: ["read"],
        memory_mb: 64,
        reader_version: 1,
        writer_version: 1,
        module_source: source,
        skills_manifest: "[]",
        mcp_bindings: "{}",
      },
      null,
      2,
    ) + "\n";
  return { ...actor, contract, source, artifact };
}
