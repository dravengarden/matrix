// Driven only by service/tests/claude_safety_tests in an isolated staged build.
import { strict as assert } from "node:assert";
import { Matrix } from "../line.ts";
import { Service } from "../service.ts";
import { Delivery, ledger } from "../dispatch.ts";
import { Memory,locks } from "./journal.ts";

const origin = process.argv[2];
assert(origin && /^http:\/\/127\.0\.0\.1:\d+$/u.test(origin));
const session = "n-a";
const operation = "one";
const text = "ordinary message";
const posts: string[] = [];
const forward = (path: string, init: RequestInit) => {
  const headers = new Headers(init.headers);
  headers.set("cookie", "__Host-session=synthetic");
  return fetch(origin + path, { ...init, headers, redirect: "error" });
};
const mark = ledger(await forward("/v1/commands", {method:"POST", headers:{"content-type":"application/json"},body:JSON.stringify({tag:"history",session})}));
assert(mark);
const delivery = new Delivery("reader",mark,new Memory(),async (path, init) => {
  const body = String(init.body);
  if (JSON.parse(body).tag === "prompt") {
    posts.push(body);
    if (posts.length === 1) throw new Error("first copy delayed");
    assert.equal(new Headers(init.headers).get("matrix-ledger"),mark);
    if (posts.length === 2) {
      assert.equal((await forward(path,init)).status,200);
      throw new Error("lost receipt");
    }
    assert.equal(path, "/v1/commands");
  }
  return forward(path, init);
},()=>true,assert.fail,locks());
const service = new Service((path,init)=>delivery.call(path,init));
const values = new Map<string, string>();
const storage = {
  getItem: (k: string) => values.get(k) ?? null,
  setItem: (k: string, v: string) => { values.set(k, v); },
};
const line = new Matrix(service, storage, 5);
let confirmed = false;
await line.connect(m => { if (JSON.stringify(m["confirmed"]) === '["one"]') confirmed = true; });
assert.equal((await service.command({ tag: "history", session })).tag, "ok");
await line.receive({ type: "submit", session_id: session, cmid: operation, text });
for (let i = 0; i < 200 && !confirmed; i++) await Bun.sleep(10);
line.close();
assert(confirmed);
assert.equal(posts.length, 3);
assert.equal(new Set(posts).size, 1);
for (const body of posts) {
  const reply = await forward("/v1/commands", { method: "POST", headers: { "content-type": "application/json" }, body });
  assert.equal(reply.status, 200);
  assert.equal((await reply.json()).operation, operation);
}
