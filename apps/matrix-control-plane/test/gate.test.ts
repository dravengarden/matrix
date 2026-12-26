import { expect, spyOn, test } from "bun:test";
import { type GateSettings, handle } from "../src/gate";
import { MAX_REPORT_BYTES, type Report } from "../src/report";
import { accepted, MINUTE, type NodeKey, newKey, newReport, signed } from "./fixtures";

const key = newKey();

/** The gate with everything behind it, and a note of each step that costs something. */
class Gate {
  readonly steps: string[] = [];
  refuses = "";
  nodes: Record<string, string> = { "home-1": key.pinned };

  #limiter(name: string): GateSettings["NODE_LIMIT"] {
    return {
      limit: ({ key: of }) => {
        this.steps.push(`${name} ${of}`);
        if (this.refuses === "broken") return Promise.reject(new Error("broken"));
        return Promise.resolve({ success: this.refuses !== name });
      },
    };
  }

  async send(init: RequestInit, path = "/v1/report"): Promise<number> {
    this.steps.length = 0;
    const request = new Request(`https://control.example.com${path}`, init);
    if (!request.headers.has("content-length") && typeof init.body === "string") {
      request.headers.set("content-length", String(init.body.length));
    }
    request.headers.set("cf-connecting-ip", "192.0.2.1");
    const settings = {
      NODES: JSON.stringify(this.nodes),
      ADDRESS_LIMIT: this.#limiter("address"),
      NODE_LIMIT: this.#limiter("node"),
    };
    const verify = spyOn(crypto.subtle, "verify");
    try {
      const response = await handle(request, settings, (report: Report) => {
        this.steps.push(`object ${report.node}`);
        return Promise.resolve(accepted("healthy"));
      });
      if (verify.mock.calls.length > 0) this.steps.push("verified");
      return response.status;
    } finally {
      verify.mockRestore();
    }
  }
}

const fresh = (change: Partial<Report> = {}, by: NodeKey = key) =>
  signed(newReport("home-1", Date.now(), change), by);

function withHeaders(init: RequestInit, headers: Record<string, string>): RequestInit {
  return { ...init, headers: { ...Object.fromEntries(new Headers(init.headers)), ...headers } };
}

test("a good report passes each step", async () => {
  const gate = new Gate();
  expect(await gate.send(fresh())).toBe(200);
  expect(gate.steps).toEqual(["address 192.0.2.1", "node home-1", "object home-1", "verified"]);
});

test("cheap refusals come before the limits, the body and the signature", async () => {
  const gate = new Gate();
  const good = fresh();
  const signature = (text: string) => withHeaders(good, { "x-matrix-signature": text });
  const length = (text: string) => withHeaders(good, { "content-length": text });
  for (const [init, status, path] of [
    [good, 404, "/"],
    [{}, 405],
    [{ method: "POST", body: "{}" }, 401],
    [signature("A".repeat(85)), 401],
    [signature("A".repeat(87)), 401],
    [signature(`${"A".repeat(85)}=`), 401],
    [length("8193"), 413],
    [length("0"), 413],
    [length("+5"), 413],
    [length("1e2"), 413],
    [length("0x10"), 413],
  ] as const satisfies [RequestInit, number, string?][]) {
    expect(await gate.send(init, path)).toBe(status);
    expect(gate.steps).toEqual([]);
  }
});

test("a body that lies about its length is cut off, and an aborted one is a 400", async () => {
  const gate = new Gate();
  const log = spyOn(console, "error");
  let chunks = 0;
  let cancelled = false;
  const endless = new ReadableStream<Uint8Array>({
    pull(controller) {
      chunks++;
      controller.enqueue(new Uint8Array(400));
    },
    cancel() {
      cancelled = true;
    },
  });
  const headers = { "content-length": "10" };
  expect(await gate.send(withHeaders({ ...fresh(), body: endless }, headers))).toBe(413);
  expect(cancelled).toBe(true);
  expect(chunks).toBeLessThan(MAX_REPORT_BYTES / 400 + 4);
  const aborted = new ReadableStream<Uint8Array>({
    pull: (controller) => controller.error(new Error("gone")),
  });
  expect(await gate.send(withHeaders({ ...fresh(), body: aborted }, headers))).toBe(400);
  expect(gate.steps).toEqual(["address 192.0.2.1"]);
  expect(log).not.toHaveBeenCalled();
  log.mockRestore();
});

test("an old or impossible time does not reach the object or the limit of the node", async () => {
  const gate = new Gate();
  const old = Date.now() - 6 * MINUTE;
  for (const change of [{ sent_at_ms: old, seq: old }, { seq: 2 ** 52 }]) {
    expect(await gate.send(fresh(change))).toBe(409);
    expect(gate.steps).toEqual(["address 192.0.2.1", "verified"]);
  }
});

test("each limit refuses before the work that it protects", async () => {
  const gate = new Gate();
  gate.refuses = "address";
  expect(await gate.send(fresh())).toBe(429);
  expect(gate.steps).toEqual(["address 192.0.2.1"]);
  gate.refuses = "node";
  expect(await gate.send(fresh())).toBe(429);
  expect(gate.steps).toEqual(["address 192.0.2.1", "node home-1", "verified"]);
  // Nobody can use up the limit of a node without its key.
  expect(await gate.send(fresh({}, newKey()))).toBe(401);
  expect(gate.steps).toEqual(["address 192.0.2.1", "verified"]);
  gate.refuses = "broken";
  expect(await gate.send(fresh())).toBe(200);
});

test("a key that cannot be used is a 401 and one line in the log", async () => {
  const gate = new Gate();
  gate.nodes = { "home-1": `B${"A".repeat(86)}`, "home-2": key.pinned };
  const log = spyOn(console, "error").mockImplementation(() => undefined);
  expect(await gate.send(fresh())).toBe(401);
  expect(await gate.send(fresh())).toBe(401);
  expect(log.mock.calls).toEqual([['{"event":"unusable_key","node":"home-1"}']]);
  log.mockRestore();
  const other = signed(newReport("home-2", Date.now()), key);
  const load = spyOn(crypto.subtle, "importKey");
  expect(await gate.send(other)).toBe(200);
  expect(await gate.send(other)).toBe(200);
  expect(load.mock.calls.length).toBeLessThanOrEqual(1);
  load.mockRestore();
});
