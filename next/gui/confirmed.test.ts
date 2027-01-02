import { expect, spyOn, test } from "bun:test";
import { record } from "../crates/service/contract.generated.ts";
import { Delivery } from "./dispatch.ts";

test("the sender takes up what waits on every line, whichever of sign-in and offers answers first", async () => {
  const resumed = spyOn(Delivery.prototype, "resume").mockResolvedValue(undefined);
  const store = new Map<string, string>();
  const target = new EventTarget();
  let start: () => void = () => undefined;
  let slow = "";
  let down = false;
  const network = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const path = new URL(input instanceof Request ? input.url : input, "https://fixture.invalid").pathname;
    await new Promise(resolve => setTimeout(resolve, path === slow ? 40 : 5));
    init?.signal?.throwIfAborted();
    if (down) return new Response(null, { status: 502 });
    const answer = (body: unknown) => Response.json(body, { headers: { "matrix-ledger": "a".repeat(24) } });
    if (path === "/v1/me") return answer({ person: "p", expires_ms: Date.now() + 1_000_000 });
    if (path === "/v1/projects") return answer({ accounts: [], projects: [] });
    if (path === "/v1/folders") return answer({ revision: 0, folders: [], places: [], sessions: [], rows: [] });
    if (path === "/v1/watch")
      return new Response(new ReadableStream<Uint8Array>({
        start(controller) { controller.enqueue(new TextEncoder().encode('{"order":1,"beat":true}\n')); },
      }));
    return answer({ tag: "listing", sessions: [] });
  };
  const globals = {
    fetch: network,
    WebSocket: class {},
    location: new URL("https://fixture.invalid"),
    document: {
      currentScript: { dataset: { old: "off" } }, readyState: "loading", hidden: true,
      addEventListener: (type: string, run: () => void) => { if (type === "DOMContentLoaded") start = run; },
      querySelector: () => null, querySelectorAll: () => [],
    },
    dispatchEvent: target.dispatchEvent.bind(target),
    addEventListener: target.addEventListener.bind(target),
    removeEventListener: target.removeEventListener.bind(target),
    localStorage: {
      get length() { return store.size; },
      key: (at: number) => [...store.keys()][at] ?? null,
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => store.set(key, value),
      removeItem: (key: string) => store.delete(key),
    },
  };
  const before = new Map([...Object.keys(globals), "window", "navigator", "matrixNewAccess", "matrixOnlyNew",
    "matrixQueue", "matrixSteer", "CowboyDeviceProof"].map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  /** Whether a new line gets as far as the live list. */
  const line = async (): Promise<boolean> => {
    resumed.mockClear();
    const socket = new WebSocket("wss://fixture.invalid/ws", ["one"]);
    const live = await new Promise<boolean>(resolve => {
      socket.onmessage = (event: MessageEvent<string>) => { if (event.data.includes("bootstrap_complete")) resolve(true); };
      socket.onclose = () => resolve(false);
    });
    await new Promise(resolve => setTimeout(resolve, 60));
    socket.close();
    return live;
  };
  try {
    Object.defineProperty(globalThis, "window", { value: target, configurable: true, writable: true });
    Object.defineProperty(globalThis, "navigator", { configurable: true,
      value: { locks: { request: (_key: string, _wait: unknown, run: () => unknown) => run() } } });
    // The first visit signs in. The page then opens from what the device keeps.
    for (const visit of ["first", "/v1/me", "/v1/projects"]) {
      slow = visit;
      Object.assign(globalThis, globals);
      await import("./install.ts?confirmed" + visit);
      expect(start).toThrow("Missing GUI entry.");
      if (visit === "first") {
        while (Reflect.get(globalThis, "matrixNewAccess") !== "ready") await new Promise(resolve => setTimeout(resolve, 5));
        expect(await line()).toBe(true);
        // What the page itself notes of a sign-in.
        const dataset: unknown = await (await fetch("https://fixture.invalid/api/sync/dataset")).json();
        if (!record(dataset)) throw new Error("no dataset");
        store.set("cowboy:sync-dataset:" + String(dataset["user_id"]), JSON.stringify(dataset));
        store.set("cowboy:auth-status-cache", JSON.stringify({ me: dataset, expiresAt: null }));
        continue;
      }
      expect([slow, "start", await line(), resumed.mock.calls.length]).toEqual([slow, "start", true, 1]);
      down = true;
      expect(await line()).toBe(false);
      down = false;
      expect([slow, "after a break", await line(), resumed.mock.calls.length]).toEqual([slow, "after a break", true, 1]);
    }
  } finally {
    resumed.mockRestore();
    for (const [key, value] of before)
      if (value === undefined) Reflect.deleteProperty(globalThis, key);
      else Object.defineProperty(globalThis, key, value);
  }
});
