import { join, resolve } from "node:path";
import { strictJson } from "../../contracts/strict-json.ts";
import { build, check, digest } from "./build.ts";
import { pinnedDirectories, rebuild } from "./pinned.ts";
import { preflight, readers } from "./preflight.ts";
import { health, loadWorker, replay } from "./replay.ts";

async function checkedPack(dir: string, stored: string) {
  if (pinnedDirectories.includes(dir)) {
    check(stored === "", "pinned Packs have no stored contract samples");
    const candidate = await rebuild(dir);
    check(candidate.artifact === candidate.pinned, "pinned artifact differs");
    await health(await loadWorker(candidate.source));
    return { component: candidate.name, artifact: candidate.artifact, pinned: true };
  }
  const candidate = await build(dir, "local");
  const fits = await readers(dir, candidate.contract);
  const bytes = await Bun.file(stored === "" ? join(dir, "tests/stored.json") : stored).text();
  const scan = preflight(candidate, strictJson(bytes, 16 * 1024 * 1024, 32), fits);
  const samples = strictJson(
    await Bun.file(join(dir, "tests/replay.json")).text(),
    1024 * 1024,
    32,
  );
  const turns = await replay(candidate, samples, fits, await loadWorker(candidate.source));
  return {
    component: candidate.name,
    artifact: candidate.artifact,
    contract: candidate.contract,
    stored: digest(bytes),
    ...scan,
    turns,
  };
}

const [path, stored = ""] = process.argv.slice(2);
check(path !== undefined, "expected Pack directory");
const { artifact: bytes, ...receipt } = await checkedPack(resolve(path), stored);
const artifact = digest(bytes);
const file = "target/pack-gate/" + artifact + ".json";
await Bun.write(file, bytes);
console.log(JSON.stringify({ ...receipt, artifact, file, unsigned: true }));
