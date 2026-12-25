// The one step of a deployment. Without --apply it only builds and shows the digest of what
// would be sent. With --apply it sends the very files whose digest it has just compared.
//
//   bun deploy.ts --settings <private file> [--apply <digest> --secrets <private file>]

import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { nodeKeys, receiverName } from "./src/settings";
import { hasExactly, isFields, parseJson } from "./src/values";

const SOURCE = import.meta.dir;

/** Runs `wrangler deploy` with these arguments. */
export type Wrangler = (args: string[]) => Promise<void>;

async function wrangler(args: string[]): Promise<void> {
  const child = Bun.spawn([join(SOURCE, "node_modules/.bin/wrangler"), "deploy", ...args], {
    env: { ...process.env, WRANGLER_SEND_METRICS: "false", WRANGLER_HIDE_BANNER: "true" },
    stdout: "inherit",
    stderr: "inherit",
  });
  if ((await child.exited) !== 0) throw new Error("wrangler failed");
}

/** The complete configuration of the Worker, with nothing left to look up or to build. */
export function configuration(base: unknown, settingsText: string): string {
  const settings = parseJson(settingsText);
  if (!isFields(settings) || !hasExactly(settings, ["domain", "nodes", "receiver", "hermes_url"])) {
    throw new Error("settings need exactly: domain, nodes, receiver, hermes_url");
  }
  const { domain, nodes, receiver, hermes_url } = settings;
  if (typeof domain !== "string" || !/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(domain)) {
    throw new Error("domain is not a host name");
  }
  if (typeof hermes_url !== "string" || !hermes_url.startsWith("https://")) {
    throw new Error("hermes_url needs https");
  }
  const NODES = JSON.stringify(nodes);
  nodeKeys({ NODES });
  const RECEIVER = receiverName({ RECEIVER: receiver });
  if (!isFields(base)) throw new Error("wrangler.jsonc is not an object");
  const complete = {
    ...base,
    main: "index.js",
    no_bundle: true,
    routes: [{ pattern: domain, custom_domain: true }],
    vars: { NODES, RECEIVER, HERMES_URL: hermes_url },
  };
  return JSON.stringify(complete, null, 2);
}

/** Exactly one secret. Errors never repeat the content. */
export function checkedSecrets(text: string): string {
  const value = parseJson(text);
  const token = isFields(value) && hasExactly(value, ["HERMES_TOKEN"]) && value["HERMES_TOKEN"];
  if (typeof token !== "string" || !/^[\x21-\x7e]+$/.test(token)) {
    throw new Error("the secrets file needs exactly one text, HERMES_TOKEN, and nothing else");
  }
  return JSON.stringify({ HERMES_TOKEN: token });
}

export interface Request {
  readonly settings: string;
  /** Present: deploy, if this is the digest. */
  readonly apply?: { readonly digest: string; readonly secrets: string };
}

export async function deploy(request: Request, run: Wrangler): Promise<string> {
  const base: unknown = Bun.JSONC.parse(await readFile(join(SOURCE, "wrangler.jsonc"), "utf8"));
  const config = configuration(base, request.settings);
  const secrets = request.apply === undefined ? null : checkedSecrets(request.apply.secrets);
  // Only this user can write here, so the files stay what the digest says.
  const frozen = await mkdtemp(join(tmpdir(), "control-plane-build-"));
  try {
    const built = join(frozen, "build");
    await run(["--dry-run", "--outdir", built, "--config", join(SOURCE, "wrangler.jsonc")]);
    const script = await readFile(join(built, "index.js"));
    const configFile = join(frozen, "wrangler.json");
    await writeFile(join(frozen, "index.js"), script);
    await writeFile(configFile, config);
    const digest = createHash("sha256")
      .update(`${script.length}\n`)
      .update(script)
      .update(config)
      .digest("hex");
    if (request.apply === undefined || secrets === null) {
      await run(["--dry-run", "--config", configFile]);
    } else {
      if (request.apply.digest !== digest) throw new Error("this is not the approved digest");
      const secretsFile = join(frozen, "secrets.json");
      await writeFile(secretsFile, secrets, { mode: 0o600 });
      await run(["--config", configFile, "--secrets-file", secretsFile]);
    }
    return digest;
  } finally {
    await rm(frozen, { recursive: true, force: true });
  }
}

async function main(): Promise<void> {
  const { values } = parseArgs({
    options: {
      settings: { type: "string" },
      apply: { type: "string" },
      secrets: { type: "string" },
    },
  });
  if (values.settings === undefined) throw new Error("--settings is needed");
  const settings = await readFile(values.settings, "utf8");
  if (values.apply === undefined) {
    console.log(`digest: ${await deploy({ settings }, wrangler)}\nNothing was deployed.`);
    return;
  }
  if (values.secrets === undefined) throw new Error("--secrets is needed");
  const secrets = await readFile(values.secrets, "utf8");
  const digest = await deploy({ settings, apply: { digest: values.apply, secrets } }, wrangler);
  console.log(`deployed: ${digest}`);
}

if (import.meta.main) await main();
