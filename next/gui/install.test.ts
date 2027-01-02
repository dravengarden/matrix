import { expect, spyOn } from "bun:test";
import { test } from "./fixture/time.ts";
import { Attachments } from "./uploads.ts";

test("old line stays usable after sign-out, no automatic create or draft replay on return", async () => {
  const closed = spyOn(Attachments.prototype, "close");
  const originals = new Map<string, PropertyDescriptor | undefined>();
  const store = new Map<string, string>([["matrix:composer-draft:n-x", "typed"]]);
  let signed = false;
  const calls: string[] = [];
  const sent: string[] = [];
  class Socket {
    static current: Socket | undefined;
    constructor() {
      Socket.current = this;
    }
    onmessage: ((event: MessageEvent<string>) => void) | undefined;
    send(s: string) {
      sent.push(s);
    }
    close() {}
  }
  const operations: string[] = [];
  const fake = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const path = new URL(input instanceof Request ? input.url : input, "https://fixture.invalid")
      .pathname;
    calls.push(path);
    if (path === "/v1/watch")
      return new Response(
        new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(new TextEncoder().encode("{}\n"));
          },
        }),
      );
    if (path === "/v1/commands") {
      operations.push(typeof init?.body === "string" ? init.body : "");
      return Response.json({ tag: "listing", sessions: [] });
    }
    if (path === "/api/sync/dataset") return Response.json({ user_id: "u", dataset_id: "d" });
    if (path === "/v1/me")
      return signed
        ? Response.json({ person: "p", expires_ms: Date.now() + 100000 })
        : new Response(null, { status: 401 });
    return new Response(null, { status: 503 });
  };
  const target = new EventTarget();
  const globals = {
    fetch: fake,
    WebSocket: Socket,
    location: new URL("https://fixture.invalid"),
    document: { currentScript: { dataset: { old: "on" } } },
    dispatchEvent: target.dispatchEvent.bind(target),
    localStorage: {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, v: string) => store.set(key, v),
      removeItem: (key: string) => store.delete(key),
    },
  };
  for (const k of [
    ...Object.keys(globals),
    "matrixNewAccess",
    "matrixSteer",
    "navigator",
    "CowboyDeviceProof",
  ])
    originals.set(k, Object.getOwnPropertyDescriptor(globalThis, k));
  try {
    Object.assign(globalThis, globals);
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      value: { locks: { request: (_key: string, _wait: unknown, run: () => Promise<Response>) => run() } },
    });
    await import("./install.ts");
    await fetch("/api/sync/dataset");
    const ws = new WebSocket("wss://fixture.invalid/ws", ["one"]);
    try {
      const seen: string[] = [];
      ws.onmessage = (e: MessageEvent<string>) => seen.push(e.data);
      Socket.current?.onmessage?.(
        new MessageEvent("message", {
          data: JSON.stringify({ type: "sessions", sessions: [{ id: "sess-x" }] }),
        }),
      );
      Socket.current?.onmessage?.(
        new MessageEvent("message", { data: JSON.stringify({ type: "bootstrap_complete" }) }),
      );
      await new Promise((resolve) => setTimeout(resolve, 10));
      expect(calls).toContain("/v1/me");
      expect(closed).toHaveBeenCalled();
      expect(seen.join("")).toContain("sess-x");
      const text = JSON.stringify({ type: "submit", session_id: "sess-x", text: "n-not-an-id" });
      ws.send(text);
      ws.send(JSON.stringify({ type: "submit", session_id: "n-x", text: "typed" }));
      expect(sent).toEqual([text]);
      expect(
        (await fetch("/api/unknown", { method: "POST", body: '{"session_id":"n-x"}' })).ok,
      ).toBe(false);
      expect(calls).not.toContain("/api/unknown");
      const result = await fetch("/api/sessions", {
        method: "POST",
        headers: { "idempotency-key": "once" },
        body: JSON.stringify({ provider: "codex", initial_prompt: "first" }),
      });
      expect(result.ok).toBe(false);
      expect(Reflect.get(globalThis, "matrixNewAccess")).toBe("signed-out");
      expect([...store.values()].some((v) => v.includes("first"))).toBe(true);
      signed = true;
      expect(store.get("matrix:composer-draft:n-x")).toBe("typed");
      expect(calls).not.toContain("/api/sessions");
      expect(calls).not.toContain("/v1/commands");
    } finally {
      ws.close();
    }
    const again = new WebSocket("wss://fixture.invalid/ws", ["one"]);
    try {
      Socket.current?.onmessage?.(
        new MessageEvent("message", {
          data: JSON.stringify({ type: "sessions", sessions: [{ id: "sess-x" }] }),
        }),
      );
      Socket.current?.onmessage?.(
        new MessageEvent("message", { data: JSON.stringify({ type: "bootstrap_complete" }) }),
      );
      await new Promise((resolve) => setTimeout(resolve, 10));
      expect(Reflect.get(globalThis, "matrixNewAccess")).toBe("ready");
      expect(operations).toEqual([JSON.stringify({ tag: "list" })]);
      expect(store.get("matrix:composer-draft:n-x")).toBe("typed");
    } finally {
      again.close();
    }
  } finally {
    closed.mockRestore();
    for (const [k, v] of originals)
      if (v === undefined) Reflect.deleteProperty(globalThis, k);
      else Object.defineProperty(globalThis, k, v);
  }
});

test("an old challenge outage permits local opening only, a real refusal is final", async () => {
  const { socketProof } = await import("./proof.ts");
  for (const kind of ["auth", "network", "timeout", "gateway", "rejected"]) {
    const fail = async () => {
      throw Object.assign(new Error("fixture"), { cowboyFailureKind: kind });
    };
    const proof = socketProof(fail, () => true);
    const expected = ["network", "timeout", "gateway"].includes(kind) ? "offline" : "blocked";
    expect(await proof("wss://fixture.invalid/ws").catch(() => "blocked")).toBe(expected);
    expect(await proof("https://fixture.invalid/api/auth/status").catch(() => "blocked")).toBe(
      "blocked",
    );
    expect(
      await socketProof(fail, () => false)("wss://fixture.invalid/ws").catch(() => "blocked"),
    ).toBe("blocked");
  }
  expect(
    await socketProof(
      async () => "real",
      () => false,
    )("wss://fixture.invalid/ws"),
  ).toBe("real");
});
