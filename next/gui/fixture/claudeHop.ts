// Driven only by service/tests/claude_safety_tests in an isolated staged build.
import { strict as assert } from "node:assert";
import { Matrix } from "../line.ts";
import { Service } from "../service.ts";
import { fingerprint, pressed } from "../resubmit.ts";
import { submitKey } from "../reviewSubmit.ts";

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
const service = new Service(async (path, init) => {
  const body = String(init.body);
  if (JSON.parse(body).tag === "prompt") {
    posts.push(body);
    if (posts.length === 1) throw new Error("first copy delayed");
    assert.equal(path, "/v1/commands/retry");
  }
  return forward(path, init);
});
const values = new Map<string, string>();
const storage = {
  getItem: (k: string) => values.get(k) ?? null,
  setItem: (k: string, v: string) => { values.set(k, v); },
};
const line = new Matrix(service, storage, 5);
line.retry = { storage, locked: async (_key, run) => run(), unchanged: async () => "row" };
let confirmed = false;
await line.connect(m => { if (JSON.stringify(m["confirmed"]) === '["one"]') confirmed = true; });
assert.equal((await service.command({ tag: "history", session })).tag, "ok");
const press = pressed(session);
assert(press, "Claude history did not supply a retry fence");
const part = "matrix.send-proof." + submitKey(session, operation);
storage.setItem(part + "press", JSON.stringify({ ...press, dataset: "fixture", row: "row" }));
storage.setItem(part + "post", JSON.stringify({ digest: await fingerprint({ tag: "prompt", operation, session, text }) }));
await line.receive({ type: "submit", session_id: session, cmid: operation, text });
for (let i = 0; i < 200 && !confirmed; i++) await Bun.sleep(10);
line.close();
assert(confirmed);
assert.equal(posts.length, 2);
assert.equal(posts[0], posts[1]);
for (const body of posts) {
  const reply = await forward("/v1/commands", { method: "POST", headers: { "content-type": "application/json" }, body });
  assert.equal(reply.status, 200);
  assert.equal((await reply.json()).operation, operation);
}
