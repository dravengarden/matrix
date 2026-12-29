// The host fixture supplies the synthetic person and a loopback service.
import { Matrix } from "../../../../gui/line.ts";
import { Service } from "../../../../gui/service.ts";
import assert from "node:assert/strict";

const session = "n-a";
const busy = Promise.withResolvers<void>();
let injected = false;
let pauses = 0;
const page = new Matrix(new Service(async (path, init) => {
  const q = JSON.parse(String(init.body));
  if (q.tag === "pause" && q.paused) pauses++;
  if (q.tag === "pause" && !q.paused && !injected) {
    injected = true;
    busy.resolve();
    return Response.json({tag:"error", field:"session", value:session,
      rule:"not accepted: session busy, retry with the same operation ID"}, {status:409});
  }
  const headers = new Headers(init.headers);
  headers.set("host", "service.invalid");
  headers.set("origin", "https://service.invalid");
  headers.set("cookie", "__Host-session=synthetic");
  const reply = await fetch("http://" + process.argv[2] + path, {...init, headers});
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
