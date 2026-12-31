import { readObject, textBody, required } from "./inspect.ts";
import { isTruthy } from "../truth.ts";
// The host fixture owns the loopback address, synthetic person and fake worker.
import assert from "node:assert/strict";
import { Delivery, ledger } from "../dispatch.ts";
import { Matrix } from "../line.ts";
import { Service, type Call } from "../service.ts";
import { Memory, locks } from "./journal.ts";

const session = "n-a";
const send: Call = async (path, init) => {
  const headers = new Headers(init.headers);
  headers.set("host", "service.invalid");
  headers.set("origin", "https://service.invalid");
  headers.set("cookie", "__Host-session=synthetic");
  return fetch("http://" + process.argv[2] + path, { ...init, headers });
};
const mark = ledger(
  await send("/v1/commands", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ tag: "history", session }),
  }),
);
assert((mark != null && mark !== ""));
const journal = new Memory(),
  lock = locks(),
  errors: string[] = [],
  writes: string[] = [];
const cut = Promise.withResolvers<void>(),
  recover = Promise.withResolvers<void>();
let first = true,
  acknowledged: string | null = null;
const wire: Call = async (path, init) => {
  const q = readObject(init.body);
  if (q["tag"] !== "pause") return send(path, init);
  if (isTruthy(q["paused"]) && first) {
    first = false;
    cut.resolve();
    throw Error("cut before Pause");
  }
  writes.push(isTruthy(q["paused"]) ? "hold" : textBody(q["pause_mark"]));
  const response = await send(path, init);
  if (isTruthy(q["paused"])) acknowledged = response.headers.get("matrix-pause-mark");
  return response;
};
async function open() {
  const delivery = new Delivery(
    "test",
    required(mark),
    journal,
    wire,
    () => true,
    (t) => errors.push(t),
    lock,
    () => recover.promise,
  );
  const line = new Matrix(new Service((p, i) => delivery.call(p, i)));
  delivery.resends.session = id => line.sessionProvider(id);
  line.ledger = () => mark;
  await line.connect(
    (m) => {
      if (m["type"] === "error") errors.push(String(m["message"]));
    },
    { queue_control: true },
  );
  await line.changed(session);
  return line;
}
const a = await open(),
  b = await open();
const press = (line: Matrix, paused: boolean) =>
  line.receive({ type: "set_paused", session_id: session, paused });
const hold = press(a, true);
await cut.promise;
const release = press(b, false);
await Bun.sleep(100);
assert.deepEqual(writes, []);
recover.resolve();
await Promise.all([hold, release]);
a.close();
b.close();
assert(isTruthy(acknowledged));
assert.deepEqual(writes, ["hold", acknowledged]);
assert.deepEqual(errors, []);
assert.deepEqual(journal.rows, []);
