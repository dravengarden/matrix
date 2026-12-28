import { test, expect } from "bun:test";
import { choices, choose, sender, updateSubscription } from "./push.ts";
test("no answer about push is a lost connection, not a missing function", async () => {
  expect(await sender(async () => new Response("", { status: 404 }))).toBeUndefined();
  for (const status of [401, 502, 503])
    expect(await sender(async () => new Response("", { status }))).toBe("away");
  expect(await sender(() => Promise.reject(new TypeError("offline")))).toBe("away");
  expect(await sender(async () => new Response("<html>"))).toBe("away");
});
test("push needs a service offer and a matching receipt, with no retry after a cut", async () => {
  const writes: unknown[] = [];
  const sub = { endpoint: "https://push.invalid/example", keys: { auth: "one", p256dh: "two" } };
  expect(await sender(async () => new Response("", { status: 404 }))).toBeUndefined();
  const ok = await updateSubscription(
    async (path, init) => {
      expect(path).toBe("/v1/push");
      writes.push(JSON.parse(typeof init.body === "string" ? init.body : ""));
      throw new Error("cut");
    },
    "subscribe",
    sub,
    "operation",
  );
  expect(ok).toBe(false);
  expect(writes).toEqual([{ ...sub, tag: "subscribe", operation: "operation" }]);
  expect(
    await updateSubscription(
      async () => Response.json({ tag: "stored", operation: "other" }),
      "remove",
      sub,
      "op",
    ),
  ).toBe(false);
  expect(
    await updateSubscription(
      async (_, init) => {
        expect(JSON.parse(typeof init.body === "string" ? init.body : "")).toEqual({
          endpoint: sub.endpoint,
          tag: "remove",
          operation: "op",
        });
        return Response.json({ tag: "stored", operation: "op" });
      },
      "remove",
      sub,
      "op",
    ),
  ).toBe(true);
});

test("a browser chooses its kinds, and only a receipt confirms them", async () => {
  const endpoint = "https://push.invalid/example";
  const all = { input: true, error: true, completed: true };
  // An earlier service knows no choices.
  expect(await choices(async () => new Response("", { status: 400 }), endpoint)).toBeUndefined();
  expect(
    await choices(async () => Response.json({ tag: "chosen", choices: all }), endpoint),
  ).toEqual(all);
  const asked: Record<string, unknown>[] = [];
  const answer = (replies: ((body: Record<string, unknown>) => Response)[]) =>
    choose(
      async (_, init) => {
        const body: Record<string, unknown> = JSON.parse(String(init.body));
        asked.push(body);
        return replies.shift()?.(body) ?? new Response("", { status: 502 });
      },
      endpoint,
      { ...all, completed: false },
    );
  const stored = (body: Record<string, unknown>) =>
    Response.json({ tag: "stored", operation: body["operation"] });
  expect(await answer([() => new Response("", { status: 502 }), stored])).toBe(true);
  expect(asked[1]).toEqual(asked[0]);
  expect(asked[0]).toMatchObject({ tag: "choose", endpoint, choices: { completed: false } });
  expect(await answer([])).toBe(false);
});
