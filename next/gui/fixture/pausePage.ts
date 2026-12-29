// The host fixture supplies the synthetic person and a loopback service.
import { Matrix } from "../line.ts";
import { Service } from "../service.ts";
import { strict as assert } from "node:assert";
import { record } from "../../crates/service/contract.generated.ts";

const addr = process.argv[2];
assert(addr && /^127\.0\.0\.1:\d+$/u.test(addr));

const session = "n-a";
const busy = Promise.withResolvers<void>();
let injected = false;
let pauses = 0;
const page = new Matrix(new Service(async (path, init) => {
  assert(typeof init.body === "string");
  const q: unknown = JSON.parse(init.body);
  assert(record(q));
  if (q["tag"] === "pause" && q["paused"]) pauses++;
  if (q["tag"] === "pause" && !q["paused"] && !injected) {
    injected = true;
    busy.resolve();
    return Response.json({tag:"error", field:"session", value:session,
      rule:"not accepted: session busy, retry with the same operation ID"}, {status:409});
  }
  const headers = new Headers(init.headers);
  headers.set("host", "service.invalid");
  headers.set("origin", "https://service.invalid");
  headers.set("cookie", "__Host-session=synthetic");
  const reply = await fetch("http://" + addr + path, { ...init, headers, redirect: "error" });
  assert.equal(reply.status, 200, await reply.clone().text());
  return reply;
}));
await page.connect(() => {}, {queue_control:true});
await page.changed(session);
const press = (paused: boolean) => page.receive({type:"set_paused", session_id:session, paused});
const resume = press(false);
await Promise.race([busy.promise, resume]);
assert(injected);
await press(true);
await resume;
assert.equal(pauses, 1);
page.close();
