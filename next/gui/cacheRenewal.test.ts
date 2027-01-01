import { expect, test } from "bun:test";
import { cachePath, sessionCache } from "./cacheRenewal.ts";

const ask = async (path: string, init: RequestInit, reply: unknown, status = 200) => {
  const sent: [string, unknown][] = [];
  const url = new URL(path, "https://fixture.invalid");
  const match = cachePath.exec(url.pathname);
  const answer = await sessionCache(new Request(url, init), match?.[1] ?? "", match?.[2] ?? "", async (target, init) => {
    sent.push([target, typeof init.body === "string" ? JSON.parse(init.body) : undefined]);
    return Response.json(reply, { status });
  });
  return { answer, sent };
};

test("one service read answers both views of a session's cache", async () => {
  const view = { metrics: { session_id: "n-a" }, renewal: { due: true } };
  const metrics = await ask("/api/sessions/n-a/cache-metrics?limit=5", {}, view);
  expect(await metrics.answer.json()).toEqual(view.metrics);
  expect(metrics.sent).toEqual([["/v1/cache", { session: "n-a", limit: 5 }]]);
  const renewal = await ask("/api/sessions/n-a/context-rollover", {}, view);
  expect(await renewal.answer.json()).toEqual(view.renewal);
  expect((await ask("/api/sessions/n-a/cache-metrics", {}, null, 404)).answer.status).toBe(404);
});

test("the switch of a session goes on, off and back to the settings, and nothing else", async () => {
  for (const enabled of [true, false, null]) {
    const { answer, sent } = await ask("/api/sessions/n-a/context-rollover", { method: "PUT", body: JSON.stringify({ enabled }) }, { due: false });
    expect(await answer.json()).toEqual({ due: false });
    expect(sent).toEqual([["/v1/cache/choice", { session: "n-a", enabled }]]);
  }
  const wrong = await ask("/api/sessions/n-a/context-rollover", { method: "PUT", body: "{}" }, {});
  expect([wrong.answer.status, wrong.sent.length]).toEqual([422, 0]);
  expect((await ask("/api/sessions/n-a/cache-metrics", { method: "DELETE" }, {})).answer.status).toBe(405);
  expect(cachePath.test("/api/sessions/sess-a/cache-metrics")).toBe(false);
});
