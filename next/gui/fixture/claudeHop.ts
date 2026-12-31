import { readObject, textBody } from "./inspect.ts";
// Driven only by service/tests/claude_safety_tests against a scripted Machine.
import { strict as assert } from "node:assert";
import { Matrix } from "../line.ts";
import { Service } from "../service.ts";
import { Delivery, ledger } from "../dispatch.ts";
import { SideQuestions } from "../side.ts";
import { Memory,locks } from "./journal.ts";

const origin = process.argv[2];
assert((origin != null && origin !== "") && /^http:\/\/127\.0\.0\.1:\d+$/u.test(origin));
const session = "n-a";
const operation = "page";
const text = "ordinary message";
const posts: string[] = [];
const asked: string[] = [];
const forward = (path: string, init: RequestInit) => {
  const headers = new Headers(init.headers);
  headers.set("cookie", "__Host-session=fake");
  headers.set("host", "service.test");
  headers.set("origin", "https://service.test");
  return fetch(`${origin}/accounts/fixture${path}`, { ...init, headers, redirect: "error" });
};
const mark = ledger(await forward("/v1/commands", {method:"POST", headers:{"content-type":"application/json"},body:JSON.stringify({tag:"history",session})}));
assert((mark != null && mark !== ""));
const delivery = new Delivery("reader",mark,new Memory(),async (path, init) => {
  const body = textBody(init.body);
  if (path.startsWith("/v1/side")) {
    asked.push(path);
    if (path === "/v1/side") throw new Error("lost answer");
    return Response.json(asked.length === 1 ? { state: "ready", worker: "w" } :
      { state: "unclear", operation: "side", question: "Why?" }, { headers: { "matrix-ledger": mark } });
  }
  if (readObject(body)["tag"] === "prompt") {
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
await line.connect(m => { if (JSON.stringify(m["confirmed"]) === `["${operation}"]`) confirmed = true; });
assert.equal((await service.command({ tag: "history", session })).tag, "ok");
await line.receive({ type: "submit", session_id: session, cmid: operation, text });
for (let i = 0; i < 1000 && !confirmed; i++) await Bun.sleep(10);
line.close();
// One number and the same bytes in every copy.
assert.equal(new Set(posts).size, 1);
assert(confirmed);
assert.equal(posts.length, 3);
const [body] = posts;
assert((body != null && body !== ""));
assert.equal(readObject(body)["operation"], operation);

// A side question goes through the same sender. Its lost answer permits a read.
const side = new SideQuestions((path,init) => delivery.call(path,init));
side.reset(true, () => true);
await side.probe(session, () => {});
const events: unknown[] = [];
// A sender that repeats it never settles, so look after a fixed time.
void side.ask(session, { request_id: "side", conversation_id: "c", question: "Why?" }, m => events.push(m)).catch(error => globalThis.reportError(error));
await Bun.sleep(2500);
side.reset(false);
assert.deepEqual(asked, ["/v1/side/read", "/v1/side", "/v1/side/read"]);
assert.equal(events.length, 1);
// The test sends this body again as the late copies.
await Bun.write(Bun.stdout, body);
process.exit(0);
