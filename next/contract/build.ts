// Adapted from contract/build.ts at 68e580ad7ad79c634f211474a3e522253b27a265.
import { rust } from "./rust.ts";
import { existsSync } from "node:fs";
import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { modules } from "./generate.ts";
import { lower } from "./lower.ts";

export async function build(dir: string, verify: boolean, rustFile = "src/generated.rs"): Promise<string> {
  const d = lower(await readFile(dir + "/contract.tsp", "utf8"));
  const json = JSON.stringify(d);
  const digest = createHash("sha256").update(json).digest("hex");
  for (const [name, content] of [...modules(d), [rustFile, rust(d)], ["descriptor.json", json]] as const) {
    const path = dir + "/" + name;
    const current = existsSync(path) ? await readFile(path, "utf8") : undefined;
    if (current === content) continue;
    if (verify) throw new Error("stale output: " + path);
    await writeFile(path, content);
  }
  return digest;
}

if (import.meta.main)
  console.log(await build(process.argv[2] ?? "contract", process.argv[3] === "--check", process.argv[4]));
