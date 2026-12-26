import { createHash } from "node:crypto";
import { join } from "node:path";
import { strictJson } from "../contracts/strict-json.ts";
import { check, digest, manifest, record } from "../tools/pack-gate/build.ts";
import { readers } from "../tools/pack-gate/preflight.ts";
import { loadWorker, replay, type Dispatch } from "../tools/pack-gate/replay.ts";

// Include the exact worker replies, even the bodies of rejected commands.
// The gate checks the state and events after each successful transition.
export function observe(dispatch: Dispatch, replies: string[]): Dispatch {
  return async (request) => {
    const response = await dispatch(request);
    const hash = createHash("sha256")
      .update(await response.clone().bytes())
      .digest("hex");
    replies.push(response.status + ":" + hash);
    return response;
  };
}

if (import.meta.main) {
  const dir = process.argv[2];
  check(dir !== undefined, "expected actor directory");
  const receipt = strictJson(await Bun.stdin.text(), 1024 * 1024, 32);
  const actor = manifest(Bun.TOML.parse(await Bun.file(join(dir, "actor.toml")).text()));
  check(
    record(receipt) &&
      receipt["component"] === actor.name &&
      typeof receipt["file"] === "string" &&
      typeof receipt["contract"] === "string",
    "wrong gate receipt",
  );
  const bytes = await Bun.file(receipt["file"]).text();
  check(digest(bytes) === receipt["artifact"], "artifact changed after gate");
  const artifact = strictJson(bytes, 2 * 1024 * 1024, 32);
  check(record(artifact) && typeof artifact["module_source"] === "string", "missing module");
  const samples = await Bun.file(join(dir, "tests/replay.json")).text();
  const replies: string[] = [];
  await replay(
    actor,
    strictJson(samples, 1024 * 1024, 32),
    await readers(dir, receipt["contract"]),
    observe(await loadWorker(artifact["module_source"]), replies),
  );
  console.log(JSON.stringify({ ...receipt, replay: digest(samples), replies }));
}
