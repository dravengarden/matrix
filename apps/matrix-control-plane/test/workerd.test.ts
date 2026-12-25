// The same program as in the cloud, in the real runtime, with short times.

import { afterAll, beforeAll, expect, test } from "bun:test";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { convertV4MiniflareOptions, Miniflare, Response } from "miniflare";
import type { Meter } from "./worker/meter";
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
let metered = "";

beforeAll(async () => {
  scratch = await mkdtemp(join(tmpdir(), "control-plane-"));
  const build = async (entry: string) => {
    const { outputs } = await Bun.build({
      entrypoints: [join(directory, entry)],
      external: ["cloudflare:workers"],
    });
    return (await outputs[0]?.text()) ?? "";
  };
  script = await build("src/index.ts");
  metered = await build("test/worker/metered.ts");
});

afterAll(() => rm(scratch, { recursive: true, force: true }));

interface Told {
  readonly id: unknown;
  readonly title: unknown;
}

interface Setup {
  readonly nodes: readonly ("home-1" | "home-2")[];
  readonly receiver: "hermes" | "log";
  readonly timing: Timing;
  /** The program with the counters of test/worker/metered.ts. */
  readonly meter: boolean;
  /** How many reports of one node pass in a minute. */
  readonly node_limit: number;
}

class Cloud implements AsyncDisposable {
  readonly #name: string;
  #setup: Setup = {
    nodes: ["home-1"],
    receiver: "hermes",
    timing: times,
    meter: false,
    node_limit: 1000,
  };
  #runtime: Miniflare;
  readonly told: Told[] = [];
  hermes: "up" | "down" | "loses answers" | "talks too much" = "up";
  attempts = 0;

  constructor(name: string, change: Partial<Setup> = {}) {
    this.#name = name;
    this.#runtime = this.#start(change);
  }

  #start(change: Partial<Setup>): Miniflare {
    this.#setup = { ...this.#setup, ...change };
    const { nodes, receiver, timing, meter, node_limit } = this.#setup;
    return new Miniflare(
      convertV4MiniflareOptions({
        modules: true,
        script: meter ? metered : script,
        compatibilityDate: "2026-06-01",
        durableObjects: { FLEET: { className: "Fleet", useSQLite: true } },
        resourcePersistencePath: join(scratch, this.#name),
        ratelimits: {
          ADDRESS_LIMIT: { namespace_id: "1", simple: { limit: 1000, period: 60 } },
          NODE_LIMIT: { namespace_id: "2", simple: { limit: node_limit, period: 60 } },
        },
        bindings: {
          NODES: JSON.stringify(Object.fromEntries(nodes.map((node) => [node, keys[node].pinned]))),
          RECEIVER: receiver,
          HERMES_URL: "https://hermes.example/api/events",
          HERMES_TOKEN: "test",
          TIMING: JSON.stringify(timing),
        },
        outboundService: async (request) => {
          this.attempts++;
          const event: unknown = await request.json();
          if (this.hermes === "down" || !isFields(event)) {
            return new Response(null, { status: 503 });
          }
          const known = this.told.some(({ id }) => id === event["id"]);
          if (!known) this.told.push({ id: event["id"], title: event["title"] });
          if (this.hermes === "loses answers") return new Response(null, { status: 502 });
          const text = this.hermes === "talks too much" ? "x".repeat(5000) : "";
          return Response.json({ accepted: true, text }, { status: 202 });
        },
      }),
    );
  }

  async meter(): Promise<Meter> {
    const objects = await this.#runtime.getDurableObjectNamespace("FLEET");
    const response = await objects.get(objects.idFromName("fleet")).fetch("https://meter/");
    const answer = await response.json();
    return answer as Meter;
  }

  /** What the cron trigger of the deployment does. */
  async cron(): Promise<void> {
    await (await this.#runtime.getWorker()).scheduled({ cron: "*/5 * * * *" });
  }

  get titles(): unknown[] {
    return this.told.map(({ title }) => title);
  }

  /** Also what a deployment with other settings does. */
  async restart(change: Partial<Setup> = {}, down_ms = 0): Promise<void> {
    await this.#runtime.dispose();
    await Bun.sleep(down_ms);
    this.#runtime = this.#start(change);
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
  await using cloud = new Cloud("silence", { nodes: ["home-1", "home-2"] });
  expect(await cloud.report("home-1")).toEqual({ accepted: true, state: "healthy" });
  await cloud.keepReporting("home-2", 3000);
  expect(cloud.titles).toEqual(["Home is silent: home-1"]);
  expect(await cloud.report("home-1")).toEqual({ accepted: true, state: "back" });
  await cloud.keepReporting("home-1", 700);
  await cloud.until(() => cloud.told.length > 1);
  expect(cloud.titles).toEqual(["Home is silent: home-1", "Ended: Home is silent: home-1"]);
}, 20_000);

test("silence that begins while the object is not running is still found", async () => {
  await using cloud = new Cloud("restart");
  await cloud.report("home-1");
  const seen = signed(newReport("home-1", Date.now() + 1), keys["home-1"]);
  expect((await cloud.post(seen)).status).toBe(200);
  await cloud.restart({}, 2000);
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
  await using cloud = new Cloud("identity", { nodes: ["home-1", "home-2"] });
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

test("another receiver gets only new alarms; Hermes still gets what it was owed", async () => {
  await using cloud = new Cloud("receivers");
  cloud.hermes = "down";
  await cloud.report("home-1");
  await cloud.until(() => cloud.attempts > 0);
  await cloud.restart({ receiver: "log" });
  await Bun.sleep(500);
  cloud.hermes = "up";
  await cloud.until(() => cloud.told.length > 0);
  expect(cloud.titles).toEqual(["Home is silent: home-1"]);
}, 20_000);

test("a silent Home that is taken out of the settings ends its incident", async () => {
  await using cloud = new Cloud("removed", { nodes: ["home-1", "home-2"] });
  await cloud.report("home-1");
  await cloud.report("home-2");
  await cloud.until(() => cloud.told.length === 2);
  // home-2 is silent too: no report and no timer comes any more.
  await cloud.restart({ nodes: ["home-2"] });
  await cloud.cron();
  await cloud.until(() => cloud.told.length > 2);
  expect(cloud.titles[2]).toBe("Ended: Home is silent: home-1");
}, 20_000);

test("a Home that is in the settings and never reports is an alarm", async () => {
  await using cloud = new Cloud("never", { nodes: ["home-1", "home-2"] });
  await cloud.cron();
  // A wrong key: the request is refused before it reaches the object.
  const wrong = signed(newReport("home-1", Date.now()), keys.stranger);
  expect((await cloud.post(wrong)).status).toBe(401);
  await cloud.until(() => cloud.told.length === 2);
  await cloud.cron();
  await cloud.cron();
  await cloud.keepReporting("home-1", 700);
  await cloud.until(() => cloud.told.length > 2);
  expect(cloud.titles.toSorted()).toEqual([
    "Ended: Home has never reported: home-1",
    "Home has never reported: home-1",
    "Home has never reported: home-2",
  ]);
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
  await using cloud = new Cloud("reporter", {
    timing: { ...times, late_ms: MINUTE, silent_ms: 2 * MINUTE },
  });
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

test("the object sleeps between events and loses nothing by it", async () => {
  await using cloud = new Cloud("sleep", {
    meter: true,
    timing: { ...times, late_ms: 13_000, silent_ms: 14_000, retry_ms: 13_000 },
  });
  // The runtime puts an idle object away after ten seconds, if nothing keeps it awake.
  let { instance } = await cloud.meter();
  const sleep = async () => {
    await Bun.sleep(11_500);
    const awake = await cloud.meter();
    expect(awake.instance).not.toBe(instance);
    instance = awake.instance;
  };

  // Between two reports.
  const first = signed(newReport("home-1", Date.now()), keys["home-1"]);
  expect((await cloud.post(first)).status).toBe(200);
  await sleep();
  expect((await cloud.post(first)).status).toBe(409);
  expect(await cloud.report("home-1")).toEqual({ accepted: true, state: "healthy" });

  // With an open incident and an alarm that is owed: the stored timer delivers it.
  cloud.hermes = "down";
  await Bun.sleep(12_000);
  await cloud.until(() => cloud.attempts === 1);
  await sleep();
  cloud.hermes = "up";
  await cloud.until(() => cloud.told.length === 1);

  // With an open incident that has been told.
  await sleep();
  expect(await cloud.report("home-1")).toEqual({ accepted: true, state: "back" });
  await cloud.keepReporting("home-1", 700);
  await cloud.until(() => cloud.told.length === 2);
  expect(cloud.titles).toEqual(["Home is silent: home-1", "Ended: Home is silent: home-1"]);
}, 90_000);

test("the rows of a report, a look and a failed attempt are those of the cost table", async () => {
  await using cloud = new Cloud("meter", {
    meter: true,
    timing: { ...times, late_ms: MINUTE, silent_ms: 2 * MINUTE },
  });
  await cloud.report("home-1");
  const spent = async (action: () => Promise<unknown>) => {
    const { read, written } = await cloud.meter();
    await action();
    const after = await cloud.meter();
    return { read: after.read - read, written: after.written - written };
  };
  const report = await spent(() => cloud.report("home-1"));
  const look = await spent(() => cloud.cron());
  expect(report).toEqual({ read: 7, written: 1 });
  expect(look).toEqual({ read: 4, written: 0 });
  cloud.hermes = "down";
  await cloud.restart({ timing: { ...times, late_ms: 1, silent_ms: 2, retry_ms: 1500 } });
  await cloud.cron();
  await cloud.until(() => cloud.attempts === 1);
  await Bun.sleep(300);
  const attempt = await spent(() =>
    cloud.until(() => cloud.attempts === 2).then(() => Bun.sleep(300)),
  );
  expect(attempt).toEqual({ read: 10, written: 2 });
}, 30_000);

test("a node above its limit gets 429, and the others go on", async () => {
  await using cloud = new Cloud("limit", { nodes: ["home-1", "home-2"], node_limit: 10 });
  const statuses: number[] = [];
  for (let n = 0; n < 25; n++) {
    const report = signed(newReport("home-1", Date.now()), keys["home-1"]);
    statuses.push((await cloud.post(report)).status);
    await Bun.sleep(2);
  }
  expect(statuses.slice(0, 5)).toEqual([200, 200, 200, 200, 200]);
  expect(statuses.filter((status) => status === 200).length).toBeLessThanOrEqual(20);
  expect(statuses).toContain(429);
  expect(await cloud.report("home-2")).toMatchObject({ accepted: true });
}, 20_000);

test("an answer of Hermes that is too long is not read to its end and accepts nothing", async () => {
  await using cloud = new Cloud("long", { meter: true });
  cloud.hermes = "talks too much";
  await cloud.report("home-1");
  await cloud.until(() => cloud.attempts === 1);
  await Bun.sleep(300);
  expect((await cloud.meter()).owed).toBe(1);
}, 20_000);
