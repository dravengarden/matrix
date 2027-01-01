import { fieldAt, readObject, textBody } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { delivery } from "./delivery.ts";
import { handoff } from "./handoff.ts";
import { reload } from "./reload.ts";
import { forkTarget } from "./forkTarget.ts";
const target = { worker_epoch: "w", turn_id: "t" };
import { Service, type Answer, type Call } from "./service.ts";
import {
  record,
  decodeSummary,
  decodeResponse,
  Refusal,
  type T_SteerState,
  type T_RecordPage,
} from "../crates/service/contract.generated.ts";
function checked<T>(x: T | Refusal): T {
  if (x instanceof Refusal) throw new Error(x.rule);
  return x;
}
const summary = {
  session: "n-a",
  title: "Session",
  provider: "codex",
  created_ms: 1,
  changed_ms: 2,
  last: 0,
  activity: "busy",
  approvals: 0,
  questions: 0,
  queued: 0,
  start: { tag: "ready" },
};
const row = checked(decodeSummary({ ...summary, steer: { prompt: "p", target } }));
const post = (b: unknown) => new Request("https://x/", { method: "POST", body: JSON.stringify(b) });
const body = {
  target,
  delivery: "current_turn",
  operation: "op",
  text: "x",
  content: [{ type: "text", text: "x" }],
};
const svc = (answer: Answer, log: unknown[] = []) => {
  const service = new Service(async () => {
    throw new Error("unexpected network");
  });
  service.command = async (q) => {
    log.push(q);
    return answer;
  };
  return service;
};
test("delivery states", async () => {
  const sent: unknown[] = [];
  const j = async (r: Response) : Promise<unknown> => await r.json();
  expect(
    await j(await delivery(svc({ tag: "unknown" }, sent), row, "prompt", undefined, post(body), new Set())),
  ).toEqual({ status: "unknown" });
  expect(
    await j(await delivery(svc({ tag: "signed_out" }, sent), row, "prompt", undefined, post(body), new Set())),
  ).toEqual({ status: "unknown" });
  expect(sent.length).toBe(2);
  for (const bad of [
    { target: { worker_epoch: "w", turn_id: "old" } },
    { delivery: "next_checkpoint" },
    { consume_source: { kind: "draft", id: "d" } },
    { content: [{ type: "image" }] },
    { content: [{ type: "text", text: "y" }] },
  ]) {
    const n = sent.length;
    const r: unknown = await j(
      await delivery(
        svc({ tag: "unknown" }, sent),
        row,
        "prompt",
        undefined,
        post({ ...body, ...bad }),
        new Set(),
      ),
    );
    expect(fieldAt(r, "status")).toBe("not_delivered");
    expect(sent.length).toBe(n);
  }
  // wrap only: the steer way must not run
  const w = checked(decodeSummary({ ...summary, wrap: target }));
  expect(
    fieldAt(await j(await delivery(svc({ tag: "unknown" }, sent), w, "prompt", undefined, post(body), new Set())), "status"),
  ).toBe("not_delivered");
  const look = (state?: T_SteerState) =>
    svc({
      tag: "ok",
      response: checked(
        decodeResponse({
          tag: "lookup_result",
          operation: "op",
          record: {
            tag: "record",
            summary,
            items: (state != null)
              ? [
                  {
                    prompt: "p",
                    text: "original",
                    state: { tag: "running" },
                    steers: [{ operation: "op", text: "x", state }],
                  },
                ]
              : [],
          },
        }),
      ),
    });
  for (const [s, e] of [
    ["taken", "injected"],
    ["unclear", "unknown"],
    ["sending", "pending"],
    ["waiting", "pending"],
    ["not_delivered", "not_delivered"],
    [undefined, "unknown"],
  ] as const)
    expect(fieldAt(await j(await delivery(look(s), row, "delivery", "op", post({}), new Set())), "status")).toBe(e);
});
test("handoff refusals send nothing", async () => {
  const seen: unknown[] = [];
  const call: Call = async (_p, i) => {
    seen.push(readObject(i.body));
    return new Response("", { status: 503 });
  };
  for (const b of [
    { revision: 1, operation: "o", text: "x", consume_queued_id: "q" },
    { revision: 1, operation: "o", text: "x", content: [{ type: "image" }] },
    { revision: 1, operation: "o" },
  ]) {
    const r = await handoff(call, "n-a", "context/send", post(b));
    expect(r.status).toBe(409);
  }
  expect(seen.length).toBe(0);
  const send = () => post({ revision: 1, operation: "o", text: "x" });
  expect((await handoff(call, "n-a", "context/send", send())).status).toBe(503);
  expect(seen).toHaveLength(1);
  const cut: Call = async () => {
    throw new TypeError("network");
  };
  expect((await handoff(cut, "n-a", "context/send", send())).status).toBe(503);
});
test("reload never stops twice and never reloads over a queue", async () => {
  const log: unknown[] = [];
  let n = 0;
  const hist = async (): Promise<T_RecordPage> => ({
    tag: "record",
    summary: checked(decodeSummary({ ...summary, queued: Boolean(n++) === true ? 1 : 0 })),
    items: [],
  });
  const service = new Service(async (_, init) => {
    const q: unknown = readObject(init.body);
    if (!record(q)) throw new Error("bad request");
    log.push(textBody(q["tag"]));
    return Response.json({ tag: "accepted", session: q["session"], operation: q["operation"] });
  });
  expect((await reload(service, "n-a", true, "p", hist)).status).toBe(409);
  expect(log).toEqual(["stop"]);
  const l2: unknown[] = [];
  expect((await reload(svc({ tag: "unknown" }, l2), "n-a", false, undefined, hist)).status).toBe(
    503,
  );
  expect(l2).toHaveLength(1);
});
test("fork target keys", () => {
  for (const b of [
    { mode: "agent" },
    { config: { mode: "agent" } },
    { overrides: { permission: "x" } },
    { copy_workspace: true },
    { include_uncommitted: true },
    { source: "n-b" },
  ])
    expect(forkTarget(b, true)).toBe(false);
});

test("active reload requires confirmation and the matching Stop receipt", async () => {
  const log: unknown[] = [];
  let wrong = true;
  const service = new Service(async (_, init) => {
    const q: unknown = readObject(init.body);
    if (!record(q)) throw new Error("bad request");
    log.push([q["tag"], q["prompt"]]);
    return Response.json({ tag: q["tag"] === "stop" ? "accepted" : "stored",
      session: q["session"], operation: wrong ? "other" : q["operation"] });
  });
  const run = (confirmed: boolean) => reload(service, "n-a", confirmed, "p", async () => ({
    tag: "record", summary: checked(decodeSummary({ ...summary, queued: 0, activity: "idle" })), items: [],
  }));
  expect(await (await run(false)).text()).toBe("session has an active turn; confirm reload to stop it before retrying");
  expect(log).toEqual([]);
  expect((await run(true)).status).toBe(409);
  expect(log).toEqual([["stop", "p"]]);
  wrong = false;
  expect((await run(true)).status).toBe(202);
  expect(log.slice(1)).toEqual([["stop", "p"], ["hibernate", undefined]]);
});
