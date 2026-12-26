import { createHash } from "node:crypto";
import { realpathSync } from "node:fs";
import { join } from "node:path";
import { check } from "../../contract/ir.ts";
export { check } from "../../contract/ir.ts";

export function record(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function digest(bytes: string): string {
  return createHash("sha256").update(bytes).digest("hex");
}

export interface Bundle {
  readonly source: string;
  readonly artifact: string;
}

export async function bundle(
  root: string,
  entry: string,
  name: string,
  target: string,
  shared: ReadonlySet<string> = new Set(),
): Promise<Bundle> {
  check(/^[a-z][a-z0-9-]{0,63}$/.test(target), "invalid target");
  const result = await Bun.build({
    entrypoints: [join(root, entry)],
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
              (real.startsWith(root + "/") || shared.has(real)) &&
                real.endsWith(".ts") &&
                !real.startsWith(root + "/tests/") &&
                !real.endsWith(".test.ts"),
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
        component_id: name,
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
  return { source, artifact };
}
