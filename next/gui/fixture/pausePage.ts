import { readObject } from "./inspect.ts";
import { isTruthy } from "../truth.ts";
// The host fixture supplies the synthetic person and a loopback service.
import { Matrix } from "../line.ts";
import { Service } from "../service.ts";
import { strict as assert } from "node:assert";
import { record } from "../../crates/service/contract.generated.ts";

const addr = process.argv[2];
assert((addr != null && addr !== "") && /^127\.0\.0\.1:\d+$/u.test(addr));

async function send(path: string, init: RequestInit): Promise<Response> {
  const headers = new Headers(init.headers);
  headers.set("host", "service.invalid");
  headers.set("origin", "https://service.invalid");
  headers.set("cookie", "__Host-session=synthetic");
  return fetch("http://" + addr + path, { ...init, headers, redirect: "error" });
}

const session = "n-a";
const busy = Promise.withResolvers<void>();
let injected = false;
let pauses = 0;
const page = new Matrix(new Service(async (path, init) => {
  assert(typeof init.body === "string");
  const q: unknown = readObject(init.body);
  assert(record(q));
  if (q["tag"] === "pause" && isTruthy(q["paused"])) pauses++;
  if (q["tag"] === "pause" && !isTruthy(q["paused"]) && !injected) {
    injected = true;
    busy.resolve();
    return Response.json({tag:"error", field:"session", value:session,
      rule:"not accepted: session busy, retry with the same operation ID"}, {status:409});
  }
  const reply = await send(path, init);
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

// Two independent adapters on the same real service. Hold the request
// before service admission, let the other page re-pause, then deliver it.
const late = Promise.withResolvers<void>();
const arrived = Promise.withResolvers<void>();
const notices: unknown[] = [];
let refused = false;
const tab = async () => {
  const line = new Matrix(new Service(async (path, init) => {
    const q: unknown = readObject(init.body);
    assert(record(q));
    if (q["tag"] === "pause" && !isTruthy(q["paused"])) {
      arrived.resolve();
      await late.promise;
    }
    const response = await send(path, init);
    if (q["tag"] === "pause" && !isTruthy(q["paused"]))
      refused = response.status === 409 && (await response.clone().text()).includes("paused again");
    return response;
  }));
  await line.connect(message => notices.push(message), {queue_control:true});
  await line.changed(session);
  return line;
};
const first = await tab(), other = await tab();
const pending = first.receive({type:"set_paused",session_id:session,paused:false});
await Promise.race([pending,arrived.promise]);
await other.receive({type:"set_paused",session_id:session,paused:true});
notices.length = 0;
late.resolve();
await pending;
assert(refused);
assert.match(JSON.stringify(notices), /paused again/);
assert.match(JSON.stringify(notices), /"paused":true/);
first.close();
other.close();
