// The one step of a deployment. Without --apply it only builds and shows what would be
// sent. With --apply it sends exactly the build and settings of the digest shown before.
//
//   bun deploy.ts --settings <private file> [--apply <digest> --secrets <private file>]

import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { nodeKeys } from "./src/settings";
import { hasExactly, isFields, parseJson } from "./src/values";

const directory = import.meta.dir;

async function wrangler(args: string[]): Promise<void> {
  const child = Bun.spawn([join(directory, "node_modules/.bin/wrangler"), "deploy", ...args], {
    cwd: directory,
    env: { ...process.env, WRANGLER_SEND_METRICS: "false", WRANGLER_HIDE_BANNER: "true" },
    stdout: "inherit",
    stderr: "inherit",
  });
  if ((await child.exited) !== 0) throw new Error("wrangler failed");
}

async function settings(file: string): Promise<{ text: string; args: string[] }> {
  const text = await readFile(file, "utf8");
  const value = parseJson(text);
  if (!isFields(value) || !hasExactly(value, ["domain", "nodes", "receiver", "hermes_url"])) {
    throw new Error("settings need exactly: domain, nodes, receiver, hermes_url");
  }
  const { domain, nodes, receiver, hermes_url } = value;
  if (typeof domain !== "string" || !/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(domain)) {
    throw new Error("domain is not a host name");
  }
  const NODES = JSON.stringify(nodes);
  nodeKeys({ NODES });
  if (receiver !== "hermes" && receiver !== "log") throw new Error("receiver: hermes or log");
  if (receiver === "log") console.warn("WARNING: receiver is 'log'. Nobody will be told.");
  if (typeof hermes_url !== "string" || !hermes_url.startsWith("https://")) {
    throw new Error("hermes_url needs https");
  }
  const vars = [`NODES:${NODES}`, `RECEIVER:${receiver}`, `HERMES_URL:${hermes_url}`];
  return { text, args: ["--domain", domain, ...vars.flatMap((entry) => ["--var", entry])] };
}

const { values } = parseArgs({
  options: {
    settings: { type: "string" },
    apply: { type: "string" },
    secrets: { type: "string" },
  },
});
if (values.settings === undefined) throw new Error("--settings is needed");
const { text, args } = await settings(values.settings);

const output = await mkdtemp(join(tmpdir(), "control-plane-build-"));
try {
  await wrangler(["--dry-run", "--outdir", output, ...args]);
  const digest = createHash("sha256")
    .update(await readFile(join(output, "index.js")))
    .update(await readFile(join(directory, "wrangler.jsonc")))
    .update(text)
    .digest("hex");
  console.log(`digest: ${digest}`);
  if (values.apply === undefined) {
    console.log("Nothing was deployed.");
  } else if (values.apply !== digest) {
    throw new Error("this is not the approved digest");
  } else {
    if (values.secrets === undefined) throw new Error("--secrets is needed");
    await wrangler([...args, "--secrets-file", values.secrets]);
  }
} finally {
  await rm(output, { recursive: true, force: true });
}
