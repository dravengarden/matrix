import { fieldAt, readObject } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { logout } from "./address.ts";
import { choices, choose, presence, sender, Subscription, updateSubscription } from "./push.ts";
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
        const body: Record<string, unknown> = readObject(init.body);
        asked.push(body);
        return replies.shift()?.(body) ?? new Response("", { status: 502 });
      },
      endpoint,
      { ...all, completed: false },
    );
  const observed = () => Response.json({ tag: "chosen", choices: { ...all, completed: false } });
  expect(await answer([() => new Response("", { status: 502 }), observed])).toBe(true);
  expect(asked[1]).toEqual({ tag: "chosen", endpoint });
  expect(asked[0]).toMatchObject({ tag: "choose", endpoint, choices: { completed: false } });
  expect(await answer([])).toBe(false);
});

// A device with one address. `answers` is how it treats the question for it.
function device(answers: () => Promise<unknown>) {
  const kept = new Map<string, string>();
  const before = ["navigator", "localStorage"].map(
    (name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)] as const);
  const set = (name: string, value: unknown) => Object.defineProperty(globalThis, name, { configurable: true, value });
  set("localStorage", {
    getItem: (key: string) => kept.get(key) ?? null,
    setItem: (key: string, value: string) => void kept.set(key, value),
    removeItem: (key: string) => void kept.delete(key),
  });
  set("navigator", {
    serviceWorker: { getRegistration: async () => ({ pushManager: { getSubscription: answers } }) },
  });
  return { kept, restore: () => {
    for (const [name, was] of before)
      if (was === undefined) Reflect.deleteProperty(globalThis, name);
      else Object.defineProperty(globalThis, name, was);
  } };
}
const ADDRESS = "https://push.invalid/device";
const waitingFor = { clear: async () => undefined };
const request = () => new Request("https://example.test/api/auth/logout", { method: "POST", body: "{}" });

test("a sign-out names the address it knows and never waits for the browser", async () => {
  // WebKit left this question open for ever.
  const { kept, restore } = device(() => new Promise(() => undefined));
  try {
    kept.set("matrix.push.address", ADDRESS);
    kept.set("matrix.push.wanted", "1");
    const sent: [string, unknown][] = [];
    const network = async (path: string, init: RequestInit) => {
      sent.push([path, readObject(init.body)]);
      return new Response(null, { status: 204 });
    };
    let out = 0;
    const reply = await logout(network, request(), false, new Subscription(network), waitingFor, () => { out++; }, () => false);
    expect(reply.ok).toBe(true);
    expect(out).toBe(1);
    expect(sent).toMatchObject([["/auth/sign-out", { tag: "remove", endpoint: ADDRESS }]]);
    // The browser still owes its part.
    expect([...kept]).toEqual([["matrix.push.leaving", ""]]);
  } finally { restore(); }
  // The next start finds a browser that answers.
  let gone = 0;
  const next = device(async () => ({ unsubscribe: async () => ++gone > 0 }));
  try {
    next.kept.set("matrix.push.leaving", "");
    await new Subscription(async () => { throw new Error("nothing to tell"); }).finishLeaving();
    expect(gone).toBe(1);
    expect(next.kept.size).toBe(0);
  } finally { next.restore(); }
});

test("an unconfirmed sign-out leaves the notices as they were", async () => {
  let gone = 0;
  const { kept, restore } = device(async () => ({ unsubscribe: async () => ++gone > 0 }));
  try {
    kept.set("matrix.push.address", ADDRESS);
    kept.set("matrix.push.wanted", "1");
    const network = async () => new Response(null, { status: 503 });
    const reply = await logout(network, request(), false, new Subscription(network), waitingFor, () => { throw new Error("out"); }, () => false);
    expect(reply.status).toBe(503);
    expect(gone).toBe(0);
    expect([...kept.keys()]).toEqual(["matrix.push.address", "matrix.push.wanted"]);
  } finally { restore(); }
});

test("an address the service was not told of goes in the browser and with the next sign-in", async () => {
  let sub: unknown = { unsubscribe: async () => { sub = null; return true; } };
  const { kept, restore } = device(async () => sub);
  try {
    kept.set("matrix.push.address", ADDRESS);
    const told: unknown[] = [];
    let signedIn = false;
    const notices = new Subscription(async (_, init) => {
      if (!signedIn) return new Response(null, { status: 401 });
      const body: unknown = readObject(init.body);
      told.push(body);
      return Response.json({ tag: "stored", operation: fieldAt(body,"operation") });
    });
    notices.signedOut(false);
    await sleep(5);
    expect(sub).toBeNull();
    expect([...kept]).toEqual([["matrix.push.leaving", ADDRESS]]);
    signedIn = true;
    await notices.finishLeaving();
    expect(told).toMatchObject([{ tag: "remove", endpoint: ADDRESS }]);
    expect(kept.size).toBe(0);
  } finally { restore(); }
});

test("attention renews the visible session and releases just the device on blur", async () => {
  const calls: unknown[] = [];
  const request = (method:string, body:unknown) => presence(async (url, init) => {
    calls.push([url, init.method, init.keepalive, readObject(init.body)]);
    return new Response(null, {status:204});
  }, new Request("https://example.test/api/notifications/presence", {method, body:JSON.stringify(body)}));
  const here = {device_id:"phone",session_id:"n-a"}, away = {device_id:"phone"};
  expect((await request("PUT", here)).status).toBe(204);
  expect((await request("DELETE", away)).status).toBe(204);
  expect((await request("PUT", away)).status).toBe(400);
  expect((await request("DELETE", here)).status).toBe(400);
  expect(calls).toEqual([here,away].map(body => ["/v1/push/presence","POST",true,body]));
});
