import { fieldAt, readObject, textBody, objects, required, readSummary } from "./inspect.ts";
import { isTruthy, nonEmpty } from "../truth.ts";
// See delivery-3-probe.rs. Real Delivery and Service of next/gui against the real service.
import assert from "node:assert/strict";
import { Delivery, ledger } from "../dispatch.ts";
import { Service } from "../service.ts";
import { updateProvider } from "../providerUpdate.ts";
import { Memory, locks } from "../fixture/journal.ts";
const [addr, name=""] = process.argv.slice(2);
assert((addr != null && addr !== "") && name !== "");
const J = JSON.stringify;
let count: string[] = []; let cut: ((path: string, body: {tag?:string}) => "before" | "after" | undefined) | undefined;
async function raw(path: string, init: RequestInit): Promise<Response> {
  const headers = new Headers(init.headers);
  headers.set("host", name); headers.set("origin", "https://" + name); headers.set("cookie", "__Host-session=synthetic");
  return fetch("http://" + addr + path, { ...init, headers, redirect: "error" });
}
async function net(path: string, init: RequestInit): Promise<Response> {
  const body = typeof init.body === "string" ? readObject(init.body) : {};
  const how = cut?.(path, body);
  if (how === "before") throw new Error("cut");
  // The service may refuse a long body before its end and close. Then the line
  // is reset before the answer is read: the same lost receipt as a cut.
  const r = await raw(path, init).catch((error: unknown) => { if (how === "after") throw new Error("cut"); throw error; });
  count.push((typeof body["tag"]==="string"?body["tag"]:path) + ":" + r.status + (r.ok ? "" : ":" + (await r.clone().text()).slice(0, 150)));
  if (how === "after") throw new Error("cut");
  return r;
}
const post = (b: unknown): RequestInit => ({ method: "POST", headers: { "content-type": "application/json", "matrix-reads": "update,automatic,trash_kept,paused,drafts,delivery,queue_lease" }, body: J(b) });
const api = async (b: unknown, path = "/v1/commands") => { const r = await raw(path, post(b)); return readObject(nonEmpty(await r.text()) ?? "{}"); };
const summary = async (s = "n-a") => fieldAt(await api({ tag: "history", session: s }), "summary");
const mark = ledger(await raw("/v1/commands", post({ tag: "history", session: "n-a" }))); assert((mark != null && mark !== ""));
const says: string[] = [];
type Page = { d: Delivery; j: Memory; stop: () => void; s: Service };
const page = (j = new Memory(), lock = locks(), owner = "me", m = mark): Page => {
  let live = true;
  const d = new Delivery(owner, m, j, net, () => live, t => says.push(t), lock, ms => Bun.sleep(Math.min(ms, 60)));
  d.resends.session = () => "codex";
  return { d, j, stop: () => { live = false; }, s: new Service((p, i) => d.call(p, i)) };
};
let n = 0; const op = (p = "x") => p + "-" + ++n;
const within = async (p: Promise<unknown>, ms = 2500) => Promise.race([p.then(async v => v instanceof Response ? v.status + " " + (await v.clone().text()).slice(0, 160) : J(v), e => "threw " + e), Bun.sleep(ms).then(() => "NO ANSWER in " + ms + " ms")]);
const show = (what: string, ...x: unknown[]) => {
  const summary=J(x);
  if (what==="4" && ["steer nothing","too long","bad number"].includes(String(x[0]))) {
    assert.match(String(x[1]), /threw Error: cut/); return;
  }
  if (what==="4" && ["drafts/time","drafts/move","folder","folder file","pause","unpause","trash"].includes(String(x[0])))
    assert.match(String(x[1]),/^200 /);
  if (what==="4" && ["rename","mute","restore","clear","dismiss nothing","resume"].includes(String(x[0])))
    assert.match(String(x[1]),/^409 /);
  assert(!summary.includes("NO ANSWER") && !summary.includes("threw"), what+" "+summary);
  if (what==="1" && x[0]==="second with the old revision") assert.match(String(x[1]), /^409 /);
  if (what==="1" && summary.includes("message behind")) assert.match(summary,/message behind it: 200/);
  if (what==="2" && x[0]==="update now") assert.match(String(x[1]), /^409 /);
  if (what==="3" && x[0]==="message") assert.equal(x[3],0);
};
const tail = () => { const t: Record<string, number> = {}; for (const c of count) t[c] = (t[c] ?? 0) + 1; count = []; return t; };
const lane = async (p: Page, s = "n-a") => { const id = op("behind"); const r = await within(p.d.call("/v1/commands", post({ tag: "prompt", session: s, operation: id, text: id }))); return "message behind it: " + r; };

async function step(name: string, run: () => Promise<void>) { says.length = 0; count = []; cut = undefined; await run(); if (says.length > 0) show(name + " told", [...new Set(says)]); }

await step("1 automatic update toggled from a stale page", async () => {
  const p = page(); const row = readSummary(await summary());
  show("1", "automatic", fieldAt(row, "automatic"), "update", isTruthy(row.update));
  const put = (policy: NonNullable<Parameters<typeof updateProvider>[4]>) => updateProvider(p.s, "n-a", new Request("http://x/", { method: "PUT", body: J({ enabled: !policy.enabled }) }), row.update, policy);
  show("1", "first", await within(put(required(row.automatic))));
  show("1", "second with the old revision", await within(put(required(row.automatic))), tail());
  show("1", await lane(p), "rows", p.j.rows.length, tail());
  assert.equal(p.j.rows.length,0); p.stop(); const q = page(p.j); await q.d.resume(); await Bun.sleep(1200);
  show("1", "after reload rows", q.j.rows.length, await lane(q)); q.stop();
});
await step("5 taken back in every order", async () => {
  const s = "n-a"; const res: Record<string, number> = {};
  for (let i = 0; i < 60; i++) {
    const j = new Memory(), lock = locks(); const a = page(j, lock), b = page(j, lock); const id = "tb" + i; const late: string[] = [];
    let k = 0; cut = (_path, body) => { if (body.tag !== "prompt" && body.tag !== "close") return; if (body.tag === "prompt") late.push(J(body)); return Math.random() < 0.4 && k++ < 4 ? (Math.random() < 0.5 ? "before" : "after") : undefined; };
    const go = a.d.call("/v1/commands", post({ tag: "prompt", session: s, operation: id, text: id }));
    await Bun.sleep(Math.random() * 25);
    if (i % 4 === 0) { a.stop(); void b.d.resume().catch(error => globalThis.reportError(error)); }
    const taken = await b.d.close(s, id); const answer = await Promise.race([go.then(r => r.status), Bun.sleep(3000).then(() => 0)]);
    cut = undefined; for (const body of late) await raw("/v1/commands", post(readObject(body)));
    await Bun.sleep(5);
    const there = fieldAt(await api({ tag: "lookup", session: s, operation: id }), "tag") === "lookup_result";
    assert.equal(taken,!there); assert((answer !== 0 && !Number.isNaN(answer)));
    const key = `said ${taken ? "taken back" : "accepted"}, in ledger ${there}, sender got ${answer}, rows ${j.rows.length}`; res[key] = (res[key] ?? 0) + 1; a.stop(); b.stop();
  }
  show("5", res);
});
await step("7 ordinary queue edit", async () => {
  const p = page(); await api({ tag: "prompt", session: "n-a", operation: "plain", text: "plain" });
  show("7", "withdraw", await within(p.d.call("/v1/commands", post({ tag: "withdraw", session: "n-a", operation: op("wd"), prompt: "plain" }))), tail()); assert(!says.some(t=>t.includes("already accepted"))); assert.equal(p.j.rows.length,0); p.stop();
});
await step("2 stopped queue, then Update now", async () => {
  const p = page(); const row = readSummary(await summary());
  await api({ tag: "prompt", session: "n-a", operation: "waiting", text: "waiting" });
  const items: unknown = fieldAt(await api({ tag: "history", session: "n-a" }), "items");
  show("2", "stop", await within(p.d.call("/v1/commands", post({ tag: "stop", session: "n-a", operation: op("stop"), prompt: fieldAt(items, 0, "prompt") }))));
  const end=process.env["END_TURN"]; assert((end != null && end !== "")); await Bun.write(end, ""); await Bun.sleep(2500);
  const now: unknown = await summary(); show("2", "state", fieldAt(now, "activity"), fieldAt(now, "queued"), fieldAt(now, "again"), isTruthy(fieldAt(now, "update")));
  const u: unknown = fieldAt(now, "update") ?? row.update;
  show("2", "plain reload", await within(p.d.call("/v1/commands", post({ tag: "hibernate", session: "n-a", operation: op("rl"), reload: true }))), tail());
  assert(isTruthy(u)); show("2", "update now", await within(p.d.call("/v1/commands", post({ tag: "hibernate", session: "n-a", operation: op("up"), reload: true, update: { source: fieldAt(u, "source"), target: fieldAt(u, "target"), epoch: fieldAt(u, "epoch") } }))), tail());
  show("2", "Send now behind it", await within(p.d.call("/v1/commands", post({ tag: "send_now", session: "n-a", operation: op("sn"), prompt: "waiting" }))));
  show("2", "withdraw behind it", await within(p.d.call("/v1/commands", post({ tag: "withdraw", session: "n-a", operation: op("wd"), prompt: "waiting" }))), "rows", p.j.rows.map(r => fieldAt(JSON.parse(String(r.body)), "tag")), tail());
  assert.equal(p.j.rows.length,0); p.stop();
});
await step("3 a session deleted elsewhere", async () => {
  for (const s of ["n-gone", "n-gone2"]) await api({ tag: "create", session: s, provider: "codex", operation: "c-" + s });
  const p = page();
  for (const s of ["n-gone"]) {
    await api({ tag: "trash", session: s, operation: op("t") });
    for (let i = 0; i < 100; i++) {
      const r: unknown = await summary(s);
      const e = await api({ tag: "erase", operation: op("erase"), sessions: [{ session: s, version: fieldAt(r, "trash_version"), content: fieldAt(r, "trash_content") }] }, "/v1/trash");
      if (Array.isArray(e["gone"]) && e["gone"].length > 0) break; assert(i < 99); await Bun.sleep(50);
    }
  }
  count = [];
  show("3", "message", await within(p.d.call("/v1/commands", post({ tag: "prompt", session: "n-gone", operation: "late", text: "late" })), 4000), "rows", p.j.rows.length, tail());
  show("3", "Discard of it", await within(p.d.close("n-gone", "late")), tail());
  show("3", "Create repeated", await within(p.d.call("/v1/commands", post({ tag: "create", session: "n-gone", provider: "codex", operation: "c-n-gone" })), 4000), tail());
  assert.equal(p.j.rows.length,0); p.stop();
});
await step("4 lost receipt on every route", async () => {
  const p = page(); const once = new Set<string>();
  cut = (path, body) => { const k = path + J(body); if (body.tag === "close" || once.has(k)) return; once.add(k); return "after"; };
  const at = Date.now() + 3600000; const b = "n-gone2";
  const time = { session: b, operation: op("time"), text: "timed", schedule: { delivery: "back", fire_at_ms: at } };
  show("4", "drafts/time", await within(p.d.call("/v1/drafts/time", post(time))), tail());
  await api({ tag: "save_draft", session: b, operation: "dr", text: "to move" });
  const drafts = objects(fieldAt(await api({ tag: "drafts", session: b }), "items")); show("4", "drafts", drafts);
  const dr: unknown = drafts.find(d => d["text"] === "to move");
  show("4", "drafts/order", await within(p.d.call("/v1/drafts/order", post({ session: b, expected: drafts.map(d => d["id"]), order: drafts.map(d => d["id"]).reverse() }))), tail());
  assert(isTruthy(dr)); show("4", "drafts/move", await within(p.d.call("/v1/drafts/move", post({ session: b, to_session: "n-a", operation: op("mv"), draft: { id: fieldAt(dr, "id"), revision: fieldAt(dr, "revision") } }))), tail());
  show("4", "folder", await within(p.d.call("/v1/folders", post({ operation: op("fo"), change: { tag: "create", id: "f1", name: "one" } }))), tail());
  show("4", "folder file", await within(p.d.call("/v1/folders", post({ operation: op("fi"), change: { tag: "file", sessions: ["n-a"], folder: "f1" } }))), tail());
  show("4", "policy", await within(p.d.call("/v1/delivery-policy", post({ session: b, policy: { mode: "queue", revision: 0 } }))), tail());
  show("4", "rename", await within(p.d.call("/v1/commands", post({ tag: "rename", session: b, operation: op("rn"), title: "new" }))), tail());
  show("4", "mute", await within(p.d.call("/v1/commands", post({ tag: "mute", session: b, operation: op("mu"), muted: true }))), tail());
  show("4", "pause", await within(p.d.call("/v1/commands", post({ tag: "pause", session: b, operation: op("pa"), paused: true }))), tail());
  show("4", "unpause", await within(p.d.call("/v1/commands", post({ tag: "pause", session: b, operation: op("pa"), paused: false }))), tail());
  show("4", "trash", await within(p.d.call("/v1/commands", post({ tag: "trash", session: b, operation: op("tr") }))), tail());
  show("4", "restore", await within(p.d.call("/v1/commands", post({ tag: "restore", session: b, operation: op("re") }))), tail());
  show("4", "clear", await within(p.d.call("/v1/commands", post({ tag: "clear_conversation", session: b, operation: op("cl") }))), tail());
  show("4", "dismiss nothing", await within(p.d.call("/v1/commands", post({ tag: "dismiss", session: b, operation: op("di"), input_id: "none" }))), tail());
  show("4", "resume", await within(p.d.call("/v1/commands", post({ tag: "resume", session: b, operation: op("rs") }))), tail());
  show("4", "steer nothing", await within(p.d.call("/v1/commands", post({ tag: "steer", session: b, operation: op("st"), text: "x", prompt: "none", worker: "w", turn: "t" }))), tail());
  show("4", "calls stop", await within(p.d.call("/v1/calls/stop", post({ session: b, operation: op("cs"), call: "none" }))), tail());
  show("4", "calls dismiss", await within(p.d.call("/v1/calls/dismiss", post({ session: b, operation: op("cd"), call: "none" }))), tail());
  show("4", "activity stop", await within(p.d.call("/v1/activity/stop", post({ session: b, operation: op("as"), task: "none", worker: "w" }))), tail());
  show("4", "review", await within(p.d.call("/v1/reviews", post({ session: b, operation: op("rv"), text: "x" }))), tail());
  show("4", "pins", await within(p.d.call("/v1/pins", post({ session: b, action: "none" }))), tail());
  show("4", "queue lease", await within(p.d.call("/v1/queue/lease", post({ session: b, action: "renew", owner: crypto.randomUUID(), editing: { id: "none", token: "t" } }))), tail());
  show("4", "too long", await within(p.d.call("/v1/commands", post({ tag: "prompt", session: b, operation: op("lg"), text: "x".repeat(3_000_000) })), 5000), tail());
  show("4", "bad number", await within(p.d.call("/v1/commands", post({ tag: "prompt", session: b, operation: "a/b", text: "x" }))), tail());
  show("4", await lane(p, b), "rows", p.j.rows.length, p.j.rows.map(r => r.path + textBody(fieldAt(JSON.parse(String(r.body)), "tag") ?? "")), tail());
  assert.equal(p.j.rows.length,0); p.stop();
});
