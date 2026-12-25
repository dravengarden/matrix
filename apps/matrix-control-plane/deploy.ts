// The one step of a deployment. Without --apply it only builds and shows the digest of what
// would be sent. With --apply it sends the very files whose digest it has just compared.
//
//   bun deploy.ts --settings <private file> [--apply <digest> --secrets <private file>]

import { type ChildProcess, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { constants, tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { importKey } from "./src/keys";
import { httpsUrl, nodeKeys, receiverName } from "./src/settings";
import { hasExactly, isFields, parseJson } from "./src/values";

const SOURCE = import.meta.dir;
const STOP_MS = 10_000;
const SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"] as const;

/** Runs `wrangler deploy` with these arguments. It writes its own logs to `logs`. */
export type Wrangler = (args: string[], logs: string) => Promise<void>;

/** The complete configuration of the Worker, with nothing left to look up or to build. */
export async function configuration(base: unknown, settingsText: string): Promise<string> {
  const settings = parseJson(settingsText);
  if (!isFields(settings) || !hasExactly(settings, ["domain", "nodes", "receiver", "hermes_url"])) {
    throw new Error("settings need exactly: domain, nodes, receiver, hermes_url");
  }
  const { domain, nodes, receiver } = settings;
  if (typeof domain !== "string" || !/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(domain)) {
    throw new Error("domain is not a host name");
  }
  const HERMES_URL = httpsUrl(settings["hermes_url"]);
  if (HERMES_URL === null) throw new Error("hermes_url needs https and no user");
  const NODES = JSON.stringify(nodes);
  for (const [node, key] of nodeKeys({ NODES })) {
    await importKey(key).catch(() => {
      throw new Error(`the key of ${node} is not usable`);
    });
  }
  const RECEIVER = receiverName({ RECEIVER: receiver });
  if (!isFields(base)) throw new Error("wrangler.jsonc is not an object");
  const complete = {
    ...base,
    main: "index.js",
    no_bundle: true,
    routes: [{ pattern: domain, custom_domain: true }],
    vars: { NODES, RECEIVER, HERMES_URL },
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

/** Only this user can read and write there. It is gone after the action, however it ends. */
async function withDirectory<T>(name: string, action: (path: string) => Promise<T>): Promise<T> {
  const path = await mkdtemp(join(tmpdir(), `control-plane-${name}-`));
  try {
    return await action(path);
  } finally {
    await rm(path, { recursive: true, force: true });
  }
}

export async function deploy(request: Request, run: Wrangler): Promise<string> {
  const base: unknown = Bun.JSONC.parse(await readFile(join(SOURCE, "wrangler.jsonc"), "utf8"));
  const config = await configuration(base, request.settings);
  const secrets = request.apply === undefined ? null : checkedSecrets(request.apply.secrets);
  return withDirectory("build", async (frozen) => {
    const logs = join(frozen, "logs");
    const built = join(frozen, "build");
    await run(["--dry-run", "--outdir", built, "--config", join(SOURCE, "wrangler.jsonc")], logs);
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
      await run(["--dry-run", "--config", configFile], logs);
      return digest;
    }
    if (request.apply.digest !== digest) throw new Error("this is not the approved digest");
    await withDirectory("secret", async (path) => {
      const secretsFile = join(path, "secrets.json");
      await writeFile(secretsFile, secrets, { mode: 0o600 });
      await run(["--config", configFile, "--secrets-file", secretsFile], logs);
    });
    return digest;
  });
}

type Signal = (typeof SIGNALS)[number];

/**
 * Starts wrangler in a process group of its own. A signal stops that group first; then the
 * normal way out removes the files. Its output can hold settings, so it is not shown.
 */
class Runner {
  #child: ChildProcess | null = null;
  signal: Signal | null = null;
  readonly #program: string;

  constructor(program: string) {
    this.#program = program;
  }

  stop(signal: Signal): void {
    this.signal ??= signal;
    this.#kill("SIGTERM");
    setTimeout(() => this.#kill("SIGKILL"), STOP_MS).unref();
  }

  #kill(signal: "SIGTERM" | "SIGKILL"): void {
    const pid = this.#child?.pid;
    if (pid === undefined) return;
    try {
      process.kill(-pid, signal);
    } catch {
      // It has already ended.
    }
  }

  readonly run: Wrangler = async (args, logs) => {
    if (this.signal !== null) throw new Error("interrupted");
    const child = spawn(this.#program, ["deploy", ...args], {
      detached: true,
      stdio: ["ignore", "pipe", "pipe"],
      env: {
        ...process.env,
        WRANGLER_LOG_PATH: logs,
        WRANGLER_SEND_METRICS: "false",
        WRANGLER_HIDE_BANNER: "true",
      },
    });
    this.#child = child;
    const codes: string[] = [];
    const listen = (text: string) => codes.push(...(text.match(/\[code: \d+\]/g) ?? []));
    child.stdout.setEncoding("utf8").on("data", listen);
    child.stderr.setEncoding("utf8").on("data", listen);
    const status = await new Promise<number | null>((resolve, reject) => {
      child.once("error", () => reject(new Error("wrangler did not start")));
      child.once("close", resolve);
    });
    this.#child = null;
    if (this.signal !== null) throw new Error("interrupted");
    if (status !== 0) {
      throw new Error(`wrangler failed: exit ${status} ${[...new Set(codes)].join(" ")}`.trim());
    }
  };
}

export async function main(args: string[], program: string): Promise<number> {
  const { values } = parseArgs({
    args,
    options: {
      settings: { type: "string" },
      apply: { type: "string" },
      secrets: { type: "string" },
    },
  });
  const runner = new Runner(program);
  for (const signal of SIGNALS) process.on(signal, () => runner.stop(signal));
  try {
    if (values.settings === undefined) throw new Error("--settings is needed");
    const settings = await readFile(values.settings, "utf8");
    if (values.apply === undefined) {
      console.log(`digest: ${await deploy({ settings }, runner.run)}\nNothing was deployed.`);
      return 0;
    }
    if (values.secrets === undefined) throw new Error("--secrets is needed");
    const secrets = await readFile(values.secrets, "utf8");
    const digest = await deploy({ settings, apply: { digest: values.apply, secrets } }, runner.run);
    console.log(`deployed: ${digest}`);
    return 0;
  } catch (error) {
    console.error(error instanceof Error ? error.message : "failed");
    return runner.signal === null ? 1 : 128 + constants.signals[runner.signal];
  }
}

if (import.meta.main) {
  process.exit(await main(process.argv.slice(2), join(SOURCE, "node_modules/.bin/wrangler")));
}
