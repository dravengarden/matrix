import { required } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { test } from "./fixture/time.ts";
import { type Ask, rest, untilOffered } from "./offers.ts";

const list = { accounts: [] };
const asking = (more: Partial<Ask> = {}): { ask: Ask; pauses: number[]; end: AbortController } => {
  const pauses: number[] = [];
  const end = new AbortController();
  return {
    pauses, end,
    ask: { end: end.signal, limit: 1000, ends: (reply) => reply.status === 401,
      pause: async (ms) => { pauses.push(ms); }, ...more },
  };
};

test("a refusal, a cut, half a body and a page of the edge are asked again with growing pauses", async () => {
  const answers: (() => Response)[] = [
    () => new Response("starting", { status: 503 }),
    () => new Response("<html>", { status: 502 }),
    () => { throw new Error("cut"); },
    () => new Response("<html>"),
    () => Response.json([]),
    () => new Response('{"accounts":['),
    () => Response.json(list),
  ];
  const { ask, pauses } = asking();
  let asked = 0;
  const good = await untilOffered(async () => required(answers[asked++])(), ask);
  expect(good?.list).toEqual(list);
  expect(asked).toBe(7);
  expect(pauses).toEqual([500, 1000, 2000, 4000, 8000, 15000]);
});

test("an attempt without an answer ends and the next one has more time", async () => {
  const limits: number[] = [];
  const { ask } = asking({ limit: 5, began: (ms) => { limits.push(ms); } });
  let asked = 0;
  const good = await untilOffered((signal) => ++asked === 3 ? Promise.resolve(Response.json(list)) :
    new Promise((_, no) => { signal.addEventListener("abort", () => no(signal.reason)); }), ask);
  expect(good?.list).toEqual(list);
  expect(limits).toEqual([5, 505, 10, 1010, 20]);
});

test("a sign-out and the end of the line stop the asking", async () => {
  const signed = asking();
  let asked = 0;
  expect(await untilOffered(async () => { asked++; return new Response(null, { status: 401 }); }, signed.ask)).toBeUndefined();
  expect(asked).toBe(1);
  const line = asking({ pause: rest });
  setTimeout(() => line.end.abort(), 5);
  expect(await untilOffered(async () => { asked++; return new Response(null, { status: 503 }); }, line.ask)).toBeUndefined();
  expect(asked).toBe(2);
});
