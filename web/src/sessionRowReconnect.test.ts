import { test } from "bun:test";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { assertEquals } from "../../tools/test-assert.ts";
import type { SessionAwaiting } from "./protocol";
// The store modules import each other; enter through the product entry.
import "./store";
import { publishSyncStatus, useSyncLive } from "./store/replica";
import { rt, setInteractiveState } from "./store/state";
import { useLiveAwaiting } from "./usePeerWatches";

const awaiting = { inputs: 1 } as unknown as SessionAwaiting;

test("[PERF-CI-19] a reconnect renders only the sidebar rows that show it", async () => {
  const doc = Object.assign(new EventTarget(), { nodeType: 9 });
  const host = Object.assign(new EventTarget(), { nodeType: 1, ownerDocument: doc, tagName: "DIV" });
  const fakes = {
    IS_REACT_ACT_ENVIRONMENT: true,
    document: doc,
    window: Object.assign(new EventTarget(), { document: doc, HTMLIFrameElement: class {} }),
  };
  const globals = Object.keys(fakes).map(
    (key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const,
  );
  Object.assign(globalThis, fakes);
  const before = { socket: rt.socket, state: rt.state, fenced: rt.datasetFenced };
  const renders = { cached: 0, uncached: 0, waiting: 0 };
  const shown = { live: true, waiting: undefined as SessionAwaiting | undefined };
  function CachedRow() {
    renders.cached += 1;
    useSyncLive(false);
    useLiveAwaiting(undefined);
    return null;
  }
  function UncachedRow() {
    renders.uncached += 1;
    shown.live = useSyncLive(true);
    return null;
  }
  function WaitingRow() {
    renders.waiting += 1;
    shown.waiting = useLiveAwaiting(awaiting);
    return null;
  }
  const connected = (value: boolean) => act(async () => {
    setInteractiveState({ ...rt.state, connected: value });
    publishSyncStatus();
  });
  const root = createRoot(host as unknown as Element);
  try {
    rt.socket = { readyState: WebSocket.OPEN } as WebSocket;
    setInteractiveState({ ...rt.state, connected: true });
    publishSyncStatus();
    await act(async () => {
      root.render([
        createElement(CachedRow, { key: "a" }),
        createElement(UncachedRow, { key: "b" }),
        createElement(WaitingRow, { key: "c" }),
      ]);
    });
    assertEquals(renders, { cached: 1, uncached: 1, waiting: 1 });
    await connected(false); // connecting
    assertEquals([shown.live, shown.waiting], [false, undefined]);
    rt.datasetFenced = true;
    await act(async () => publishSyncStatus()); // another phase, the same row
    rt.datasetFenced = false;
    await act(async () => publishSyncStatus());
    await connected(true);
    assertEquals([shown.live, shown.waiting], [true, awaiting]);
    assertEquals(renders, { cached: 1, uncached: 3, waiting: 3 });
  } finally {
    await act(async () => root.unmount());
    rt.datasetFenced = before.fenced;
    setInteractiveState(before.state);
    rt.socket = before.socket;
    publishSyncStatus();
    for (const [key, descriptor] of globals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete (globalThis as Record<string, unknown>)[key];
    }
  }
});
