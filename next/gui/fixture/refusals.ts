// See delivery-3-probe.rs. Real Delivery and Service of next/gui against the real service.
import assert from "node:assert/strict";
import { Delivery, ledger } from "../dispatch.ts";
import { Service } from "../service.ts";
import { updateProvider } from "../providerUpdate.ts";
import { Memory, locks } from "../fixture/journal.ts";
const [addr, name] = process.argv.slice(2);
const J = JSON.stringify;
let count: string[] = []; let cut: ((path: string, body: any) => "before" | "after" | undefined) | undefined;
async function raw(path: string, init: RequestInit): Promise<Response> {
  const headers = new Headers(init.headers);
  headers.set("host", name!); headers.set("origin", "https://" + name); headers.set("cookie", "__Host-session=synthetic");
  return fetch("http://" + addr + path, { ...init, headers, redirect: "error" });
}
async function net(path: string, init: RequestInit): Promise<Response> {
  const body = typeof init.body === "string" ? JSON.parse(init.body) : {};
  const how = cut?.(path, body);
  if (how === "before") throw new Error("cut");
  const r = await raw(path, init);
  count.push((body.tag ?? path) + ":" + r.status + (r.ok ? "" : ":" + (await r.clone().text()).slice(0, 150)));
  if (how === "after") throw new Error("cut");
  return r;
}
const post = (b: unknown): RequestInit => ({ method: "POST", headers: { "content-type": "application/json", "matrix-reads": "update,automatic,trash_kept,paused,drafts,delivery,queue_lease" }, body: J(b) });
const api = async (b: unknown, path = "/v1/commands") => { const r = await raw(path, post(b)); return JSON.parse(await r.text() || "{}"); };
const summary = async (s = "n-a") => (await api({ tag: "history", session: s })).summary;
const mark = ledger(await raw("/v1/commands", post({ tag: "history", session: "n-a" })))!;
const says: string[] = [];
type Page = { d: Delivery; j: Memory; stop: () => void; s: Service };
const page = (j = new Memory(), lock = locks(), owner = "me", m = mark): Page => {
  let live = true;
  const d = new Delivery(owner, m, j, net, () => live, t => says.push(t), lock, ms => Bun.sleep(Math.min(ms, 60)));
  return { d, j, stop: () => { live = false; }, s: new Service((p, i) => d.call(p, i)) };
};
let n = 0; const op = (p = "x") => p + "-" + ++n;
const within = async (p: Promise<unknown>, ms = 2500) => Promise.race([p.then(async v => v instanceof Response ? v.status + " " + (await v.clone().text()).slice(0, 160) : J(v), e => "threw " + e), Bun.sleep(ms).then(() => "NO ANSWER in " + ms + " ms")]);
const show = (what: string, ...x: unknown[]) => {
  const summary=J(x);
  assert(!summary.includes("NO ANSWER") && !summary.includes("threw"), what+" "+summary);
  if (what==="1" && x[0]==="second with the old revision") assert.match(String(x[1]), /^409 /);
  if (what==="1" && summary.includes("message behind")) assert.match(summary,/message behind it: 200/);
  if (what==="2" && x[0]==="update now") assert.match(String(x[1]), /^409 /);
  if (what==="3" && x[0]==="message") assert.equal(x[3],0);
};
const tail = () => { const t: Record<string, number> = {}; for (const c of count) t[c] = (t[c] ?? 0) + 1; count = []; return t; };
const lane = async (p: Page, s = "n-a") => { const id = op("behind"); const r = await within(p.d.call("/v1/commands", post({ tag: "prompt", session: s, operation: id, text: id }))); return "message behind it: " + r; };

async function step(name: string, run: () => Promise<void>) { says.length = 0; count = []; cut = undefined; try { await run(); } catch (e) { throw e; } if (says.length) show(name + " told", [...new Set(says)]); }

await step("1 automatic update toggled from a stale page", async () => {
  const p = page(); const row = await summary();
  show("1", "automatic", row.automatic, "update", !!row.update);
  const put = (policy: any) => updateProvider(p.s, "n-a", new Request("http://x/", { method: "PUT", body: J({ enabled: !policy.enabled }) }), row.update, policy);
  show("1", "first", await within(put(row.automatic)));
  show("1", "second with the old revision", await within(put(row.automatic)), tail());
  show("1", await lane(p), "rows", p.j.rows.length, tail());
  assert.equal(p.j.rows.length,0); p.stop(); const q = page(p.j); await q.d.resume(); await Bun.sleep(1200);
  show("1", "after reload rows", q.j.rows.length, await lane(q)); q.stop();
});
await step("7 ordinary queue edit", async () => {
  const p = page(); await api({ tag: "prompt", session: "n-a", operation: "plain", text: "plain" });
  show("7", "withdraw", await within(p.d.call("/v1/commands", post({ tag: "withdraw", session: "n-a", operation: op("wd"), prompt: "plain" }))), tail()); assert(!says.some(t=>t.includes("already accepted"))); assert.equal(p.j.rows.length,0); p.stop();
});
await step("2 stopped queue, then Update now", async () => {
  const p = page(); const row = await summary();
  await api({ tag: "prompt", session: "n-a", operation: "waiting", text: "waiting" });
  const items = (await api({ tag: "history", session: "n-a" })).items;
  show("2", "stop", await within(p.d.call("/v1/commands", post({ tag: "stop", session: "n-a", operation: op("stop"), prompt: items[0].prompt }))));
  await Bun.write(process.env["END_TURN"]!, ""); await Bun.sleep(2500);
  const now = await summary(); show("2", "state", now.activity, now.queued, now.again, !!now.update);
  const u = now.update ?? row.update;
  show("2", "plain reload", await within(p.d.call("/v1/commands", post({ tag: "hibernate", session: "n-a", operation: op("rl"), reload: true }))), tail());
  assert(u); show("2", "update now", await within(p.d.call("/v1/commands", post({ tag: "hibernate", session: "n-a", operation: op("up"), reload: true, update: { source: u.source, target: u.target, epoch: u.epoch } }))), tail());
  show("2", "Send now behind it", await within(p.d.call("/v1/commands", post({ tag: "send_now", session: "n-a", operation: op("sn"), prompt: "waiting" }))));
  show("2", "withdraw behind it", await within(p.d.call("/v1/commands", post({ tag: "withdraw", session: "n-a", operation: op("wd"), prompt: "waiting" }))), "rows", p.j.rows.map(r => JSON.parse(String(r.body)).tag), tail());
  assert.equal(p.j.rows.length,0); p.stop();
});
await step("3 a session deleted elsewhere", async () => {
  for (const s of ["n-gone", "n-gone2"]) await api({ tag: "create", session: s, provider: "codex", operation: "c-" + s });
  const p = page();
  for (const s of ["n-gone"]) {
    await api({ tag: "trash", session: s, operation: op("t") });
    for (let i = 0; i < 100; i++) {
      const r = await summary(s);
      const e = await api({ tag: "erase", operation: op("erase"), sessions: [{ session: s, version: r?.trash_version, content: r?.trash_content }] }, "/v1/trash");
      if (e.gone?.length) break; assert(i < 99); await Bun.sleep(50);
    }
  }
  count = [];
  show("3", "message", await within(p.d.call("/v1/commands", post({ tag: "prompt", session: "n-gone", operation: "late", text: "late" })), 4000), "rows", p.j.rows.length, tail());
  show("3", "Discard of it", await within(p.d.close("n-gone", "late")), tail());
  show("3", "Create repeated", await within(p.d.call("/v1/commands", post({ tag: "create", session: "n-gone", provider: "codex", operation: "c-n-gone" })), 4000), tail());
  assert.equal(p.j.rows.length,0); p.stop();
});
