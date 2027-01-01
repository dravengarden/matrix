// answers.mts INVENTORY: every request of the legacy page and CLI, asked in the
// open page of the real new service. Writes OUT/observed.json for answers.py.
// Reads come first, writes after them, and signing out is last.
import { createRequire } from "node:module";
import fs from "node:fs";
const pw = createRequire(process.env.MATRIX_VISUAL_PLAYWRIGHT + "/")("playwright");
const origin = "https://service.invalid";
const inventory = JSON.parse(fs.readFileSync(process.argv[2]!, "utf8"));
const asks = JSON.parse(fs.readFileSync(process.env.HERE + "/asks.json", "utf8"));
const browser = await pw.chromium.launch({ args: ["--no-sandbox"] });
const context = await browser.newContext({ ignoreHTTPSErrors: true, serviceWorkers: "block" });
await context.addCookies([{ name: "__Host-session", value: "synthetic", url: origin, secure: true, httpOnly: true }]);
const page = await context.newPage();
page.on("pageerror", (error: unknown) => console.log("page error", String(error).slice(0, 200)));
// What the adapter hands the page over its socket, as the page receives it.
await page.addInitScript(() => {
  const seen = ((globalThis as any).seenMessages = [] as unknown[]);
  const keep = (data: unknown) => { if (typeof data === "string" && seen.length < 5000) { try { seen.push(JSON.parse(data)); } catch { /* not ours */ } } };
  const Native = MessageEvent;
  globalThis.MessageEvent = class extends Native { constructor(type: string, init?: MessageEventInit) { super(type, init); keep(init?.data); } } as typeof MessageEvent;
});
const made = await context.request.post(`${origin}/v1/folders`, { headers: { origin },
  data: { operation: "folder-1", change: { tag: "create", id: "f1", name: "Later" } } });
if (!made.ok()) throw new Error(`no folder: ${made.status()}`);
await page.goto(`${origin}/?session=n-t0000000`, { waitUntil: "domcontentloaded" });
await page.locator("[data-session-row], [data-desktop-item], [data-user-bubble]").first().waitFor({ timeout: 45_000 });
await page.waitForTimeout(5_000);
// Children in every state, so that their rows carry every field there is.
await page.evaluate(async () => {
  for (const [n, text] of [[1, "die at work"], [2, "serve a page"], [3, "serve a page and wait"]] as const)
    await fetch("/v1/commands", { method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ tag: "prompt", session: `n-t000000${n}`, operation: `ask-${n}`, text }) });
});
await page.waitForTimeout(8_000);
const observed = await page.evaluate(async ({ routes, asks }: any) => {
  const shape = (v: any, at = "", out = new Set<string>(), depth = 0): Set<string> => {
    if (depth > 7) return out;
    if (Array.isArray(v)) for (const x of v.slice(0, 40)) shape(x, at + "[]", out, depth + 1);
    else if (v !== null && typeof v === "object") for (const [k, x] of Object.entries(v)) {
      const name = at + "." + (/^[a-z_]+$/i.test(k) ? k : "*");
      out.add(name);
      shape(x, name, out, depth + 1);
    }
    return out;
  };
  /** An answer whose every list and map is empty may hide a gap. */
  const bare = (v: any): boolean => v !== null && typeof v === "object" &&
    (Array.isArray(v) ? v.length === 0 : Object.values(v).every((x) => x === null || typeof x !== "object" || bare(x)));
  const lists = (v: any): boolean => v !== null && typeof v === "object" && (Array.isArray(v) || Object.values(v).some(lists));
  const read = async (path: string): Promise<any> => (await fetch(path)).json().catch(() => ({}));
  const [accounts, agents] = [await read("/api/provider-accounts"), await read("/api/agents")];
  const values: Record<string, string> = { ...asks.values,
    ACCOUNT: accounts.registry?.accounts?.[0]?.id ?? "x", DATASET: accounts.dataset?.dataset_id ?? "x",
    AGENT: encodeURIComponent(agents.agents?.[0]?.id ?? "x") };
  const fill = (text: string) => text.replace(/\$([A-Z]+)/g, (all, k: string) => values[k] ?? all);
  const list: [string, string, any][] = [];
  for (const [path, route] of Object.entries<any>(routes)) for (const method of route.methods) {
    const key = method + " " + path;
    if (!path.startsWith("/api/") || method === "ANY") continue;
    list.push([key, method, asks.requests[key] ?? {}]);
  }
  const order = ([key, method]: any) => key === "POST /api/auth/logout" ? 2 : method === "GET" ? 0 : 1;
  list.sort((a, b) => order(a) - order(b));
  const result: Record<string, unknown> = {};
  const kinds = new Set<string>(), boots: unknown[] = [];
  // A read that never reached the service was made up by the page itself or kept from before.
  performance.setResourceTimingBufferSize(20_000);
  const reached = () => performance.getEntriesByType("resource").filter((it) => new URL(it.name).pathname.startsWith("/v1/")).length;
  for (const [key, method, ask] of list) {
    let url: string = ask.url ?? key.slice(method.length + 1);
    for (const [start, id] of Object.entries<string>(asks.ids)) url = url.replace(start + "/{}", start + "/" + id);
    url = fill(url.replaceAll("{}", "x"));
    const headers: Record<string, string> = { "idempotency-key": "probe-" + Math.random().toString(36).slice(2), ...JSON.parse(fill(JSON.stringify(ask.headers ?? {}))) };
    const body = method === "GET" ? undefined : ask.body === null ? undefined : fill(JSON.stringify(ask.body ?? {}));
    if (body !== undefined) headers["content-type"] = "application/json";
    const stop = new AbortController();
    const before = reached();
    const timer = setTimeout(() => stop.abort(), 8_000);
    try {
      const reply = await fetch(url, { method, headers, signal: stop.signal, ...(body === undefined ? {} : { body }) });
      const stream = reply.headers.get("content-type")?.startsWith("text/event-stream") === true;
      const text = stream ? "" : (await reply.text()).slice(0, 400_000);
      let value: unknown;
      try { value = JSON.parse(text); } catch { /* text */ }
      if (/\/(bootstrap|history)/.test(key)) boots.push(value);
      result[key] = { url, status: reply.status, text: reply.ok ? "" : text.slice(0, 160), asked: reached() > before, bare: reply.ok && lists(value) && bare(value), fields: value === undefined ? [] : [...shape(value)].sort() };
    } catch (error) { result[key] = { url, status: 0, text: String(error).slice(0, 100), bare: false, fields: [] }; }
    clearTimeout(timer);
  }
  const types = new Set<string>(), fields = new Set<string>();
  // Names only. No text of a conversation leaves the page.
  const look = (v: any): void => {
    if (v === null || typeof v !== "object") return;
    if (!Array.isArray(v)) {
      if (typeof v.sessionUpdate === "string") kinds.add(v.sessionUpdate);
      if (typeof v.id === "string" && v.id.startsWith("n-") && "status" in v && "provider" in v)
        for (const [k, x] of Object.entries(v)) if (x !== null && x !== undefined) fields.add(k);
    }
    for (const x of Object.values(v)) look(x);
  };
  for (const message of (globalThis as any).seenMessages) { if (typeof message.type === "string") types.add(message.type); look(message); }
  look(boots);
  return { requests: result, messages: [...types].sort(), session_fields: [...fields].sort(), update_kinds: [...kinds].sort() };
}, { routes: inventory.routes, asks });
fs.writeFileSync(process.env.OUT + "/observed.json", JSON.stringify(observed, undefined, 1));
console.log(Object.keys(observed.requests).length, "requests asked,", observed.messages.length, "kinds of message,", observed.session_fields.length, "fields of a row,", observed.update_kinds.length, "kinds of update");
await browser.close();
