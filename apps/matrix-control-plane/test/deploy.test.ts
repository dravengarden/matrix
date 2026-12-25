import { expect, test } from "bun:test";
import { mkdir, readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { checkedSecrets, deploy } from "../deploy";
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
