// Build the session-supervisor Pack for Home admission. The host trusts it by
// the digest of these exact bytes, so any change here needs a refreshed digest.
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const directory = new URL("../contracts/actor-sdk-v1/session-supervisor-pack/", import.meta.url);
export const packPath: string = fileURLToPath(new URL("session-supervisor.pack.json", directory));

export async function buildSessionSupervisorPack(): Promise<string> {
  const built = await Bun.build({
    entrypoints: [fileURLToPath(new URL("supervisor-worker.ts", directory))],
    format: "esm",
    target: "browser",
    minify: true,
  });
  if (!built.success) {
    throw new AggregateError(built.logs, "session-supervisor Pack build failed");
  }
  const [output] = built.outputs;
  if (output === undefined) throw new Error("Pack build produced no output");
  const source = await output.text();
  const pack = {
    schema: "dravengarden.matrix.actor-pack/v1",
    host_id: "hawk",
    component_id: "session-supervisor",
    generation_id: createHash("sha256").update(source).digest("hex"),
    origin: "FirstParty",
    capabilities: ["read"],
    memory_mb: 64,
    reader_version: 1,
    writer_version: 1,
    module_source: source,
    skills_manifest: "[]",
    mcp_bindings: "{}",
  };
  return `${JSON.stringify(pack, null, 2)}\n`;
}

if (import.meta.main) {
  const pack = await buildSessionSupervisorPack();
  writeFileSync(packPath, pack);
  console.log(createHash("sha256").update(pack).digest("hex"));
}
