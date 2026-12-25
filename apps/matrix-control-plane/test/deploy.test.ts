import { expect, test } from "bun:test";
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { checkedSecrets, configuration, deploy } from "../deploy";
import { isFields } from "../src/values";
import { newKey } from "./fixtures";

const settings = JSON.stringify({
  domain: "control.example.com",
  nodes: { "home-1": newKey().pinned },
  receiver: "hermes",
  hermes_url: "https://hermes.example.com/api/events",
});
const secrets = '{"HERMES_TOKEN":"planted-token"}';

/** Stands for wrangler: a build gives `source`, a deployment stores what it would send. */
class FakeWrangler {
  source = "first";
  readonly sent: string[] = [];
  builds = 0;

  readonly run = async (args: string[]): Promise<void> => {
    expect(args.join(" ")).not.toContain("planted-token");
    const after = (flag: string) => args[args.indexOf(flag) + 1] ?? "";
    if (args.includes("--outdir")) {
      this.builds++;
      await mkdir(after("--outdir"), { recursive: true });
      await Bun.write(join(after("--outdir"), "index.js"), this.source);
      // Somebody edits the sources right after the build that is checked.
      this.source += " changed";
      return;
    }
    if (args.includes("--dry-run")) return;
    const config: unknown = JSON.parse(await readFile(after("--config"), "utf8"));
    if (!isFields(config)) throw new Error("no configuration");
    expect(config).toMatchObject({ no_bundle: true, workers_dev: false, main: "index.js" });
    expect(await readFile(after("--secrets-file"), "utf8")).toBe(secrets);
    this.sent.push(await readFile(join(dirname(after("--config")), "index.js"), "utf8"));
  };
}

test("exactly the build of the approved digest is sent", async () => {
  const digest = await deploy({ settings }, new FakeWrangler().run);
  const cloud = new FakeWrangler();
  expect(await deploy({ settings, apply: { digest, secrets } }, cloud.run)).toBe(digest);
  expect(cloud.sent).toEqual(["first"]);
  expect(cloud.builds).toBe(1);
});

test("another build or other settings are refused before anything is sent", async () => {
  const digest = await deploy({ settings }, new FakeWrangler().run);
  const cloud = new FakeWrangler();
  const log = settings.replace('"hermes"', '"log"');
  await expect(deploy({ settings: log, apply: { digest, secrets } }, cloud.run)).rejects.toThrow();
  cloud.source = "other";
  await expect(deploy({ settings, apply: { digest, secrets } }, cloud.run)).rejects.toThrow();
  expect(cloud.sent).toEqual([]);
});

test("the secrets file has one token and nothing else, and errors do not show it", () => {
  expect(checkedSecrets(secrets)).toBe(secrets);
  for (const wrong of [
    "",
    "HERMES_TOKEN=planted-token",
    "{}",
    '{"HERMES_TOKEN":""}',
    '{"HERMES_TOKEN":" "}',
    '{"HERMES_TOKEN":["planted-token"]}',
    '{"HERMES_TOKEN":"planted-token\\n"}',
    '{"HERMES_TOKEN":"planted-token","NODES":"{}"}',
    '{"OTHER":"planted-token"}',
  ]) {
    let message = "";
    try {
      checkedSecrets(wrong);
    } catch (error) {
      message = String(error);
    }
    expect(message).toContain("needs exactly one");
    expect(message).not.toContain("planted");
  }
});

test("a key that is no point on the curve and a URL with a user are refused", async () => {
  const good = { "home-1": newKey().pinned };
  const change = (part: object) =>
    configuration({}, JSON.stringify({ ...JSON.parse(settings), nodes: good, ...part }));
  await expect(change({})).resolves.toContain("home-1");
  await expect(change({ nodes: { "home-1": `B${"A".repeat(86)}` } })).rejects.toThrow("home-1");
  for (const hermes_url of [
    "http://hermes.example.com/",
    "https://user@hermes.example.com/",
    "https://:planted@hermes.example.com/",
    "https://",
    "hermes.example.com",
  ]) {
    await expect(change({ hermes_url })).rejects.toThrow("hermes_url");
  }
});

for (const [signal, code] of [
  ["SIGINT", 130],
  ["SIGTERM", 143],
] as const) {
  test(`${signal} stops wrangler, then removes all files, and nothing private is shown`, async () => {
    const outside = await mkdtemp(join(tmpdir(), "deploy-test-"));
    try {
      const file = async (name: string, text: string) => {
        await writeFile(join(outside, name), text);
        return join(outside, name);
      };
      const temporary = join(outside, "tmp");
      await mkdir(temporary);
      const trace = await file("trace", "");
      const start = (...more: string[]) =>
        Bun.spawn(
          [process.execPath, join(import.meta.dir, "programs/deploy-with-fake.ts"), ...more],
          {
            env: { ...process.env, TMPDIR: temporary, FAKE_WRANGLER_TRACE: trace },
            stdout: "pipe",
            stderr: "pipe",
          },
        );
      const files = ["--settings", await file("settings.json", settings)];
      const dry = start(...files);
      const shown = await new Response(dry.stdout).text();
      expect(await dry.exited).toBe(0);
      const digest = /^digest: ([0-9a-f]{64})$/m.exec(shown)?.[1] ?? "";
      expect(shown).toBe(`digest: ${digest}\nNothing was deployed.\n`);

      files.push("--secrets", await file("secrets.json", secrets), "--apply", digest);
      const child = start(...files);
      while (!(await readFile(trace, "utf8")).includes("ready")) await Bun.sleep(20);
      expect(await readdir(temporary)).toHaveLength(2);
      child.kill(signal);
      expect(await child.exited).toBe(code);
      const traced = await readFile(trace, "utf8");
      expect(traced).toContain("stopped with secrets.json");
      expect(traced).toContain(`logs ${temporary}/`);
      expect(await readdir(temporary)).toEqual([]);
      expect(await new Response(child.stdout).text()).toBe("");
      expect(await new Response(child.stderr).text()).toBe("interrupted\n");
    } finally {
      await rm(outside, { recursive: true, force: true });
    }
  }, 20_000);
}
