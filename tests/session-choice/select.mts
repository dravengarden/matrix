// Which conversation is open and which one a prompt reaches. The page is the
// assembled old-off build, the service is a small stand-in with a list that can
// be held back. Only commands that arrive at the stand-in count as sent.
import { assertPrivate, bundle, edgeRequests, fault, fonts, missing, remote, scenario, scenarios, secondServer } from "./bundle.mts";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { createSecureServer } from "node:http2";
import type { ServerResponse } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, normalize } from "node:path";
import { text as readText } from "node:stream/consumers";
import { setTimeout as pause } from "node:timers/promises";
import { gzipSync } from "node:zlib";
import { chromium, webkit, type BrowserContext, type Locator, type Page } from "playwright";
import { answerAll, asking, Questions } from "./answers.mts";

type Json = Readonly<Record<string, unknown>>;
const record = (value: unknown): value is Json =>
  typeof value === "object" && value !== null && !Array.isArray(value);
interface Prompt {
  readonly operation: string;
  readonly text: string;
}
const newest = process.env["PAGE"] ?? "";
assert(newest !== "", "PAGE is the assembled page directory");
/** An earlier assembled page. The cases with an update need it. */
const before = process.env["PAGE_BEFORE"];
const transition = process.env["BUNDLE_TRANSITION"];
let dist = newest;
const results = process.env["RESULTS"];
const rounds = Number(process.env["ROUNDS"] ?? "2");

const sessions = new Map<string, Prompt[]>();
let asks = new Questions();
let commands: Json[] = [];
let requests: string[] = [];
let held = 0;
/** How long the next answer of the service takes, like on a slow mobile line. */
let slow: (() => number) | undefined;
/** What this service offers. An older one offers nothing of it. */
let offers = new Set<string>();
/** Fields of a still newer service, which this page does not know. */
const later = (): Json => (offers.has("later") ? { later: { tag: "new" } } : {});
const modes = [
  { value: "read-only", name: "Read-only" },
  { value: "workspace-write", name: "Workspace access" },
  { value: "agent", name: "Auto review" },
  { value: "agent-full-access", name: "Full access", default: true },
];
const chosenModes = new Map<string, string>();
const titles = new Map<string, string>();
const trashed = new Map<string, number>();
/** The session with a running turn, which only a stop ends. */
let running: string | undefined;
/** The service takes prompts and answers none of them. */
let lost = false;
/** The session whose worker did not start, and what is known about it. */
let failedStart: { readonly id: string; readonly start: Json } | undefined;
/** Sessions whose worker has named its commands. */
const named = new Set<string>();
/** Every file search, and what the Machine does with it. */
let searches: Json[] = [];
let machine: "here" | "away" | "silent" = "here";
const pages = new Set<ServerResponse>();
/** The person's sign-in, and what the fake issuer does with the next one. */
let signedIn = true;
/** Packed bytes per second for the files of the page, as over a mobile line. */
let rate: number | undefined;
let free = 0;
/** The connection is cut when the page asks for one of these files. */
let cutAt: { readonly file: RegExp; times: number; readonly after: number } | undefined;
let unreachable = false;
/** The line is cut, and what is asked over it never gets an answer. */
let hanging = false;
/** The next prompt is cut on its way and never reaches the service. */
let dropped = false;
let beats: ReturnType<typeof setInterval> | undefined;
let issuer: "approve" | "cancel" = "approve";
/** Changes of this device's push address. */
let devices: Json[] = [];
const at = Date.now() - 60_000;
const history = (id: string): string => "History of " + id;

function summary(id: string): Json {
  const prompts = sessions.get(id) ?? [];
  return {
    session: id,
    title: titles.get(id) ?? "Title " + id,
    provider: "codex",
    project: "demo",
    created_ms: at + [...sessions.keys()].indexOf(id),
    changed_ms: at + 5000,
    last: id === failedStart?.id ? 0 : 1 + (named.has(id) ? 1 : 0) + 3 * prompts.length,
    ...(offers.has("files") ? { files: true } : {}),
    ...(offers.has("commands") ? { commands: named.has(id) ? 2 : 0 } : {}),
    activity: id === running ? "busy" : "idle",
    ...(trashed.has(id) ? { trashed_ms: trashed.get(id) } : {}),
    approvals: 0,
    questions: 0,
    queued: 0,
    start: id === failedStart?.id ? failedStart.start : { tag: "ready" },
    options: [{ id: "mode", name: "Mode", type: "select", currentValue: "agent-full-access", options: modes }],
    ...(offers.has("mode") ? { mode: chosenModes.get(id) ?? "agent-full-access" } : {}),
    ...(id === asking ? { last: transcript(id)["last"], ...asks.counts } : {}),
    ...(offers.has("steer") && id === running ? { steer: { prompt: "p-running", ...later() } } : {}),
    ...later(),
  };
}
function transcript(id: string, after = 0, limit = 128): Json {
  const events: Json[] = [];
  function put(event: unknown, prompt?: string): void {
    const position = events.length + 1;
    const frame = {
      type: "worker_event",
      session_id: id,
      worker_epoch: "w",
      runtime_seq: position,
      event,
    };
    events.push({
      position,
      frame: JSON.stringify({ type: "runtime", frame }),
      ...(prompt === undefined ? {} : { prompt }),
    });
  }
  const say = (sessionUpdate: string, text: string): Json => ({
    event: "update",
    update: { sessionUpdate, content: { type: "text", text } },
  });
  if (id === failedStart?.id) return { events, first: 0, last: 0 };
  put(say("agent_message_chunk", history(id)));
  if (named.has(id))
    put({
      event: "update",
      update: {
        sessionUpdate: "available_commands_update",
        availableCommands: ["logout", "status", "$mine"].map((name) => ({ name, description: "About " + name })),
      },
    });
  if (id === asking) asks.play(put);
  for (const { operation, text } of sessions.get(id) ?? []) {
    put({ event: "turn_started", turn_id: operation, command_id: operation });
    put(say("user_message_chunk", text), operation);
    put({ event: "turn_ended", turn_id: operation, stop_reason: "end_turn" });
  }
  return { events: events.slice(after, after + limit), first: 1, last: events.length };
}
function page(id: string): Json {
  const items: Json[] = (sessions.get(id) ?? []).map(({ operation, text }) => ({
    prompt: operation,
    text,
    state: id === failedStart?.id ? { tag: "kept", reason: "Machine full" } : { tag: "ended", reason: "done" },
  }));
  if (id === asking) return { tag: "record", summary: summary(id), items: [asks.item()], queue: { prompts: [] } };
  if (id === running)
    items.push({ prompt: "p-running", text: "Work", state: { tag: "running" } });
  return { tag: "record", summary: summary(id), items, queue: { prompts: [] } };
}
async function command(asked: Json): Promise<readonly [number, Json]> {
  const id = String(asked["session"]);
  const operation = String(asked["operation"]);
  if (asked["tag"] === "list") {
    // Read before the wait: a held answer is also an old one.
    const rows = [...sessions.keys()].map(summary);
    await pause(held);
    return [200, { tag: "listing", sessions: rows }];
  }
  if (asked["tag"] === "create") {
    sessions.set(id, []);
    if (typeof asked["mode"] === "string") chosenModes.set(id, asked["mode"]);
  }
  const prompts = sessions.get(id);
  if (prompts === undefined)
    return [422, { tag: "error", field: "session", rule: "expected an existing session", value: id }];
  const changed = (): void => {
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
  };
  switch (asked["tag"]) {
    case "approve":
      if (!asks.approve(asked))
        return [409, { tag: "error", field: "request", rule: "not accepted: no open question", value: "" }];
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "stop":
      asks.stop();
      running = undefined;
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "resume":
      if (failedStart?.start["tag"] !== "refused")
        return [409, { tag: "error", field: "operation", rule: "not accepted: session is not stopped", value: "" }];
      failedStart = undefined;
      changed();
      return [200, { tag: "accepted", session: id, operation }];
    case "set_option":
      chosenModes.set(id, String(asked["value"]));
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "rename":
      titles.set(id, String(asked["title"]));
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "trash":
      if (id === running)
        return [409, { tag: "error", field: "operation", rule: "not accepted: a turn is running, stop it first", value: "" }];
      trashed.set(id, Date.now());
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "restore":
      trashed.delete(id);
      changed();
      return [200, { tag: "stored", session: id, operation }];
    case "history":
      return [200, page(id)];
    case "create":
      return [200, { tag: "accepted", session: id, operation }];
    case "prompt":
      prompts.push({ operation, text: String(asked["text"]) });
      changed();
      if (lost) {
        while (lost) await pause(50);
        return [502, {}];
      }
      return [200, { tag: "accepted", session: id, operation }];
    default:
      if (operation.startsWith("c-") && !prompts.some((row) => row.operation === operation))
        return [422, { tag: "error", field: "operation", rule: "never accepted", value: "" }];
      return [200, { tag: "lookup_result", operation, record: page(id) }];
  }
}
const types: Readonly<Record<string, string>> = {
  ...fonts,
  ".html": "text/html",
  ".js": "text/javascript",
  ".css": "text/css",
  ".json": "application/json",
  ".svg": "image/svg+xml",
  ".wasm": "application/wasm",
};
async function serve(path: string, body: string, reply: ServerResponse): Promise<void> {
  const json = (value: unknown, status = 200): void => {
    const body = record(value) && status === 200 ? { ...value, ...later() } : value;
    reply.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body));
  };
  if (unreachable) return void reply.destroy();
  if (hanging && path.startsWith("/v1/")) return;
  requests.push(path);
  if (path.startsWith("/v1/")) await pause(slow?.() ?? 0);
  if (path === "/auth/sign-in") {
    // The issuer has its own address, like the real one.
    reply.writeHead(303, { location: `https://127.0.0.1:${String(port())}/issuer` }).end();
    return;
  }
  if (path === "/issuer") {
    const back = `https://localhost:${String(port())}/auth/callback`;
    reply.writeHead(200, { "content-type": "text/html" }).end(`<a href="${back}">Continue</a>`);
    return;
  }
  if (path === "/auth/callback") {
    signedIn = issuer === "approve";
    // The words of `next/crates/signin/src/oidc.rs`.
    if (signedIn) reply.writeHead(303, { location: "/" }).end();
    else
      reply
        .writeHead(401, { "content-type": "text/html" })
        .end('<meta http-equiv=refresh content="0;url=/?sign-in=cancelled">');
    return;
  }
  if (path === "/auth/sign-out") {
    signedIn = false;
    reply.writeHead(204).end();
    return;
  }
  if (path.startsWith("/v1/") && !signedIn) return json({}, 401);
  if (path === "/v1/push") {
    if (body !== "") devices.push(JSON.parse(body) as Json);
    return json(
      body === "" ? { public_key: pushKey } : { tag: "stored", operation: devices.at(-1)?.["operation"] },
    );
  }
  if (path === "/v1/me") return json({ person: "fixture", expires_ms: Date.now() + 3_600_000 });
  if (path === "/v1/projects")
    return json({
      accounts: [
        {
          machine: "fixture",
          provider: "codex",
          scope: "fixture",
          ...(offers.has("mode") ? { access_modes: modes } : {}),
          ...later(),
        },
      ],
      projects: [{ machine: "fixture", name: "demo" }],
      ...(offers.has("rename") ? { rename: true } : {}),
      ...(offers.has("trash") ? { trash: true } : {}),
      ...(offers.has("options") ? { session_options: true } : {}),
      ...(offers.has("uploads") ? { uploads: true } : {}),
    });
  if (path === "/v1/watch") {
    reply.writeHead(200, { "content-type": "application/x-ndjson" }).write(JSON.stringify(later()) + "\n");
    pages.add(reply);
    reply.on("close", () => pages.delete(reply));
    return;
  }
  const asked: unknown = body === "" ? {} : JSON.parse(body);
  assert(record(asked));
  if (path === "/v1/transcript") return json(transcript(String(asked["session"]), Number(asked["after"] ?? 0), Number(asked["limit"] ?? 128)));
  if (path === "/v1/files") {
    searches.push(asked);
    if (machine === "away") return json({ reason: "The Machine is away" }, 503);
    if (machine === "silent") await pause(4000);
    return machine === "silent"
      ? json({ reason: "The Machine did not answer" }, 504)
      : json({ files: ["src/main.rs", "README.md"] });
  }
  if (path.endsWith("/v1/commands")) {
    if (dropped && asked["tag"] === "prompt") return void reply.destroy();
    commands.push(asked);
    const [status, answer] = await command(asked);
    return json(answer, status);
  }
  const file = path === "/" ? "/index.html" : normalize(path);
  if (bundle && file === "/assets/unlisted-12345678.js")
    return void reply.writeHead(200, { "content-type": "text/javascript" }).end("globalThis.unlisted = true;");
  const bytes = await readFile(join(dist, file)).catch(() => undefined);
  if (bytes === undefined) return json({}, dist === newest && file.startsWith("/assets/") ? 404 : 401);
  if (cutAt !== undefined && cutAt.times > 0 && cutAt.file.test(path)) {
    cutAt.times--;
    pause(cutAt.after).then(() => away(2500)).catch(() => undefined);
    if (cutAt.after === 0) return;
  }
  if (transition === "offline" && file === "/sw.js" && dist === before) {
    // WebKit has no stop-worker protocol. Recreate the bundle closure from
    // the installed worker source, losing exactly its volatile bindings.
    const init = bytes.toString().match(/^self\.matrixBundle = verifiedBundle\(.*$/m)?.[0];
    assert(init);
    return void reply.writeHead(200, { "content-type": "text/javascript" }).end(bytes.toString() +
      `\nself.addEventListener("message", e => {
        if (e.data === "reset-installed-bundle") { ${init} e.ports[0].postMessage(true); }
      });`);
  }
  if (bundle && file === "/sw.js" && dist === newest) {
    const host = fault === "dns" ? missing : remote;
    reply.setHeader("Content-Security-Policy", "connect-src 'self' " + host);
    if (fault === "dns")
      return void reply.writeHead(200, { "content-type": "text/javascript" }).end(bytes.toString().replaceAll(remote, missing));
  }
  if (rate !== undefined) return thin(file, bytes, reply);
  reply
    .writeHead(200, {
      "content-type": types[extname(file)] ?? "application/octet-stream",
      "cache-control": keep(file),
      ...(extname(file) === ".html" && dist === newest
        ? { "content-security-policy": policy(bytes.toString()) }
        : {}),
    })
    .end(bytes);
}

/** As the service that brings the newest page. */
const keep = (file: string): string =>
  dist === newest && file.startsWith("/assets/") ? "public, max-age=31536000, immutable" : "no-cache";
/** One line for all files at once, 200 ms long. */
async function thin(file: string, bytes: Buffer, reply: ServerResponse): Promise<void> {
  await pause(bundle ? 300 : 200);
  const packed = gzipSync(bytes);
  reply.writeHead(200, {
    "content-type": types[extname(file)] ?? "application/octet-stream",
    "content-encoding": "gzip",
    "cache-control": keep(file),
    ...(extname(file) === ".html" && dist === newest ? { "content-security-policy": policy(bytes.toString()) } : {}),
  });
  for (let at = 0; at < packed.length && !reply.destroyed; at += 4096) {
    const part = packed.subarray(at, at + 4096);
    free = Math.max(free, Date.now()) + (part.length / (rate ?? Infinity)) * 1000;
    await pause(Math.max(1, free - Date.now()));
    if (!reply.destroyed) reply.write(part);
  }
  if (!reply.destroyed) reply.end();
}
/** Every connection is cut, and new ones fail for a while. */
async function away(ms: number): Promise<void> {
  unreachable = true;
  for (const line of lines) line.destroy();
  await pause(ms);
  unreachable = false;
}

/** The session settings of the present GUI: its sheet or its workbench. */
async function settings(page: Page, phone: boolean): Promise<void> {
  await page
    .getByRole("button", { name: phone ? /^options/ : "Open session run configuration" })
    .click();
  await page.getByRole("dialog").first().waitFor();
}

const editorOf = (page: Page, phone: boolean) =>
  page
    .locator(
      phone
        ? "textarea[data-mobile-native-textarea]"
        : "[data-desktop-region='prompt.composer'] [contenteditable=true]",
    )
    .first();
const read = (page: Page, phone: boolean) =>
  editorOf(page, phone).evaluate((el) =>
    el instanceof HTMLTextAreaElement ? el.value : el.textContent,
  );
async function type(page: Page, phone: boolean, text: string): Promise<void> {
  await editorOf(page, phone).click();
  // A new conversation opens ready for typing, where this key is a letter.
  if (!phone) await page.keyboard.press("Escape");
  if (!phone) await page.keyboard.press("i");
  await page.keyboard.insertText(text);
}
/** Everything a person can do to send. A refused attempt must not throw here.
 *  The menu names the plain send after the queue, so its command is asked for. */
async function send(page: Page, phone: boolean, timeout: number): Promise<void> {
  const button = page.getByRole("button", { name: phone ? /^send$/i : /Choose delivery mode/ });
  try {
    await button.first().click({ timeout });
    if (!phone) await page.locator("[role=menuitem][data-delivery-command=next]").click({ timeout });
  } catch {
    if (!phone) await page.keyboard.press("Escape");
  }
}
/** The button of the form, with its keys on a desktop. */
const START = /^Start/;
const prompts = (): Json[] => commands.filter((row) => row["tag"] === "prompt");
async function until(what: string, check: () => boolean | Promise<boolean>): Promise<void> {
  const end = Date.now() + (slow === undefined ? 15_000 : 45_000);
  while (!(await check())) {
    if (Date.now() > end) throw new Error("timeout: " + what);
    await pause(50);
  }
}

const pushKey = Buffer.concat([Buffer.from([4]), Buffer.alloc(64)]).toString("base64url");
const port = (): number => {
  const bound = server.address();
  assert(record(bound));
  return Number(bound["port"]);
};
/** The policy of `next/crates/service/src/host/page.rs`. */
function policy(html: string): string {
  const inline = html.replaceAll(/<!--.*?-->/gs, "").matchAll(/<script(?![^>]*\ssrc=)[^>]*>(.*?)<\/script/gs);
  const hashes = [...inline].map(
    ([, text]) => `'sha256-${createHash("sha256").update(text ?? "").digest("base64")}'`,
  );
  return (
    `default-src 'self'; script-src 'self' 'wasm-unsafe-eval' ${hashes.join(" ")}; ` +
    "style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; " +
    "media-src 'self' data: blob:; connect-src 'self' ipc: http://ipc.localhost; " +
    "worker-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
  );
}
/** What a phone does when a person comes back to the app. */
const comesBack = (page: Page): Promise<boolean> =>
  page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));

const cases: Readonly<
  Record<string, (context: BrowserContext, url: string, phone: boolean) => Promise<void>>
> = {
  ...Object.fromEntries((bundle ? scenarios : []).map((name) => ["bundle-" + name,
    async (context: BrowserContext, url: string, phone: boolean) => {
      start([]);
      scenario(name);
      if (name === "live") {
        assert(before);
        dist = before;
      }
      if (name === "fast" || name === "live") {
        rate = 100_000;
        slow = () => 300;
        free = 0;
      }
      await context.addCookies([{ name: "probe", value: "private", url, secure: true }]);
      const page = context.pages()[0] ?? await context.newPage();
      if (results) {
        page.on("response", (response) => {
          if (response.status() >= 400) console.log(response.status(), new URL(response.url()).pathname);
        });
      }
      page.on("pageerror", (error) => console.error(error.message.slice(0, 180)));
      await page.goto(url + "?session=n-second", { waitUntil: "commit" });
      await editorOf(page, phone).waitFor({ timeout: name === "live" ? 90_000 : 25_000 });
      await page.getByText(history("n-second")).first().waitFor({ timeout: 20_000 });
      console.log(name, await page.evaluate(() => ({
        paint: performance.getEntriesByType("paint").map((t) => [t.name, Math.round(t.startTime)]),
        usable: Math.round(performance.now()),
      })), "edge", edgeRequests.length, "local", requests.filter((p) => p.startsWith("/assets/")).length);
      if (results && ["live", "fast"].includes(name))
        await page.screenshot({ path: join(results, name + (phone ? "-phone.png" : "-desktop.png")) });
      if (name === "live") return;
      assert.match(await page.locator('script[type="module"][src*="/assets/main-"]').last().getAttribute("integrity") ?? "", /^sha256-/);
      if (name !== "dns") assert(edgeRequests.some((p) => p.startsWith("/assets/adapter-")));
      if (["normal", "fast", "lazy", "privacy", "unlisted"].includes(name)) {
        assert(edgeRequests.some((p) => p.startsWith("/assets/main-")));
        assert(!requests.some((p) => p.startsWith("/assets/main-")));
      } else {
        assert(requests.some((p) => p.startsWith("/assets/adapter-")));
      }
      if (name === "content") assert.equal(await page.evaluate(() => "corrupt" in globalThis), false);
      if (name === "unlisted") {
        const path = "/assets/unlisted-12345678.js";
        const refused = await page.evaluate(async (path) => {
          const script = document.createElement("script");
          script.src = path;
          const failed = new Promise<boolean>((done) => {
            script.onload = () => done(false);
            script.onerror = () => done(true);
          });
          document.head.append(script);
          return (await failed) && !("unlisted" in globalThis) && !(await caches.match(path));
        }, path);
        assert(refused && !edgeRequests.includes(path) && !requests.includes(path));
      }
      if (name === "privacy") {
        const path = await page.evaluate(async () => {
          const hashes = JSON.parse(document.getElementById("bundle-hashes")?.textContent ?? "{}");
          const path = Object.keys(hashes).find((p) => p.endsWith(".ttf"));
          if (!path) throw new Error("Expected a lazy font");
          const response = await fetch(path + "?session=n-second&token=fixture", {
            credentials: "include", headers: { Authorization: "Bearer fixture", "X-Session-Token": "fixture" },
          });
          await response.arrayBuffer();
          return path;
        });
        assert(edgeRequests.includes(path));
      }
      if (name === "normal" || name === "lazy") {
        // Cover corrupted stored bytes and an independently corrupted lazy response.
        const lazy = await page.evaluate(async (corruptCache) => {
          const hashes = JSON.parse(document.getElementById("bundle-hashes")?.textContent ?? "{}");
          const path = Object.keys(hashes).find((p) => p.endsWith(".ttf"));
          if (!path) throw new Error("Expected a lazy font");
          const version = document.querySelector<HTMLMetaElement>('meta[name="cowboy-web-build"]')?.content;
          const cache = await caches.open(version + "-assets");
          if (corruptCache) await cache.put(path, new Response("bad", { headers: { "Content-Type": "font/ttf" } }));
          const bytes = await (await fetch(path)).arrayBuffer();
          const digest = await crypto.subtle.digest("SHA-256", bytes);
          return { path, valid: btoa(String.fromCharCode(...new Uint8Array(digest))) === hashes[path] };
        }, name === "normal");
        assert(lazy.valid && edgeRequests.includes(lazy.path));
        if (name === "lazy") assert(requests.includes(lazy.path));
      }
      await until("verified adapter in cache", () => page.evaluate(async () => {
        const path = document.querySelector<HTMLScriptElement>("script[data-old]")?.src;
        if (!path) return false;
        const stored = await caches.match(path);
        if (!stored) return false;
        const digest = await crypto.subtle.digest("SHA-256", await stored.arrayBuffer());
        return path.includes(Array.from(new Uint8Array(digest), (n) => n.toString(16).padStart(2, "0")).join(""));
      }));
    },
  ])),
  async create(context, url, phone) {
    const page = await opened(context, url, phone);
    const form = await creation(page, phone);
    commands = [];
    await form.getByRole("button", { name: START }).click();
    await until("create", () => commands.some((row) => row["tag"] === "create"));
    const id = String(commands.find((row) => row["tag"] === "create")?.["session"]);
    // The page stays loaded, and the first text goes to the new conversation.
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    await settle(page, phone, id);
  },
  // Opened before the live list: the choices come by themselves once connected.
  async createEarly(context, url, phone) {
    const page = await opened(context, url, phone);
    held = 4000;
    await page.reload();
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await page.getByRole("button", { name: /new session|create/i }).first().click();
    const form = page.getByRole("dialog", { name: "Create" });
    assert.equal(await form.getByRole("button", { name: START }).isDisabled(), true);
    commands = [];
    held = 0;
    await form.getByRole("button", { name: START }).click();
    await until("create", () => commands.some((row) => row["tag"] === "create"));
    const id = String(commands.find((row) => row["tag"] === "create")?.["session"]);
    await settle(page, phone, id);
  },
  async link(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-elsewhere";
    sessions.set(id, []);
    held = 2500;
    commands = [];
    await page.goto(url + "?session=" + id);
    await settle(page, phone, id);
  },
  // The phone cut the stream while the app was in the background. The page still
  // calls it open, and nothing arrives on it any more.
  async resume(context, url, phone) {
    const page = await opened(context, url, phone);
    await type(page, phone, "half a thought");
    const real = await page.evaluate(() => Date.now());
    sessions.set("n-meanwhile", []);
    // The person was away for an hour.
    await page.evaluate((at) => {
      const now = Date.now.bind(Date);
      Date.now = () => now() + at;
    }, 3_000_000);
    assert((await page.evaluate(() => Date.now())) > real);
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await comesBack(page);
    await page.getByText("Title n-meanwhile").filter({ visible: true }).first().waitFor();
    assert.equal(await read(page, phone), "half a thought");
    assert.deepEqual(prompts(), [], "sent by itself");
  },
  // Away only for a moment: the stream may live, and the list is still read.
  async glance(context, url, phone) {
    const page = await opened(context, url, phone);
    sessions.set("n-meanwhile", []);
    const watches = (): number => requests.filter((path) => path === "/v1/watch").length;
    const lists = (): number => commands.filter((row) => row["tag"] === "list").length;
    const before = watches();
    const read = lists();
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    await until("the list is read", () => lists() > read);
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await page.getByText("Title n-meanwhile").filter({ visible: true }).first().waitFor();
    assert.equal(watches(), before, "the living stream is kept");
  },
  // The line is cut while an answer to a prompt is on its way, and the attempts
  // of the background hang. Coming back connects at once and sends nothing twice.
  async cutline(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    lost = true;
    await type(page, phone, "only once");
    await send(page, phone, 5000);
    await until("prompt", () => prompts().length === 1);
    hanging = true;
    for (const reply of pages) reply.destroy();
    lost = false;
    await type(page, phone, "half a thought");
    // The conversation and the typed text stay, for as long as the line is away.
    const stays = async (): Promise<void> => {
      assert(await page.getByText(history("n-second")).filter({ visible: true }).first().isVisible(), "the conversation is gone");
      assert.equal(await read(page, phone), "half a thought");
      assert.equal(await page.locator("#app-splash").count(), 0, "an empty page");
    };
    for (let second = 0; second < 5; second++) {
      await pause(1000);
      await stays();
    }
    if (results !== undefined)
      await page.screenshot({ path: join(results, `cut-${phone ? "phone" : "desktop"}.png`) });
    hanging = false;
    const asked = requests.length;
    const start = Date.now();
    await comesBack(page);
    await until("a new line", () => pages.size > 0 && requests.slice(asked).includes("/v1/watch"));
    const took = Date.now() - start;
    await stays();
    assert(took < 4000, `connected after ${String(took)} ms`);
    sessions.set("n-meanwhile", []);
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    await page.getByText("Title n-meanwhile").filter({ visible: true }).first().waitFor();
    assert.equal(prompts().length, 1, "sent twice");
  },
  // Started without a network, as after iOS ended the app: the conversation and
  // the typed text are there, and the line opens by itself.
  async offline(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await type(page, phone, "half a thought");
    await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
    unreachable = true;
    for (const line of lines) line.destroy();
    // WebKit can hold "load" back for an open request. The app must be there anyway.
    await page.reload({ waitUntil: "commit" });
    await page.getByText(/Can't reach Matrix|Connecting|Offline/i).filter({ visible: true }).first().waitFor();
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    assert.equal(await read(page, phone), "half a thought");
    commands = [];
    unreachable = false;
    sessions.set("n-meanwhile", []);
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    if (phone) await until("the list is read", () => commands.some((row) => row["tag"] === "list"));
    if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
    // WebKit can keep a cut line for a while before it opens a new one.
    await page.getByText("Title n-meanwhile").filter({ visible: true }).first().waitFor({ timeout: 60_000 });
    assert.equal(await read(page, phone), "half a thought");
    assert.deepEqual(prompts(), [], "sent by itself");
  },
  // A sign-in that ended while the app was closed opens nothing, not even the
  // copy on this device.
  async ended(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await until("the stored shell", () => page.evaluate(async () => (await caches.match("/")) !== undefined));
    await page.evaluate(() => {
      const key = "cowboy:auth-status-cache";
      const kept: unknown = JSON.parse(localStorage.getItem(key) ?? "null");
      localStorage.setItem(key, JSON.stringify({ ...(kept as object), expiresAt: Date.now() - 1 }));
    });
    unreachable = true;
    for (const line of lines) line.destroy();
    await page.reload();
    await page.getByText(/Can't reach Matrix/).filter({ visible: true }).first().waitFor();
    assert.equal(await page.getByText(/^(History of|Title) /).filter({ visible: true }).count(), 0);
  },
  // The sign-in ends while a person types. It is renewed in the same window.
  async expired(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await type(page, phone, "half a thought");
    signedIn = false;
    issuer = "cancel";
    await page.evaluate(() => globalThis.dispatchEvent(new Event("online")));
    const signIn = page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last();
    await signIn.click();
    await page.getByRole("link", { name: "Continue" }).click();
    await page.getByText("Sign-in was cancelled. Nothing changed.").waitFor();
    assert.equal(new URL(page.url()).search, "");
    if (results !== undefined)
      await page.screenshot({ path: join(results, `cancelled-${phone ? "phone" : "desktop"}.png`) });
    issuer = "approve";
    await signIn.click();
    await page.getByRole("link", { name: "Continue" }).click();
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await until("text", async () => (await read(page, phone)) === "half a thought");
    assert.equal(context.pages().length, 1);
    assert.deepEqual(prompts(), []);
  },
  // A new installation on a thin line. The sign-in happens inside the app, and
  // the line is cut while the app loads: during its largest file, before it, and
  // before the very first files. It opens by itself and never calls that an error.
  thinPart: (...it) => install(...it, { file: /^\/assets\/app-.*js$/, times: 1, after: 2500 }),
  thinAway: (...it) => install(...it, { file: /^\/assets\/app-.*js$/, times: 3, after: 0 }),
  thinStart: (...it) => install(...it, { file: /^\/assets\/(main|adapter)-/, times: 2, after: 0 }, true),
  // A stored app keeps its text over a new release, reloads and cuts.
  async thinUpdate(context, url, phone) {
    if (before === undefined) return;
    const page = await old(context, url, phone);
    await type(page, phone, "kept");
    await pause(700);
    rate = 150_000;
    renew();
    for (let load = 0; load < 4; load++) {
      await pause(4000);
      await away(1500);
      await page.reload({ waitUntil: "commit" });
    }
    await opens(page, phone);
    assert.equal(await read(page, phone), "kept");
    assert.deepEqual(prompts(), [], "sent by itself");
  },
  // The first load ends before the live list arrives, so the cached list never
  // learns of the session. This is the ordinary reload.
  async reload(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-elsewhere";
    sessions.set(id, []);
    held = 2500;
    await page.goto(url + "?session=" + id);
    await editorOf(page, phone).waitFor();
    await pause(500);
    commands = [];
    await page.reload();
    await settle(page, phone, id);
  },
  // The list takes longer than the GUI allows a quiet line.
  async silent(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-elsewhere";
    sessions.set(id, []);
    held = 9000;
    commands = [];
    await page.goto(url + "?session=" + id);
    await editorOf(page, phone).waitFor();
    await pause(7000);
    void pause(3000).then(() => {
      held = 0;
    });
    await settle(page, phone, id);
  },
  // The whole start takes longer than any single limit, and still ends connected.
  async slow(context, url, phone) {
    await line(context, url, phone, () => 1500, false);
  },
  async slower(context, url, phone) {
    await line(context, url, phone, () => 3000);
  },
  // A long round trip, and every third answer takes four seconds.
  async uneven(context, url, phone) {
    let answers = 0;
    await line(context, url, phone, () => (++answers % 3 === 0 ? 4000 : 300));
  },
  earlyStay: (...it) => early(...it, "stay", false),
  earlyReload: (...it) => early(...it, "reload", false),
  earlyClose: (...it) => early(...it, "close", false),
  earlyCutStay: (...it) => early(...it, "stay", true),
  earlyCutReload: (...it) => early(...it, "reload", true),
  earlyCutClose: (...it) => early(...it, "close", true),
  // Without a live list the page says so and sends nothing.
  async unanswered(context, url, phone) {
    const page = await opened(context, url, phone);
    held = 60_000;
    commands = [];
    await page.goto(url + "?session=n-second");
    await type(page, phone, "to a silent service");
    for (const end = Date.now() + 25_000; Date.now() < end; ) {
      await send(page, phone, 700);
      await pause(1500);
      await page
        .getByText(/Connecting to Matrix|Reconnecting|Can't reach Matrix/)
        .filter({ visible: true })
        .first()
        .waitFor();
    }
    assert.deepEqual(prompts(), [], "sent without a live list");
    assert(commands.length > 1, "it asks again");
  },
  // Chosen at creation, changed for the next turn, and disabled on an older service.
  async access(context, url, phone) {
    let page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).first().waitFor();
    await settings(page, phone);
    await page.getByRole("dialog").locator("[data-service-later]").getByText("Mode").first().waitFor();
    page = await opened(context, url, phone, ["mode"]);
    const form = await creation(page, phone);
    const access = form.getByRole("combobox", { name: /^Access/ });
    assert.equal(await access.textContent(), "Full access");
    await access.click();
    await page.getByRole("option", { name: "Read-only" }).click();
    commands = [];
    await form.getByRole("button", { name: START }).click();
    await until("create", () => commands.some((row) => row["tag"] === "create"));
    const create = commands.find((row) => row["tag"] === "create");
    assert.equal(create?.["mode"], "read-only");
    await page.getByText(history(String(create["session"]))).filter({ visible: true }).first().waitFor();
    await settings(page, phone);
    const dialog = page.getByRole("dialog");
    const field = dialog.getByRole("combobox", { name: "Mode" });
    if (phone) {
      await page.getByText("From the next prompt. Until then Full access.").waitFor();
      assert.equal(await field.textContent(), "Read-only");
      await field.click();
      await page.getByRole("option", { name: "Auto review" }).click();
    } else {
      await dialog.locator("[data-config-option=mode]").getByText("Auto review").click();
      assert.equal(commands.filter((row) => row["tag"] === "set_option").length, 0, "staged until Apply");
      await dialog.getByRole("button", { name: /^Apply/ }).click();
      await page.locator("[data-service-later]").getByRole("button", { name: /^Fork with changes/ }).waitFor();
      await page.getByRole("button", { name: /^Apply and rebuild/ }).click();
    }
    await until("set", () => commands.some((row) => row["tag"] === "set_option"));
    assert.deepEqual(
      commands.filter((row) => row["tag"] === "set_option").map((row) => [row["option"], row["value"]]),
      [["mode", "agent"]],
    );
    if (phone) await until("shown", async () => (await field.textContent()) === "Auto review");
    else await until("applied", async () => (await dialog.getByRole("button", { name: /^Apply/ }).count()) === 0);
  },
  // Menu, key and tab. An older service shows the function disabled.
  async rename(context, url, phone) {
    let page = await opened(context, url, phone);
    let menu = await rowMenu(page, phone, "n-second");
    assert.equal(await menu.getByRole("menuitem", { name: /^Rename/ }).getAttribute("aria-disabled"), "true");
    page = await opened(context, url, phone, ["rename"]);
    menu = await rowMenu(page, phone, "n-second");
    commands = [];
    await menu.getByRole("menuitem", { name: /^Rename/ }).click();
    await renamed(page, "Title n-second", "From the menu");
    if (phone) return;
    const row = rowOf(page, "n-second");
    await row.focus();
    await page.keyboard.press("r");
    await renamed(page, "From the menu", "From a key");
    await row.click();
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    // The tab of the open session.
    await page.getByRole("tab").filter({ hasText: "From a key" }).click({ button: "right" });
    await page.getByRole("menuitem", { name: /^Rename/ }).click();
    await renamed(page, "From a key", "From its tab");
  },
  // A file of the session by name. Whatever the Machine does, a prompt goes out.
  async mention(context, url, phone) {
    let page = await opened(context, url, phone);
    if (!phone) assert.equal(await page.getByRole("button", { name: "Reference a file" }).getAttribute("aria-disabled"), "true");
    await type(page, phone, "@ma");
    await pause(600);
    assert.deepEqual(searches, [], "asked an older service");
    page = await opened(context, url, phone, ["files"]);
    if (!phone) assert.equal(await page.getByRole("button", { name: "Reference a file" }).getAttribute("aria-disabled"), null);
    const id = await open(page);
    commands = [];
    await fresh(page, phone, "see @ma");
    await row(page, "main.rs").click();
    await said(page, phone, "see @src/main.rs");
    assert.deepEqual(searches.at(-1), { session: id, query: "ma" });
    machine = "away";
    await fresh(page, phone, "@away");
    await row(page, "The Machine is away").waitFor();
    await said(page, phone, "@away");
    machine = "silent";
    const count = searches.length;
    await fresh(page, phone, "@silent");
    await until("silent search", () => searches.length > count);
    await said(page, phone, "@silent", 3000);
  },
  // The commands the worker names, and why some or all of them are held.
  async slash(context, url, phone) {
    let page = await opened(context, url, phone);
    const button = () => page.getByRole("button", { name: "Slash command / skill" }).getAttribute("aria-disabled");
    if (!phone) assert.equal(await button(), "true");
    page = await opened(context, url, phone, ["commands"]);
    const id = await open(page);
    commands = [];
    await fresh(page, phone, "/");
    await row(page, "The agent has not reported its commands yet").waitFor();
    if (!phone) assert.equal(await button(), "true");
    named.add(id);
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    if (!phone) await until("button", async () => (await button()) === null);
    await pause(500);
    await fresh(page, phone, "/");
    const logout = row(page, "/logout");
    await logout.waitFor();
    assert.match(String(await logout.textContent()), /sign the account out/);
    assert.match(String(await row(page, "/$mine").textContent()), /About \$mine/);
    await logout.click({ force: true });
    assert.equal(await read(page, phone), "/");
    await fresh(page, phone, "/st");
    await row(page, "/status").click();
    await said(page, phone, "/status");
    // Typed by hand it stays text, as in the present page.
    await fresh(page, phone, "/logout");
    await said(page, phone, "\u2060/logout");
  },
  // To Trash and back. Deleting for good stays disabled, also in Trash.
  async trash(context, url, phone) {
    let page = await opened(context, url, phone);
    const entry = (menu: Locator) => menu.getByRole("menuitem", { name: /^Move to Trash/ });
    let menu = await rowMenu(page, phone, "n-second");
    assert.equal(await entry(menu).getAttribute("aria-disabled"), "true");
    page = await opened(context, url, phone, ["trash"]);
    const sent = () => commands.map((row) => row["tag"]).filter((tag) => ["stop", "trash", "restore"].includes(String(tag)));
    menu = await rowMenu(page, phone, "n-second");
    commands = [];
    await entry(menu).click();
    const confirm = page.locator("[data-session-trash-confirm]");
    if (!phone) await confirm.click();
    await until("trash", () => sent().join() === "trash");
    await rowOf(page, "n-second").waitFor({ state: "detached" });
    // A running turn: asked first, then stopped, then moved.
    running = "n-third";
    for (const watcher of pages) watcher.write(JSON.stringify({ session: "n-third" }) + "\n");
    await rowOf(page, "n-third").locator("[data-session-activity=true]").first().waitFor();
    menu = await rowMenu(page, phone, "n-third");
    commands = [];
    await entry(menu).click();
    await page.getByText(/^Stop “Title n-third” and move it to Trash\?$/).waitFor();
    assert.deepEqual(sent(), []);
    await confirm.click();
    await until("stop and trash", () => sent().join() === "stop,trash");
    await rowOf(page, "n-third").waitFor({ state: "detached" });
    // The list, and what stays disabled in it.
    await openTrash(page, phone);
    const row = page.locator('[data-desktop-item="trash:session:n-second"]').filter({ visible: true });
    await row.waitFor();
    assert.equal(await page.getByText(/Deleted permanently|^\d+d$/).count(), 0);
    await page.getByRole("button", { name: "Trash actions", exact: true }).filter({ visible: true }).click();
    const empty = page.getByRole("button", { name: /^Empty Trash/ });
    assert.equal(await empty.getAttribute("aria-disabled"), "true");
    await page.getByRole("button", { name: /^Close(\s*Esc)?$/ }).last().click();
    await row.click();
    assert.equal(
      await page.getByRole("button", { name: /^Delete permanently/ }).getAttribute("aria-disabled"),
      "true",
    );
    commands = [];
    await page.getByRole("button", { name: /^Restore(?! and)/ }).click();
    await until("restore", () => sent().join() === "restore");
    await row.waitFor({ state: "detached" });
    assert.deepEqual([...trashed.keys()], ["n-third"]);
  },
  // Every form and approval of the released Codex adapter, answered by hand.
  async answers(context, url, phone) {
    const page = await opened(context, url, phone);
    asks = new Questions();
    sessions.set(asking, []);
    commands = [];
    await page.goto(url + "?session=" + asking);
    await answerAll(page, phone, asks);
    assert.equal(await page.getByText(/old Matrix/i).count(), 0);
  },
  // The service restarts with everything switched on while text stands in the page.
  async switched(context, url, phone) {
    const page = await opened(context, url, phone);
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await type(page, phone, "typed before");
    await page.evaluate(() => Object.assign(globalThis, { sameLoad: true }));
    offers = new Set(["mode", "rename", "trash", "options", "uploads", "steer", "later"]);
    trashed.set("n-third", Date.now());
    commands = [];
    for (const watcher of pages) watcher.end();
    const control = page.getByRole("button", { name: /^Attach/i });
    await until("the new function", async () => (await control.first().getAttribute("aria-disabled")) !== "true");
    await pause(6000);
    assert.equal(await page.getByText(/cannot be reached|Can't reach Matrix/).filter({ visible: true }).count(), 0);
    assert.equal(commands.filter((row) => row["tag"] === "list").length, 1, "one new connection");
    assert.equal(await read(page, phone), "typed before");
    assert.deepEqual(prompts(), [], "nothing is sent by itself");
    await send(page, phone, 5000);
    await until("prompt", () => prompts().length > 0);
    assert.deepEqual(prompts().map((row) => [row["session"], row["text"]]), [["n-second", "typed before"]]);
    const menu = await rowMenu(page, phone, "n-second");
    assert.notEqual(await menu.getByRole("menuitem", { name: /^Rename/ }).getAttribute("aria-disabled"), "true");
    assert.equal(await page.evaluate(() => "sameLoad" in globalThis), true, "without a reload");
  },
  // A refused start: Retry resumes, and the kept prompt runs once. Where the
  // service would not resume, there is no button but a sentence.
  async retry(context, url, phone) {
    const page = await opened(context, url, phone);
    const id = "n-refused";
    sessions.set(id, [{ operation: "p-first", text: "kept first" }]);
    failedStart = { id, start: { tag: "unknown", attempt_id: "a", link: "fixture" } };
    commands = [];
    await page.goto(url + "?session=" + id);
    await page.getByText("Session didn't start").first().waitFor();
    await page.getByText("This session cannot be started again now", { exact: false }).waitFor();
    const button = page.locator("[data-session-start-retry]");
    assert.equal(await button.count(), 0);
    failedStart = { id, start: { tag: "refused", reason: "Machine full" } };
    for (const watcher of pages) watcher.write(JSON.stringify({ session: id }) + "\n");
    await button.click();
    await page.getByText(history(id)).filter({ visible: true }).first().waitFor();
    await button.waitFor({ state: "detached" });
    assert.deepEqual(commands.map((row) => row["tag"]).filter((tag) => tag === "resume" || tag === "prompt"), ["resume"]);
    assert.equal(sessions.get(id)?.length, 1);
    assert.equal(await page.getByText(/\{"error"/).count(), 0);
  },
  // The service restarts with a newer page while the page is open and idle.
  async updateInstalled(context, url, phone) {
    assert(bundle && before);
    const page = await old(context, url, phone);
    await page.waitForFunction(() => Boolean(navigator.serviceWorker.controller));
    requests = [];
    edgeRequests.length = 0;
    renew();
    await until("the replacement shell", () => runs(page, newest));
    await editorOf(page, phone).waitFor();
    await page.waitForFunction(async () => {
      const r = await navigator.serviceWorker.getRegistration();
      return r?.waiting?.state === "installed" && r.active === navigator.serviceWorker.controller;
    });
    if (transition === "off") {
      const adapter = (await readFile(join(newest, "index.html"), "utf8")).match(/src="(\/assets\/adapter-[^"]+)"/)?.[1];
      assert(adapter && requests.includes(adapter));
      assert.deepEqual(edgeRequests, []);
      return;
    }
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    unreachable = true;
    for (const line of lines) line.destroy();
    if (phone) {
      await page.evaluate(() => new Promise<void>((resolve) => {
        const channel = new MessageChannel();
        channel.port1.onmessage = () => resolve();
        navigator.serviceWorker.controller?.postMessage("reset-installed-bundle", [channel.port2]);
      }));
    } else {
      const cdp = await context.newCDPSession(page);
      await cdp.send("ServiceWorker.enable");
      await cdp.send("ServiceWorker.stopAllWorkers");
      await pause(1000);
    }
    await page.reload({ waitUntil: "commit" });
    await editorOf(page, phone).waitFor();
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    assert(await runs(page, newest));
  },
  async update(context, url, phone) {
    const page = await old(context, url, phone);
    let loads = 0;
    page.on("domcontentloaded", () => loads++);
    renew();
    await until("the new page", () => runs(page, newest));
    await editorOf(page, phone).waitFor();
    // The new worker waits. Replacing the busy old one can hang a load.
    await page.waitForFunction(async () => {
      const it = await navigator.serviceWorker.getRegistration();
      return it?.waiting?.state === "installed" && it.active === navigator.serviceWorker.controller;
    });
    await pause(5000);
    assert.equal(loads, 1, "one reload");
    // An older page had no policy. The one reload already brings it.
    const kept = await page.evaluate(async () => (await caches.match("/"))?.headers.get("content-security-policy"));
    assert.match(String(kept), /sha256-/);
    assert.deepEqual(prompts(), []);
  },
  // Text in the editor holds the reload back until a person asks for it. A
  // prompt whose answer was lost with the old service is not sent again.
  async updateTyped(context, url, phone) {
    const page = await old(context, url, phone);
    lost = true;
    await type(page, phone, "answer lost");
    await send(page, phone, 5000);
    await until("prompt", () => prompts().length === 1);
    await type(page, phone, "still typing");
    let loads = 0;
    page.on("domcontentloaded", () => loads++);
    renew();
    const button = updateButton(page);
    await button.waitFor();
    await pause(6000);
    assert.equal(loads, 0, "no reload while there is text");
    await button.click();
    await until("the new page", () => runs(page, newest));
    await editorOf(page, phone).waitFor();
    await pause(4000);
    assert.equal(loads, 1, "one reload");
    assert.equal(await read(page, phone), "still typing");
    assert.deepEqual(prompts().map((row) => row["text"]), ["answer lost"]);
  },
  // The stored old page asks for a part that is gone, and recovers by itself.
  async updateMissing(context, url, phone) {
    const page = await old(context, url, phone);
    await type(page, phone, "kept");
    await pause(700);
    const part = phone ? "/assets/MobileApp" : "/assets/DesktopCockpitShell";
    const cut = await page.evaluate(async (part) => {
      const gone: string[] = [];
      for (const name of await caches.keys()) {
        const cache = await caches.open(name);
        for (const { url } of await cache.keys())
          if (new URL(url).pathname.startsWith(part) && (await cache.delete(url)))
            gone.push(new URL(url).pathname);
      }
      return gone;
    }, part);
    assert(cut.length > 0, "nothing was stored");
    renew();
    requests = [];
    await page.reload();
    await editorOf(page, phone).waitFor();
    // The new release may keep the part. The old page then works as a whole and
    // offers the update, because there is text.
    const kept = await Promise.all(cut.map((path) => readFile(join(newest, path)).then(() => true, () => false)));
    if (!kept.includes(true) && requests.some((path) => cut.includes(path))) await until("the new page", () => runs(page, newest));
    else if (!(await runs(page, newest))) {
      await updateButton(page).click();
      await until("the new page", () => runs(page, newest));
    }
    await editorOf(page, phone).waitFor();
    assert.equal(await read(page, phone), "kept");
  },
  // Loads at random moments while the new release arrives. None may hang.
  async updateLoads(context, url, phone) {
    const page = await old(context, url, phone);
    renew();
    for (let load = 0; load < 12; load++) {
      await [() => page.goto(url), () => page.goBack(), () => page.goForward(), () => page.reload()][load % 4]?.();
      await editorOf(page, phone).waitFor();
      await pause(Math.random() * 900);
    }
    assert(await runs(page, newest));
  },
  async missing(context, url, phone) {
    const page = await opened(context, url, phone);
    commands = [];
    await page.goto(url + "?session=n-gone");
    await page.getByText("Conversation not found", { exact: false }).first().waitFor();
    if ((await editorOf(page, phone).count()) > 0) {
      await type(page, phone, "to nobody");
      await send(page, phone, 700);
    }
    await pause(700);
    assert.deepEqual(prompts(), []);
    assert.equal(await page.getByText(/^History of /).filter({ visible: true }).count(), 0);
  },
  async tabs(context, url, phone) {
    const one = await opened(context, url, phone);
    await one.goto(url + "?session=n-second");
    await one.getByText(history("n-second")).first().waitFor();
    const two = await context.newPage();
    await two.goto(url + "?session=n-third");
    await two.getByText(history("n-third")).first().waitFor();
    commands = [];
    await one.bringToFront();
    await one.reload();
    await settle(one, phone, "n-second");
    await two.bringToFront();
    await two.reload();
    commands = [];
    await settle(two, phone, "n-third");
  },
};

const build = (html: string): string =>
  /name="cowboy-web-build" content="([^"]+)"/.exec(html)?.[1] ?? "no build";
const runs = async (page: Page, dist: string): Promise<boolean> => {
  const wanted = build(await readFile(join(dist, "index.html"), "utf8"));
  return (await page.content().then(build, () => "")) === wanted;
};
/** The earlier page, stored as after some days of use. */
async function old(context: BrowserContext, url: string, phone: boolean): Promise<Page> {
  assert(before !== undefined);
  dist = before;
  const page = await opened(context, url, phone);
  for (let load = 0; load < 2; load++) {
    await page.goto(url + "?session=n-second");
    await page.getByText(history("n-second")).filter({ visible: true }).first().waitFor();
    await pause(1500);
  }
  assert(await runs(page, before));
  commands = [];
  return page;
}
const updateButton = (page: Page) =>
  page
    .locator("[data-update-action]")
    .or(page.getByRole("button", { name: /is ready\. Reload/ }))
    .filter({ visible: true })
    .first();
/** The service restarts with the new page. */
function renew(): void {
  dist = newest;
  lost = false;
  for (const watcher of pages) watcher.end();
}

async function install(
  context: BrowserContext,
  url: string,
  phone: boolean,
  cut: NonNullable<typeof cutAt>,
  atOnce = false,
): Promise<void> {
  start([]);
  signedIn = false;
  issuer = "approve";
  rate = 150_000;
  if (atOnce) cutAt = { ...cut };
  const page = context.pages()[0] ?? (await context.newPage());
  await page.goto(url, { waitUntil: "commit" });
  const signIn = page.locator("a[href='/auth/sign-in']").filter({ visible: true }).last();
  await signIn.waitFor({ timeout: 120_000 });
  await signIn.click();
  await page.getByRole("link", { name: "Continue" }).waitFor();
  if (!atOnce) cutAt = { ...cut };
  await page.getByRole("link", { name: "Continue" }).click();
  await opens(page, phone);
  assert.equal(cutAt?.times, 0, "the line was cut");
}
/** The app opens by itself, and says nothing worse than that it loads. */
async function opens(page: Page, phone: boolean): Promise<void> {
  for (const end = Date.now() + 240_000; !(await editorOf(page, phone).isVisible().catch(() => false)); await pause(100)) {
    const seen = await page.evaluate(() => document.querySelector("[role=alert]")?.textContent ?? "").catch(() => "");
    assert(!/Something went wrong|Waiting for the connection/.test(seen), "red: " + seen);
    assert(Date.now() < end, "it never opened");
  }
}

/** Sent while the page connects, on a line whose answers take their own time.
 *  The text arrives exactly once or is back in the editor, also when the page is
 *  loaded again or the app is closed in that moment, or when the line is cut. */
async function early(
  context: BrowserContext,
  url: string,
  phone: boolean,
  then: "stay" | "reload" | "close",
  cut: boolean,
): Promise<void> {
  let page = await opened(context, url, phone);
  let answers = 0;
  slow = () => (++answers % 3 === 0 ? 4000 : 300);
  dropped = cut;
  beats = setInterval(() => {
    for (const watcher of pages) watcher.write(JSON.stringify(later()) + "\n");
  }, 10_000);
  commands = [];
  await page.goto(url + "?session=n-second");
  const text = "early text";
  await editorOf(page, phone).waitFor();
  await type(page, phone, text);
  const typed = async (): Promise<boolean> => (await read(page, phone)) === text;
  // Pressed until the page takes it.
  for (const end = Date.now() + 30_000; (await typed()) && Date.now() < end; ) await send(page, phone, 300);
  assert(!(await typed()), "never taken");
  if (then === "reload") await page.reload();
  if (then === "close") {
    const next = await context.newPage();
    await page.close();
    page = next;
    await page.goto(url + "?session=n-second");
  }
  const seen = (what: string) => page.getByText(what).filter({ visible: true }).first();
  await seen(history("n-second")).waitFor({ timeout: 45_000 });
  // Until the service has said twice that it never came, it stands in the conversation.
  const refused = "Your message did not arrive. Nothing was sent.";
  for (const end = Date.now() + 75_000; prompts().length === 0 && Date.now() < end; ) {
    assert(await seen(text).isVisible(), "gone");
    if (await seen(refused).isVisible()) break;
    await pause(500);
  }
  slow = undefined;
  if (cut) {
    // It stays, is not sent by itself, and goes out once when a person says so.
    dropped = false;
    await seen(refused).waitFor();
    await page.reload();
    await seen(refused).waitFor();
    await pause(12_000);
    assert.deepEqual(prompts(), [], "sent by itself");
    assert(await seen(text).isVisible(), "gone after a reload");
    if (results !== undefined)
      await page.screenshot({ path: join(results, `refused-${phone ? "phone" : "desktop"}.png`) });
    if (!phone) await page.getByRole("button", { name: /^Retry send/ }).first().click();
  }
  if (!cut || !phone) await until("one prompt", () => prompts().length > 0);
  await pause(6000);
  assert.deepEqual(prompts().map((row) => row["text"]), cut && phone ? [] : [text]);
  await seen(text).waitFor();
}

async function line(
  context: BrowserContext,
  url: string,
  phone: boolean,
  delay: () => number,
  told = true,
): Promise<void> {
  const page = await opened(context, url, phone);
  slow = delay;
  commands = [];
  requests = [];
  await page.goto(url + "?session=n-second");
  const notice = page.getByText("Connecting to Matrix").filter({ visible: true });
  // The GUI says so after three seconds without the live list.
  if (told) await notice.first().waitFor();
  await settle(page, phone, "n-second");
  // One attempt was enough and nothing was asked twice.
  assert.equal(commands.filter((row) => row["tag"] === "list").length, 1, "one list");
  for (const path of ["/v1/me", "/v1/watch"])
    assert.equal(requests.filter((asked) => asked === path).length, 1, path);
  assert.equal(await notice.count(), 0, "the notice goes away");
}

async function openTrash(page: Page, phone: boolean): Promise<void> {
  if (!phone) {
    await page.getByRole("button", { name: /^Navigator/ }).click();
    await page.getByRole("menuitemradio", { name: /^Trash/ }).click();
  }
  const root = page.locator("[data-session-trash-root]").filter({ visible: true });
  await root.waitFor();
  if ((await root.getAttribute("aria-expanded")) !== "true") await root.click();
}
const rowOf = (page: Page, id: string) =>
  page.locator(`[data-desktop-item="${id}"]`).filter({ visible: true }).first();
async function rowMenu(page: Page, phone: boolean, id: string) {
  if (phone) {
    const drawer = page.getByRole("button", { name: /^Open sessions$/ });
    if (await drawer.isVisible()) await drawer.click();
    await page.getByRole("button", { name: `row actions ${id}`, exact: true }).click();
  } else {
    await rowOf(page, id).focus();
    await page.keyboard.press("s");
  }
  const menu = page.getByRole("menu");
  await menu.waitFor();
  return menu;
}
/** Types a title into the open field and waits until the service has it. */
async function renamed(page: Page, before: string, after: string): Promise<void> {
  const field = page.locator("[data-rename-input], input[aria-label*=ename]").filter({ visible: true }).first();
  await field.waitFor();
  assert.equal(await field.inputValue(), before);
  const count = commands.length;
  await field.fill(after);
  await field.press("Enter");
  await until("rename", () => commands.slice(count).some((row) => row["tag"] === "rename" && row["title"] === after));
  await page.getByText(after).filter({ visible: true }).first().waitFor();
  assert.equal(commands.filter((row) => row["title"] === after).length, 1);
}
/** The conversation that is open now. */
async function open(page: Page): Promise<string> {
  const shown = page.getByText(/^History of /).filter({ visible: true }).first();
  return String(await shown.textContent()).slice(history("").length);
}
/** One row under the text that is being written. */
const row = (page: Page, text: string) =>
  page.locator("[role=option]").filter({ hasText: text }).filter({ visible: true }).first();
async function fresh(page: Page, phone: boolean, text: string): Promise<void> {
  await editorOf(page, phone).click();
  if (!phone) await page.keyboard.press("i");
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Backspace");
  await page.keyboard.insertText(text);
}
async function said(page: Page, phone: boolean, text: string, within = 12_000): Promise<void> {
  const count = prompts().length;
  const start = Date.now();
  await send(page, phone, 5000);
  await until("prompt " + text, () => prompts().length > count);
  await until("empty editor", async () => (await read(page, phone))?.trimEnd() !== text.replace("\u2060", ""));
  await pause(300);
  assert(Date.now() - start < within, "waited to send");
  assert.equal(String(prompts().at(-1)?.["text"]).trimEnd(), text);
}
async function creation(page: Page, phone: boolean) {
  if (phone) await page.getByRole("button", { name: /^Open sessions$/ }).click();
  await page.getByRole("button", { name: /new session|create/i }).first().click();
  const form = page.getByRole("dialog", { name: "Create" });
  await until("choices", () => form.getByRole("button", { name: START }).isEnabled());
  return form;
}
async function opened(
  context: BrowserContext,
  url: string,
  phone: boolean,
  offered: readonly string[] = [],
): Promise<Page> {
  start(offered);
  const page = context.pages()[0] ?? (await context.newPage());
  await page.goto(url);
  await page.waitForFunction(() => navigator.serviceWorker.controller?.state === "activated");
  await editorOf(page, phone).waitFor();
  await page.getByText(/^History of /).filter({ visible: true }).first().waitFor();
  // The saved list is written after the live one. Later loads start from it.
  await until("saved list", async () => await saved(page));
  return page;
}
/** What the service holds when a case begins. */
function start(offered: readonly string[]): void {
  rate = undefined;
  cutAt = undefined;
  offers = new Set(offered);
  chosenModes.clear();
  titles.clear();
  trashed.clear();
  named.clear();
  searches = [];
  machine = "here";
  running = undefined;
  failedStart = undefined;
  signedIn = true;
  unreachable = false;
  hanging = false;
  dropped = false;
  clearInterval(beats);
  devices = [];
  held = 0;
  slow = undefined;
  lost = false;
  requests = [];
  commands = [];
  sessions.clear();
  for (const id of ["n-first", "n-second", "n-third"]) sessions.set(id, []);
}
/** The device copy of the list, which paints before the service answers. */
const saved = (page: Page): Promise<boolean> =>
  page.evaluate(async () => {
    for (const { name } of await indexedDB.databases()) {
      const db = await new Promise<IDBDatabase>((ok, no) => {
        const open = indexedDB.open(name ?? "");
        open.onsuccess = () => ok(open.result);
        open.onerror = () => no(new Error("open"));
      });
      try {
        for (const store of db.objectStoreNames) {
          const rows = await new Promise<unknown[]>((ok, no) => {
            const all = db.transaction(store).objectStore(store).getAll();
            all.onsuccess = () => ok(all.result);
            all.onerror = () => no(new Error("read"));
          });
          if (rows.some((row) => /"sessions":\[.*n-third/.test(JSON.stringify(row)))) return true;
        }
      } finally {
        db.close();
      }
    }
    return false;
  });
/** Type and send at once, then again once the list is there. */
async function settle(page: Page, phone: boolean, id: string): Promise<void> {
  const early = "early " + id;
  const waiting = held > 0 || slow !== undefined;
  if (waiting) {
    await editorOf(page, phone).waitFor();
    await type(page, phone, early);
    await send(page, phone, 500);
    assert.deepEqual(prompts(), [], "sent before the live list");
  }
  await until(
    "history of " + id,
    async () => (await page.getByText(history(id)).filter({ visible: true }).count()) > 0,
  ).catch(async (error: unknown) => {
    // Another conversation is open: show in the failure where a prompt goes.
    await send(page, phone, 2000);
    await pause(500);
    throw error;
  });
  await pause(600);
  held = 0;
  if (waiting) {
    assert.deepEqual(prompts(), [], "sent by itself after the live list");
    assert.equal(await read(page, phone), early, "typed text is kept");
  } else await type(page, phone, early);
  await send(page, phone, 5000);
  await until("prompt", () => prompts().length > 0);
  await pause(300);
  assert.deepEqual(
    prompts().map((row) => [row["session"], row["text"]]),
    [[id, early]],
  );
  const shown = await page.getByText(/^History of /).filter({ visible: true }).allTextContents();
  assert(shown.length > 0 && shown.every((text) => text === history(id)), shown.join());
}

const dir = await mkdtemp(join(tmpdir(), "matrix-select-"));
const [key, cert] = [join(dir, "key"), join(dir, "cert")];
execFileSync(
  "openssl",
  ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost"].concat(
    ["-keyout", key, "-out", cert],
  ),
  { stdio: "ignore" },
);
const server = createSecureServer({ allowHTTP1: true, key: await readFile(key), cert: await readFile(cert) }, (ask, answer) => {
  const reply = answer as unknown as ServerResponse;
  readText(ask)
    .then((body) => serve(new URL(ask.url ?? "/", "https://localhost").pathname, body, reply))
    .catch((error: unknown) => {
      console.error(error);
      reply.destroy();
    });
});
const lines = new Set<{ destroy(): unknown }>();
server.on("secureConnection", (line) => {
  if (unreachable) return void line.destroy();
  lines.add(line);
  line.on("close", () => lines.delete(line));
  line.on("error", () => undefined);
});
server.on("sessionError", () => undefined);
await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
const address = server.address();
assert(record(address));
const url = `https://localhost:${String(address["port"])}/`;
const edge = bundle ? await secondServer(await readFile(key), await readFile(cert), new URL(url).origin, newest, types, () => unreachable) : undefined;
const chosen = process.argv.slice(2);
let failed = 0;
try {
  for (const [engine, browser] of [["chromium", chromium], ["webkit", webkit]] as const)
    for (const phone of [true, false])
      for (const [name, run] of Object.entries(cases)) {
        if (bundle && phone !== (engine === "webkit")) continue;
        if ((name === "updateInstalled") !== Boolean(transition)) continue;
        scenario("");
        const label = `${engine}-${phone ? "phone" : "desktop"} ${name}`;
        if (name.startsWith("update") && before === undefined) continue;
        dist = newest;
        if (chosen.length > 0 && !chosen.some((part) => label.includes(part))) continue;
        for (let round = 1; round <= rounds; round++) {
          const context = await browser.launchPersistentContext(join(dir, label + String(round)), {
            args: engine === "chromium" ? ["--ignore-certificate-errors"] : [],
            ignoreHTTPSErrors: true,
            isMobile: phone,
            hasTouch: phone,
            viewport: phone ? { width: 390, height: 844 } : { width: 1400, height: 920 },
          });
          context.setDefaultTimeout(12_000);
          const broken: string[] = [];
          await context.exposeFunction("policyBroken", (what: string) => broken.push(what));
          await context.addInitScript(() =>
            addEventListener("securitypolicyviolation", (event) => {
              (globalThis as unknown as { policyBroken: (what: string) => void }).policyBroken(
                `${event.violatedDirective} ${event.blockedURI} ${event.sourceFile}:${String(event.lineNumber)}`,
              );
            }),
          );
          const foreign: string[] = [];
          context.on("request", (asked) => {
            const { protocol, host, pathname } = new URL(asked.url());
            if (bundle && [remote, missing].includes(new URL(asked.url()).origin)) return;
            if (/^https?:$/.test(protocol) && host !== new URL(url).host && pathname !== "/issuer") foreign.push(asked.url());
          });
          try {
            await run(context, url, phone);
            assertPrivate();
            assert.deepEqual([broken, foreign], [[], []], "policy or foreign requests");
            assert.deepEqual(requests.filter((path) => /^\/(api|ws|v1\/archive)/.test(path)), []);
            console.log("ok", label, round);
          } catch (error) {
            failed++;
            if (bundle) console.error("edge", edgeRequests.slice(0, 3), "local", requests.slice(0, 6), "policy", broken.slice(0, 2));
            const sent = prompts().map((row) => row["session"]);
            console.log("FAILED", label, round, String(error).slice(0, 400), "prompts to:", sent);
            if (results !== undefined)
              await context.pages()[0]?.screenshot({ path: join(results, `${label}-${String(round)}.png`) }).catch(() => undefined);
          } finally {
            await context.close();
          }
        }
      }
} finally {
  clearInterval(beats);
  for (const line of lines) line.destroy();
  edge?.close();
  server.close();
  await rm(dir, { recursive: true, force: true });
}

process.exitCode = failed === 0 ? 0 : 1;
