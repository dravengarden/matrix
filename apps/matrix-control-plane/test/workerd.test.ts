// The same program as in the cloud, in the real runtime, with short times.

import { afterAll, beforeAll, expect, test } from "bun:test";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { convertV4MiniflareOptions, Miniflare, Response } from "miniflare";
import type { Timing } from "../src/settings";
import { isFields } from "../src/values";
import { MINUTE, newKey, newReport, signed } from "./fixtures";

const directory = join(import.meta.dir, "..");
const keys = { "home-1": newKey(), "home-2": newKey(), stranger: newKey() };
const times: Timing = {
  late_ms: 500,
  silent_ms: 1500,
  matrix_ms: 60_000,
  steady_ms: 300,
  max_skew_ms: 5 * MINUTE,
  retry_ms: 100,
};

let scratch = "";
let script = "";

beforeAll(async () => {
  scratch = await mkdtemp(join(tmpdir(), "control-plane-"));
  const build = await Bun.build({
    entrypoints: [join(directory, "src/index.ts")],
    external: ["cloudflare:workers"],
  });
  script = (await build.outputs[0]?.text()) ?? "";
});

afterAll(() => rm(scratch, { recursive: true, force: true }));

interface Told {
  readonly id: unknown;
  readonly title: unknown;
}

class Cloud implements AsyncDisposable {
  readonly #options;
  #runtime: Miniflare;
  readonly told: Told[] = [];
  hermes: "up" | "down" | "loses answers" = "up";
  attempts = 0;

  constructor(name: string, change: Partial<Timing> = {}) {
    this.#options = convertV4MiniflareOptions({
      modules: true,
      script,
      compatibilityDate: "2026-06-01",
      durableObjects: { FLEET: { className: "Fleet", useSQLite: true } },
      resourcePersistencePath: join(scratch, name),
      bindings: {
        NODES: JSON.stringify({
          "home-1": keys["home-1"].pinned,
          "home-2": keys["home-2"].pinned,
        }),
        RECEIVER: "hermes",
        HERMES_URL: "https://hermes.example/api/events",
        HERMES_TOKEN: "test",
        TIMING: JSON.stringify({ ...times, ...change }),
      },
      outboundService: async (request) => {
        this.attempts++;
        const event: unknown = await request.json();
        if (this.hermes === "down" || !isFields(event)) return new Response(null, { status: 503 });
        const known = this.told.some(({ id }) => id === event["id"]);
        if (!known) this.told.push({ id: event["id"], title: event["title"] });
        if (this.hermes === "loses answers") return new Response(null, { status: 502 });
        return Response.json({ accepted: true }, { status: 202 });
      },
    });
    this.#runtime = new Miniflare(this.#options);
  }

  get titles(): unknown[] {
    return this.told.map(({ title }) => title);
  }

  async restart(whileDown: () => Promise<unknown> = () => Promise.resolve()): Promise<void> {
    await this.#runtime.dispose();
    await whileDown();
    this.#runtime = new Miniflare(this.#options);
    await this.#runtime.ready;
  }

  url(): Promise<URL> {
    return this.#runtime.ready;
  }

  async post(init: RequestInit): Promise<globalThis.Response> {
    return fetch(new URL("/v1/report", await this.url()), init);
  }

  async report(node: "home-1" | "home-2", at = Date.now()): Promise<unknown> {
    const response = await this.post(signed(newReport(node, at), keys[node]));
    const answer: unknown = await response.json();
    return answer;
  }

  async keepReporting(node: "home-1" | "home-2", ms: number): Promise<void> {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      expect(await this.report(node)).toMatchObject({ accepted: true });
      await Bun.sleep(100);
    }
  }

  async until(done: () => boolean): Promise<void> {
    const end = Date.now() + 8000;
    while (!done()) {
      if (Date.now() > end) throw new Error(`not reached; told: ${JSON.stringify(this.told)}`);
      await Bun.sleep(25);
    }
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.#runtime.dispose();
  }
}

test("silence, return, and a second Home that goes on", async () => {
  await using cloud = new Cloud("silence");
  expect(await cloud.report("home-1")).toEqual({ accepted: true, state: "healthy" });
  await cloud.keepReporting("home-2", 3000);
  expect(cloud.titles).toEqual(["Home is silent: home-1"]);
  expect(await cloud.report("home-1")).toEqual({ accepted: true, state: "back" });
  await cloud.keepReporting("home-1", 700);
  await cloud.until(() => cloud.told.length > 1);
  expect(cloud.titles).toEqual(["Home is silent: home-1", "Home reports again: home-1"]);
}, 20_000);

test("silence that begins while the object is not running is still found", async () => {
  await using cloud = new Cloud("restart");
  await cloud.report("home-1");
  const seen = signed(newReport("home-1", Date.now() + 1), keys["home-1"]);
  expect((await cloud.post(seen)).status).toBe(200);
  await cloud.restart(() => Bun.sleep(2000));
  // Nobody sends a request: the stored timer alone has to wake the object.
  await cloud.until(() => cloud.told.length > 0);
  await cloud.restart();
  expect((await cloud.post(seen)).status).toBe(409);
  await Bun.sleep(1000);
  expect(cloud.titles).toEqual(["Home is silent: home-1"]);
}, 20_000);

test("an alarm survives a receiver that is down and a restart meanwhile", async () => {
  await using cloud = new Cloud("receiver");
  cloud.hermes = "down";
  await cloud.report("home-1");
  await cloud.until(() => cloud.attempts >= 3);
  await cloud.restart();
  // Accepted there, but the answer is lost: the same ID comes again.
  cloud.hermes = "loses answers";
  await cloud.until(() => cloud.told.length > 0);
  const before = cloud.attempts;
  cloud.hermes = "up";
  await cloud.until(() => cloud.attempts > before);
  await Bun.sleep(1500);
  expect(cloud.titles).toEqual(["Home is silent: home-1"]);
  expect(cloud.attempts).toBe(before + 1);
}, 20_000);

test("only a report signed by the node that it names is accepted", async () => {
  await using cloud = new Cloud("identity");
  const report = newReport("home-1", Date.now());
  const good = signed(report, keys["home-1"]);
  const other = JSON.stringify({ ...report, seq: report.seq + 1 });
  for (const wrong of [
    { method: "POST", body: good.body },
    { ...good, body: other },
    signed(report, keys["home-2"]),
    signed(report, keys.stranger),
    signed({ ...report, node: "stranger" }, keys.stranger),
    signed({ ...report, title: "planted" }, keys["home-1"]),
  ]) {
    expect((await cloud.post(wrong)).status).toBe(401);
  }
  expect((await cloud.post({ ...good, body: "x".repeat(2000) })).status).toBe(413);
  expect((await cloud.post({})).status).toBe(405);
  expect((await fetch(new URL("/", await cloud.url()))).status).toBe(404);
  expect((await cloud.post(good)).status).toBe(200);
  expect((await cloud.post(good)).status).toBe(409);
}, 20_000);

async function runReporter(cloud: Cloud, matrix: string, clock = 0): Promise<unknown> {
  const keyFile = join(scratch, "key.pem");
  await writeFile(keyFile, keys["home-1"].pem, { mode: 0o600 });
  // Moves the clock of the reporter only.
  const skew = join(scratch, "skew.ts");
  await writeFile(skew, `const real = Date.now; Date.now = () => real() + ${clock};`);
  const child = Bun.spawn(
    [
      process.execPath,
      "--preload",
      skew,
      join(directory, "home/reporter.ts"),
      "--node=home-1",
      `--cloud=${(await cloud.url()).origin}`,
      `--key-file=${keyFile}`,
      `--matrix-health=${matrix}`,
    ],
    { stdout: "pipe", stderr: "inherit" },
  );
  const text = await new globalThis.Response(child.stdout).text();
  expect(await child.exited).toBe(0);
  const answer: unknown = JSON.parse(text);
  return answer;
}

test("the reporter says how Matrix answers, also with a wrong clock", async () => {
  await using cloud = new Cloud("reporter", { late_ms: MINUTE, silent_ms: 2 * MINUTE });
  let status = 200;
  const matrix = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    // 0 stands for a process that takes the connection and never answers.
    fetch: () =>
      status === 0
        ? new Promise<globalThis.Response>(() => {})
        : new globalThis.Response("", { status }),
    idleTimeout: 60,
  });
  const url = matrix.url.href;
  expect(await runReporter(cloud, url)).toEqual({
    state: "healthy",
    matrix: "ok",
    clock_offset_ms: 0,
  });
  status = 503;
  expect(await runReporter(cloud, url, 3 * 60 * MINUTE)).toMatchObject({ matrix: "failing" });
  expect(await runReporter(cloud, url, -3 * 60 * MINUTE)).toMatchObject({ matrix: "failing" });
  // Back by less than the limit: the number is too low and gets corrected.
  expect(await runReporter(cloud, url, -MINUTE)).toMatchObject({ matrix: "failing" });
  status = 0;
  expect(await runReporter(cloud, url)).toMatchObject({ matrix: "unreachable" });
  await matrix.stop(true);
  expect(await runReporter(cloud, url)).toMatchObject({ matrix: "unreachable" });
}, 40_000);
