// Waiting times of a person on a slow line. Started by stand.sh inside its network.
// measure.mts [line...] [case...] [phone|desktop|webkit] [rounds=N]
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { appendFileSync, mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as pause } from "node:timers/promises";
import { chromium, webkit, type BrowserContext, type Locator, type Page, type Request } from "playwright";

/** Round trip and its spread in ms, loss in each direction in %, speed in Mbit/s. */
const lines = {
  near: { trip: 20, spread: 0, loss: 0, speed: 100 },
  200: { trip: 200, spread: 0, loss: 0, speed: 20 },
  400: { trip: 400, spread: 100, loss: 0, speed: 20 },
  800: { trip: 800, spread: 100, loss: 0, speed: 20 },
  "200loss1": { trip: 200, spread: 0, loss: 1, speed: 20 },
  "200loss5": { trip: 200, spread: 0, loss: 5, speed: 20 },
  thin: { trip: 200, spread: 0, loss: 0, speed: 1 },
  // Measured from here at the peak: 40 to 90 KB/s, 340 to 740 ms.
  evening: { trip: 400, spread: 150, loss: 1, speed: 0.6 },
} as const;
type Line = `${keyof typeof lines}`;
const names = ["cold", "warm", "unread", "read", "send", "stop", "approve", "picture", "stream", "cut3", "cut15", "back", "find"] as const;
type Name = (typeof names)[number];

const { NEAR = "", OUT = "", SPKI = "" } = process.env;
const chosen = process.argv.slice(2);
const rounds = Number(chosen.find((arg) => arg.startsWith("rounds="))?.slice(7) ?? 3);
const pick = <T extends string>(all: readonly T[], other: readonly T[]): readonly T[] => {
  const some = all.filter((name) => chosen.includes(name));
  return some.length ? some : other;
};
const url = "https://service.invalid/";
const session = (n: number) => "n-t" + String(n).padStart(7, "0");

const tc = (side: "near" | "far", dev: string, { trip, spread, loss, speed }: (typeof lines)[Line] | { trip: number; spread: number; loss: number; speed: number }) => {
  const args = ["tc", "qdisc", "replace", "dev", dev, "root", "netem", "limit", "20000", "delay", `${trip / 2}ms`,
    ...(spread ? [`${spread / 2}ms`] : []), ...(loss ? ["loss", `${loss}%`] : []), "rate", `${speed}mbit`];
  if (side === "far") execFileSync(args[0]!, args.slice(1));
  else execFileSync("nsenter", ["-t", NEAR, "-n", ...args]);
};
function shape(line: Line): void {
  for (const [side, dev] of [["near", "s1"], ["far", "c1"]] as const) tc(side, dev, lines[line]);
  for (const [side, dev] of [["near", "s2"], ["far", "c2"]] as const) tc(side, dev, { trip: 120, spread: 0, loss: 0, speed: 20 });
}
async function cut(line: Line, ms: number): Promise<void> {
  for (const [side, dev] of [["near", "s1"], ["far", "c1"]] as const) tc(side, dev, { ...lines[line], loss: 100 });
  await pause(ms);
  shape(line);
}
const bytes = () => ({ up: Number(net("c1")[1]), down: Number(net("c1")[0]) });
/** Received and sent bytes. /sys shows the namespace that mounted it, /proc the own one. */
function net(dev: string): readonly [number, number] {
  const row = readFileSync("/proc/net/dev", "utf8").split("\n").find((text) => text.trim().startsWith(dev + ":"));
  const cells = (row ?? "").split(":")[1]?.trim().split(/\s+/).map(Number) ?? [];
  return [cells[0] ?? 0, cells[8] ?? 0];
}

interface Asked { path: string; from: number; to: number }
/** Requests to the service, and the longest chain of them one after the other. */
class Watched {
  rows = new Map<Request, Asked>();
  constructor(context: BrowserContext) {
    const at = (request: Request) => {
      const row = this.rows.get(request);
      if (row) row.to = Date.now();
    };
    context.on("request", (request) => {
      const { host, pathname } = new URL(request.url());
      if (host !== "service.invalid" || request.serviceWorker()) return;
      let tag = "";
      try { tag = String((JSON.parse(request.postData() ?? "{}") as { tag?: string }).tag ?? ""); } catch { /* bytes */ }
      this.rows.set(request, { path: pathname.replace(/[0-9a-f]{40,}/, "…") + (tag && " " + tag), from: Date.now(), to: Infinity });
    });
    context.on("requestfinished", at);
    context.on("requestfailed", at);
  }
  /** Whether the open conversation comes as a stream at this moment. */
  streams(at: number): boolean {
    return [...this.rows.values()].some((row) => row.path === "/v1/transcript/follow" && row.from < at && row.to > at);
  }
  since(from: number, to: number) {
    const rows = [...this.rows.values()].filter((row) => row.from >= from && row.from <= to && row.path !== "/v1/watch")
      .sort((a, b) => a.to - b.to);
    let chain = 0;
    let end = -Infinity;
    for (const row of rows) if (row.from >= end && row.to <= to + 50) { chain++; end = row.to; }
    return { requests: rows.length, chain, paths: rows.sort((a, b) => a.from - b.from).map((row) => `${row.from - from}-${row.to === Infinity ? "" : row.to - from} ${row.path}`) };
  }
}

type Kind = "phone" | "desktop" | "webkit";
const editor = (page: Page, phone: boolean): Locator =>
  (phone ? page.locator("[data-mobile-primary-composer] :is(textarea[data-mobile-native-textarea], [contenteditable=true])")
    : page.locator("[data-desktop-region='prompt.composer'] [contenteditable=true]")).filter({ visible: true }).first();
async function type(page: Page, phone: boolean, text: string): Promise<void> {
  await editor(page, phone).click();
  if (!phone) {
    await page.keyboard.press("Escape");
    await page.keyboard.press("i");
  }
  await page.keyboard.insertText(text);
}
async function press(page: Page, phone: boolean): Promise<void> {
  if (phone) await page.getByRole("button", { name: /^send$/i }).first().click();
  else await page.keyboard.press("Enter");
}
/** Milliseconds from `start` until the page says so. Asked in the page, every 20 ms. */
async function seen(page: Page, start: number, check: string, limit = 45_000): Promise<number> {
  await page.waitForFunction(check, undefined, { polling: 20, timeout: limit });
  return Date.now() - start;
}
const shown = (text: string, id?: string) => `[...document.querySelectorAll(${JSON.stringify(id ? `[data-transcript-session="${id}"]` : "[data-transcript-session]")})].some(node => node.getClientRects().length && node.innerText.includes(${JSON.stringify(text)}))`;
const live = `globalThis.matrixNewAccess === "ready" && globalThis.slowLive === true`;
const settled = `!/Saving…|Sending…|Delivery unconfirmed/.test(document.body.innerText)`;
const rowShown = `[...document.querySelectorAll('[data-desktop-item^="n-"], [data-session-id^="n-"], [data-session-row]')].some(node => node.getClientRects().length)`;

async function start(kind: Kind, dir: string): Promise<{ context: BrowserContext; page: Page; watched: Watched }> {
  const phone = kind !== "desktop";
  const engine = kind === "webkit" ? webkit : chromium;
  const context = await engine.launchPersistentContext(dir, {
    args: kind === "webkit" ? [] : ["--no-sandbox", `--ignore-certificate-errors-spki-list=${SPKI}`],
    ...(kind === "webkit" ? { ignoreHTTPSErrors: true } : {}),
    bypassCSP: true, isMobile: phone, hasTouch: phone,
    viewport: phone ? { width: 390, height: 844 } : { width: 1400, height: 920 },
  });
  context.setDefaultTimeout(45_000);
  await context.addCookies([{ name: "__Host-session", value: "synthetic", url, secure: true, httpOnly: true, sameSite: "Lax" }]);
  await context.addInitScript(() => {
    addEventListener("matrix-connected", () => Object.assign(globalThis, { slowLive: true }));
    addEventListener("matrix-new-access", () => { if (Reflect.get(globalThis, "matrixNewAccess") !== "ready") Object.assign(globalThis, { slowLive: false }); });
  });
  const watched = new Watched(context);
  return { context, page: context.pages()[0] ?? await context.newPage(), watched };
}

let count = Date.now() % 100_000;
async function measure(line: Line, kind: Kind, round: number, wanted: readonly Name[]): Promise<void> {
  const phone = kind !== "desktop";
  const dir = mkdtempSync(join(tmpdir(), "slow-"));
  shape(line);
  let { context, page, watched } = await start(kind, dir);
  const report = (name: string, from: number, before: { up: number; down: number }, values: Record<string, number>) => {
    const now = bytes();
    const { requests, chain, paths } = watched.since(from, Date.now());
    const row = { line, kind, round, name, ...values, chain, requests, up: now.up - before.up, down: now.down - before.down };
    console.log(JSON.stringify(row));
    appendFileSync(join(OUT, "rows.jsonl"), JSON.stringify(row) + "\n");
    appendFileSync(join(OUT, "paths.jsonl"), JSON.stringify({ line, kind, round, name, stream: watched.streams(from), paths }) + "\n");
  };
  const step = async (name: Name, run: () => Promise<void>) => {
    if (!wanted.includes(name)) return;
    try {
      await run();
    } catch (error) {
      await page.screenshot({ path: join(OUT, `failed-${line}-${kind}-${name}-${round}.png`) }).catch(() => undefined);
      console.log("FAILED", line, kind, round, name, String(error).split("\n")[0], await page.evaluate(`JSON.stringify([document.body.innerText.match(/.{0,40}(Saving…|Sending…|Delivery unconfirmed).{0,40}/)?.[0], [...document.querySelectorAll("button")].filter(b => b.getClientRects().length && /stop|cancel/i.test(b.ariaLabel || b.innerText)).map(b => [b.ariaLabel || b.innerText, b.disabled])])`).catch(() => ""), error instanceof Error ? error.stack?.match(/measure.mts:\d+/g)?.join(" ") : "");
      appendFileSync(join(OUT, "rows.jsonl"), JSON.stringify({ line, kind, round, name, failed: true }) + "\n");
      await page.screenshot({ path: join(OUT, `${line}-${kind}-${name}-${round}.png`) }).catch(() => undefined);
    }
  };
  const says = async (id: string) => page.waitForFunction(shown("begins", id));
  try {
    // The first open installs the app, the others need it.
    let from = Date.now();
    let before = bytes();
    await page.goto(url + "?session=" + session(0), { waitUntil: "commit" });
    const text = await seen(page, from, shown("begins", session(0)));
    const isLive = await seen(page, from, live);
    if (wanted.includes("cold")) report("cold", from, before, { text, live: isLive });
    await page.waitForFunction(() => navigator.serviceWorker.controller?.state === "activated");
    await pause(6000);
    await step("warm", async () => {
      await context.close();
      ({ context, page, watched } = await start(kind, dir));
      from = Date.now(); before = bytes();
      await page.goto(url + "?session=" + session(0), { waitUntil: "commit" });
      const text = await seen(page, from, shown("begins", session(0)));
      report("warm", from, before, { text, live: await seen(page, from, live) });
      await pause(4000);
    });
    const go = async (id: string) => {
      if (phone) {
        await page.getByRole("button", { name: /^Open sessions$/ }).click();
        await pause(500);
      }
      const row = page.locator(`[data-desktop-item="${id}"], [data-session-id="${id}"], [data-mobile-session="${id}"], [data-item-id="${id}"]`).filter({ visible: true }).first();
      from = Date.now(); before = bytes();
      await row.click();
    };
    await step("unread", async () => {
      await go(session(1));
      const text = await seen(page, from, shown("begins", session(1)));
      report("unread", from, before, { text });
      await pause(3000);
    });
    await step("read", async () => {
      await go(session(0));
      report("read", from, before, { text: await seen(page, from, shown("begins", session(0))) });
      await pause(3000);
    });
    const send = async (words: string) => {
      const mark = `mark${++count}`;
      await type(page, phone, `${mark} ${words}`);
      if (!phone) {
        await page.keyboard.press("Control+Enter");
        await page.locator("[role=menuitem][data-delivery-command=next]").waitFor();
      }
      from = Date.now(); before = bytes();
      await press(page, phone);
      const own = await seen(page, from, shown(mark));
      const taken = await seen(page, from, settled);
      return { own, taken };
    };
    const quiet = async () => {
      await page.waitForFunction(`![...document.querySelectorAll("button")].some(b => b.getClientRects().length && !b.disabled && /^(Stop|Stop current.*|cancel)$/i.test(b.ariaLabel || b.innerText))`, undefined, { timeout: 90_000 });
      await pause(2000);
    };
    await step("send", async () => {
      await send("wake up");
      await pause(6000);
      await quiet();
      const times = await send("say something");
      const first = await seen(page, from, `document.body.innerText.split("mark${count}").at(-1).includes("begins")`);
      report("send", from, before, { ...times, first });
      await pause(4000);
      await quiet();
    });
    // The last word shown of the running answer, by its number.
    const word = () => `Number(([...document.querySelectorAll('[data-transcript-session="${session(0)}"]')].map((node) => node.innerText).join(" ").match(/flow${count}x[0-9]+/g) ?? ["x0"]).at(-1).split("x")[1])`;
    const stopButton = () => page.getByRole("button", { name: phone ? /^cancel$/i : /^Stop current/i }).and(page.locator(":enabled")).filter({ visible: true }).first();
    await step("stream", async () => {
      await send("talk long");
      await page.waitForFunction(shown(`flow${count}x5 `));
      const lags: number[] = [];
      from = Date.now(); before = bytes();
      // Word n leaves the Machine at n x 50 ms. The earliest arrival is the measure.
      const arrivals: number[] = [];
      while (Date.now() - from < 12_000) {
        const n = Number(await page.evaluate(word()));
        arrivals.push(Date.now() - n * 50);
        await pause(50);
      }
      const best = Math.min(...arrivals);
      for (const at of arrivals) lags.push(at - best);
      lags.sort((a, b) => a - b);
      report("stream", from, before, { behind: lags[Math.floor(lags.length / 2)] ?? 0, worst: lags.at(-1) ?? 0 });
    });
    for (const [name, ms] of [["cut3", 3000], ["cut15", 15_000]] as const)
      await step(name, async () => {
        if (!(await stopButton().isVisible())) {
          await send("talk long");
          await page.waitForFunction(shown(`flow${count}x5 `));
        }
        const old = Number(await page.evaluate(word()));
        const at = Date.now();
        await cut(line, ms);
        from = Date.now(); before = bytes();
        // What was said during the cut, up to its end.
        const want = Math.min(1190, old + Math.floor((from - at) / 50));
        const text = await seen(page, from, `${word()} >= ${want}`);
        const isLive = await seen(page, from, `${live} && !/Offline|Reconnecting|Waiting for connection/i.test(document.body.innerText)`);
        report(name, from, before, { text, live: isLive });
        await pause(3000);
      });
    await step("stop", async () => {
      // The answer of the cuts lasts a minute and could end under the hand.
      await quiet();
      await send("talk long");
      await page.waitForFunction(shown(`flow${count}x5 `));
      await stopButton().click();
      const yes = page.getByRole("dialog").getByRole("button", { name: /stop/i }).filter({ visible: true }).last();
      await yes.waitFor();
      from = Date.now(); before = bytes();
      await yes.click();
      const machine = async () => {
        for (;;) {
          if (Date.now() - from > 45_000) throw new Error("Stop did not reach the Machine");
          const stop = readFileSync(join(OUT, "service.log"), "utf8").split("\n").findLast((text) => text.includes("cancel_turn"));
          const time = Number(stop?.split(" ")[1] ?? 0);
          if (time > from) return time - from;
          await pause(20);
        }
      };
      const [reached] = await Promise.all([machine()]);
      await stopButton().waitFor({ state: "hidden" });
      report("stop", from, before, { reached, shown: Date.now() - from });
      await pause(3000);
      await quiet();
    });
    await step("approve", async () => {
      await send("may I run the tests");
      const card = page.locator('[data-approval-target^="permission:"]').filter({ visible: true }).first();
      await card.waitFor();
      await pause(1000);
      from = Date.now(); before = bytes();
      await card.getByRole("button", { name: /Allow once|Yes/i }).first().click();
      await card.waitFor({ state: "hidden" });
      const gone = Date.now() - from;
      report("approve", from, before, { gone, first: await seen(page, from, shown("APPROVED")) });
      await pause(3000);
      await quiet();
    });
    await step("picture", async () => {
      const [picker] = await Promise.all([page.waitForEvent("filechooser"), page.getByRole("button", { name: /attach image or file/i }).first().click()]);
      const noise = Buffer.alloc(900_000);
      for (let i = 0, seed = count + 1; i < noise.length; i++) noise[i] = (seed = (seed * 48_271) % 2_147_483_647) & 255;
      const head = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==", "base64");
      await picker.setFiles({ name: "photo.png", mimeType: "image/png", buffer: Buffer.concat([head, noise]) });
      await pause(1500);
      const times = await send("look at this");
      report("picture", from, before, times);
      await pause(4000);
      await quiet();
    });
    // Up to the first message of a conversation of 28 turns, as fast as a hand scrolls.
    await step("back", async () => {
      await go(session(4));
      await page.waitForFunction(shown("begins", session(4)));
      await pause(4000);
      await page.locator(`[data-transcript-session="${session(4)}"]`).filter({ visible: true }).first().hover();
      from = Date.now(); before = bytes();
      const first = shown("Please work on module 4 and repair", session(4));
      while (!await page.evaluate(first)) {
        if (Date.now() - from > 90_000) throw new Error("the first message does not come");
        await page.mouse.wheel(0, -4000);
        await pause(100);
      }
      report("back", from, before, { text: Date.now() - from });
      await pause(1000);
    });
    // A word of the first message, which is not loaded, and the way to it.
    await step("find", async () => {
      if (phone) return;
      await page.reload({ waitUntil: "commit" });
      await page.waitForFunction(live);
      await go(session(4));
      await page.waitForFunction(shown("begins", session(4)));
      await pause(4000);
      await page.locator("[data-message-jump-trigger]").filter({ visible: true }).first().click();
      const field = page.locator("[data-message-jump-popover] input");
      await field.waitFor();
      from = Date.now(); before = bytes();
      await field.pressSequentially("repair the failing");
      const hit = page.locator("[data-found-message]").first();
      await hit.waitFor();
      const found = Date.now() - from;
      const at = Date.now();
      await hit.click();
      await seen(page, at, `[...document.querySelectorAll('[data-transcript-session="${session(4)}"] [data-key]')].some(row => { const box = row.getBoundingClientRect(); return box.bottom > 60 && box.top < innerHeight - 60 && row.innerText.includes("Please work on module 4 and repair"); })`, 120_000);
      report("find", from, before, { found, there: Date.now() - at });
      await page.screenshot({ path: join(OUT, `${line}-${kind}-find-${round}.png`) });
    });
  } finally {
    await context.close().catch(() => undefined);
  }
}

// Observe the page's own NDJSON, without replacing fetch or opening a second stream.
async function watchDelivery(page: Page, sessionId: string) {
  const cdp = await page.context().newCDPSession(page);
  const streams = new Map<string, Buffer[]>();
  await cdp.send("Network.enable");
  cdp.on("Network.responseReceived", ({ requestId, response }) => {
    if (response.url !== url + "v1/transcript/follow" || response.status !== 200) return;
    const chunks: Buffer[] = [];
    streams.set(requestId, chunks);
    void cdp.send("Network.streamResourceContent", { requestId }).then(({ bufferedData }) => {
      chunks.unshift(Buffer.from(bufferedData, "base64"));
    }).catch(() => streams.delete(requestId));
  });
  cdp.on("Network.dataReceived", ({ requestId, data }) => {
    if (data) streams.get(requestId)?.push(Buffer.from(data, "base64"));
  });
  return async (operation: string) => {
    for (let i = 0; i < 100; i++) {
      for (const chunks of streams.values()) {
        for (const line of Buffer.concat(chunks).toString().split("\n").slice(0, -1)) {
          const { record } = JSON.parse(line);
          if (record?.summary.session !== sessionId) continue;
          const item = record.items.find((row: { prompt: string }) => row.prompt === operation);
          if (!item || !["held", "delivered"].includes(item.state.tag)) continue;
          console.log("follow", operation, item.state.tag, record.queue.prompts);
          assert.equal(item.state.tag, "delivered");
          assert.equal(item.text, "");
          assert.deepEqual(record.queue.prompts, []);
          return;
        }
      }
      await pause(50);
    }
    assert.fail("Missing delivered prompt in the page's follow stream");
  };
}

// Run alone against a freshly seeded ledger. Keep failures fatal, unlike timing samples.
async function queueRows(walk = false): Promise<void> {
  shape("near");
  const { context, page } = await start("desktop", mkdtempSync(join(tmpdir(), "queue-")));
  const id = session(0);
  const queue = page.locator('[data-composer-action="companion-queue"]');
  try {
    const counts: string[] = [];
    const streamed = JSON.parse(process.env.SLOW_CONFIG ?? "{}").transcript_follow === true
      ? await watchDelivery(page, id) : undefined;
    for (const phase of ["fresh", "reload"]) {
      const history = page.waitForResponse((response) => {
        const request = response.request();
        return response.url().endsWith("/v1/commands") && response.ok() &&
          request.headers()["matrix-reads"]?.includes("queue_only") === true &&
          request.postDataJSON().tag === "history" && request.postDataJSON().session === id;
      });
      if (phase === "fresh") await page.goto(url + "?session=" + id, { waitUntil: "commit" });
      else await page.reload({ waitUntil: "commit" });
      const record = await (await history).json();
      await page.waitForFunction(live);
      await page.waitForFunction(shown("begins", id));
      const count = await queue.innerText();
      const states = record.items.map((item: { state: { tag: string } }) => item.state.tag);
      console.log(phase, states, count);
      counts.push(count);
      assert.deepEqual(record.queue.prompts, []);
      assert.ok(states.length > 0 && states.every((tag: string) => tag === "delivered"));
    }
    await type(page, false, "mark98765 say something");
    await page.keyboard.press("Control+Enter");
    await page.locator("[role=menuitem][data-delivery-command=next]").waitFor();
    const accepted = page.waitForResponse((response) =>
      response.url().endsWith("/v1/commands") && response.ok() &&
      response.request().postDataJSON().tag === "prompt");
    await press(page, false);
    const { operation } = await (await accepted).json();
    assert.ok(operation);
    await page.waitForFunction(shown("mark98765", id));
    await page.waitForFunction('document.body.innerText.split("mark98765").at(-1).includes("word39")');
    await page.waitForFunction(settled);
    await page.waitForFunction(`![...document.querySelectorAll("button")].some(b => b.getClientRects().length && !b.disabled && /^(Stop|Stop current.*|cancel)$/i.test(b.ariaLabel || b.innerText))`);
    await streamed?.(operation);
    const answer = await context.request.post(url + "v1/commands", {
      ignoreHTTPSErrors: true, headers: { origin: new URL(url).origin, "matrix-reads": "brief,queue_only" },
      data: { tag: "history", session: id },
    });
    const record = await answer.json();
    assert.equal(record.items.find((item: { prompt: string }) => item.prompt === operation)?.state.tag, "delivered");
    assert.deepEqual(record.queue.prompts, []);
    const count = await queue.innerText();
    console.log("delivered", count);
    for (const badge of [...counts, count]) assert.match(badge, /\b0\b/);
    if (walk) {
      page.setDefaultTimeout(15_000);
      try {
        await releaseActions(page, operation);
      } catch (error) {
        await page.screenshot({ path: join(OUT, "failed.png") }).catch(() => undefined);
        throw error;
      }
    }
  } finally {
    await context.close();
  }
}

async function releaseActions(page: Page, operation: string): Promise<void> {
  const id = session(0);
  const queue = page.locator('[data-composer-action="companion-queue"]');
  const stop = page.getByRole("button", { name: /^Stop current/i }).and(page.locator(":enabled")).filter({ visible: true }).first();
  const action = (name: string) => appendFileSync(join(OUT, "actions.jsonl"), JSON.stringify({ name, operation }) + "\n");
  const send = async (words: string) => {
    await type(page, false, words);
    await page.keyboard.press("Control+Enter");
    await page.locator("[role=menuitem][data-delivery-command=next]").waitFor();
    await press(page, false);
  };
  const empty = async () => {
    await page.waitForFunction(settled);
    assert.match(await queue.innerText(), /\b0\b/);
  };
  action("delivered");
  for (const next of [session(1), id]) {
    await page.locator(`[data-desktop-item="${next}"], [data-session-id="${next}"], [data-item-id="${next}"]`).filter({ visible: true }).first().click();
    await page.waitForFunction(shown("begins", next));
  }
  action("navigate");
  const history = page.waitForResponse(r => r.url().endsWith("/v1/commands") && r.ok() &&
    r.request().headers()["matrix-reads"]?.includes("queue_only") === true &&
    r.request().postDataJSON().tag === "history" && r.request().postDataJSON().session === id);
  await page.reload({ waitUntil: "commit" });
  const record = await (await history).json();
  const sent = record.items.filter((row: {prompt: string}) => row.prompt === operation);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].state.tag, "delivered");
  assert.deepEqual(record.queue.prompts, []);
  await page.waitForFunction(live);
  await page.waitForFunction(shown("mark98765 say something", id));
  await empty();
  await pause(600);
  await empty();
  action("reload");
  await send("mark98766 talk long");
  await page.waitForFunction(shown("flow98766x5 ", id));
  await stop.click();
  await page.getByRole("dialog").getByRole("button", { name: /stop/i }).filter({ visible: true }).last().click();
  await stop.waitFor({ state: "hidden" });
  await empty();
  action("stop");
  await send("mark98767 may I run the tests");
  const card = page.locator('[data-approval-target^="permission:"]').filter({ visible: true }).first();
  await card.waitFor();
  await pause(1000); // Same visible decision interval as the guest walk.
  await card.getByRole("button", { name: /Allow once|Approve once|Yes, proceed|^Yes$|^Yes, allow once/i }).filter({visible:true}).first().click();
  await card.waitFor({ state: "hidden" });
  await page.waitForFunction(shown("APPROVED and done.", id));
  await stop.waitFor({ state: "hidden" });
  await empty();
  action("approve");
  // Drop only this outbound prompt. The page must close its operation on the real service.
  await page.route("**/v1/commands", route => route.request().postDataJSON().tag === "prompt"
    ? route.abort("connectionreset") : route.continue());
  await send("mark98768 withdraw this");
  await page.getByRole("button", { name: "Check message", exact: true }).click();
  const closed = page.waitForResponse(r => r.url().endsWith("/v1/commands") && r.ok() && r.request().postDataJSON().tag === "close");
  await page.getByRole("button", { name: "Take back", exact: true }).click();
  await closed;
  await page.waitForFunction(() => document.querySelector("[data-desktop-region='prompt.composer'] [contenteditable=true]")?.textContent?.includes("mark98768 withdraw this"));
  await empty();
  action("takeBack");
}

// The outgoing head lives in the transcript. Only followers count in Queue.
async function mixedHistory(kind: "desktop" | "webkit"): Promise<void> {
  const { context, page } = await start(kind, mkdtempSync(join(tmpdir(), "mixed-")));
  const phone = kind === "webkit";
  const id = session(1);
  const bubble = page.locator('[data-optimistic-user-bubble="outgoing"]:visible');
  const toggle = page.locator(phone ? 'button[aria-label$=" queued messages"]' : '[data-composer-action="companion-queue"]');
  const rows = page.locator(phone ? '[data-mobile-pending-panel="queued"] [data-mobile-pending-row]' :
    '[data-desktop-region="prompt.queued"] [data-desktop-item]');
  page.setDefaultTimeout(10000);
  try {
    for (const phase of ["fresh", "reload"]) {
      const history = page.waitForResponse(r => r.ok() && r.url().endsWith("/v1/commands") &&
        r.request().postDataJSON().tag === "history" && r.request().postDataJSON().session === id &&
        r.request().headers()["matrix-reads"]?.includes("queue_only") === true);
      if (phase === "fresh") await page.goto(url + "?session=" + id, {waitUntil:"commit"});
      else await page.reload({waitUntil:"commit"});
      const record = await (await history).json();
      // Wait for the real history, including its separate unknown-delivery warning.
      await page.getByText(/Delivery unconfirmed.*Now work on step 2/).filter({visible:true}).first().waitFor();
      await toggle.waitFor();
      assert.match(await toggle.innerText(), /^2\b/, kind + " " + phase + " queue badge");
      await bubble.getByText("waiting for delivery", {exact:true}).waitFor();
      await bubble.locator("..").getByRole("button",{name:"Cancel and keep it in Drafts",exact:true}).waitFor();
      if (!await rows.first().isVisible()) await toggle.click();
      await rows.nth(1).waitFor();
      assert.equal(await rows.count(), 2);
      for (const [i, text] of ["queued follow-up","Prompt text unavailable in this view"].entries()) {
        const row = rows.nth(i);
        assert.ok((await row.innerText()).includes(text), kind + " " + phase + " " + text);
        if (phone) {
          await row.getByRole("button", { name: "send now", exact: true }).waitFor();
          await row.getByRole("button", { name: "message actions" }).click();
          for (const name of ["Cancel and keep in Drafts", "Edit", "Remove"])
            await page.getByRole("menuitem", { name, exact: true }).waitFor();
          await page.keyboard.press("Escape");
          await page.getByRole("menu").waitFor({ state: "hidden" });
        } else {
          await row.hover();
          for (const name of ["Edit message", "Steer / Deliver…", "Back to Draft", "Remove message"])
            await row.getByRole("button", { name, exact: true }).waitFor();
        }
      }
      assert.deepEqual(record.queue.prompts, ["waiting","following","unreadable"]);
      assert.equal(record.items[0].state.tag, "delivered");
      assert.equal(record.items[1].steers[0].state, "taken");
      assert.equal(record.items[2].state.tag, "unknown");
      assert.deepEqual(record.items.slice(-4).map((item: {state:{tag:string}}) => item.state.tag),
        ["waiting","waiting","kept","held"]);
      assert.equal(record.items.at(-2).moved, false);
      console.log("ok mixedHistory", kind, phase);
    }
  } finally { await context.close(); }
}

async function lostAnswer(): Promise<void> {
  shape("near");
  const {context,page}=await start("desktop",mkdtempSync(join(tmpdir(),"lookup-")));
  const id = session(0);
  const text = "mark88888 recover the lost acknowledgement";
  const attempts: string[] = [];
  let accepted: string | undefined;
  page.setDefaultTimeout(12000);
  try {
    await page.goto(url+"?session="+id,{waitUntil:"commit"});
    await page.waitForFunction(live);
    await page.waitForFunction(shown("begins",id));
    await page.route("**/v1/commands", async route => {
      const data = route.request().postDataJSON();
      if (data.tag !== "prompt") return route.continue();
      attempts.push(data.operation);
      if (attempts.length > 1) return route.continue();
      const response = await context.request.fetch(route.request(), { ignoreHTTPSErrors: true });
      const answer = await response.json();
      accepted = answer.operation;
      assert.equal(answer.tag,"accepted");
      assert.equal(answer.operation,data.operation);
      await route.abort("connectionreset");
    });
    const lost = page.waitForEvent("requestfailed", req => req.url().endsWith("/v1/commands") && req.postDataJSON().tag === "prompt");
    const lookup = page.waitForResponse(r => r.url().endsWith("/v1/commands") && r.request().postDataJSON().tag === "lookup");
    await type(page,false,text);
    await page.keyboard.press("Control+Enter");
    await page.locator("[role=menuitem][data-delivery-command=next]").waitFor();
    await press(page,false);
    await lost;
    assert.ok(accepted);
    await page.reload({waitUntil:"commit"});
    const result = await (await lookup).json();
    assert.equal(result.operation, accepted);
    assert.equal(result.record.summary.session, id);
    assert.equal(result.tag,"lookup_result");
    assert.deepEqual([...new Set(attempts)],[result.operation]);
    await page.waitForFunction(shown("mark88888",id));
    await page.waitForFunction('document.body.innerText.split("mark88888").at(-1).includes("word39")');
    assert.equal(await page.locator(`[data-transcript-session="${id}"]:visible`).getByText(text, {exact:true}).count(), 1);
    assert.equal(await page.getByRole("button", {name:"Check message"}).count(), 0);
    console.log("ok lostAnswer");
  } finally {await context.close();}
}
if (chosen.includes("lostAnswer")) {
  await lostAnswer();
} else if (chosen.includes("mixedHistory")) {
  shape("near");
  for (const kind of pick<"desktop" | "webkit">(["desktop","webkit"], ["desktop","webkit"])) await mixedHistory(kind);
} else if (chosen.includes("releaseWalk")) {
  await queueRows(true);
} else if (chosen.includes("queueRows")) {
  await queueRows();
} else {
  for (const line of pick(Object.keys(lines) as Line[], ["200", "400", "800"]))
    for (let round = 1; round <= rounds; round++)
      for (const kind of pick<Kind>(["desktop", "phone", "webkit"], ["desktop", "phone"]))
        await measure(line, kind, round, pick(names, names)).catch((error: unknown) => {
          console.log("FAILED", line, kind, round, "open", String(error).split("\n")[0]);
        });
}
