import { expect } from "bun:test";
import { test } from "../../../next/gui/fixture/time.ts";
import "../store";
import type { SessionMeta } from "../protocol";
import { type BoundSocketContext, handleBoundSocketReady } from "./connection";
import { idleHistoryReserve, prefetch } from "./readAhead";
import { readAheadSources, rt, sessionHydrations } from "./state";

test("a line that becomes ready reads idle sessions the device never stored", async () => {
  const { state, socket, socketReady, liveBootstrapped, cachedTailSessions, transcriptSessionCache, openedSessionId } = rt;
  const hydrate = rt.ops.hydrateSession;
  const restore = rt.ops.restoreReplicaTail;
  const local: string[] = [];
  const read: string[] = [];
  const ws = { readyState: WebSocket.OPEN, send() {} } as unknown as WebSocket;
  const row = (id: string): SessionMeta => ({ id, provider: "codex", cwd: "/", title: id, status: "exited" } as SessionMeta);
  let ready = false;
  const ctx: BoundSocketContext = {
    ws, connectStartedAt: 0, connectReason: "test", reconnecting: false, connectionSpan: undefined,
    guards: { admitted() {} } as unknown as BoundSocketContext["guards"],
    isReady: () => ready, setReady: () => { ready = true; }, openedAt: () => 0,
  };
  try {
    rt.ops.restoreReplicaTail = async (id) => { local.push(id); };
    rt.ops.hydrateSession = (id: string) => { read.push(id); return Promise.resolve(); };
    rt.socket = ws;
    rt.openedSessionId = undefined;
    rt.transcriptSessionCache = [];
    rt.cachedTailSessions = new Set(["n-stored"]);
    rt.state = { ...state, connected: false, sessionsSource: "live", sessionsLoaded: true, hydrated: new Set(), sessions: [row("n-stored"), row("n-new")] };
    // The message that says the list is complete comes before the line is up.
    rt.liveBootstrapped = true;
    handleBoundSocketReady(ctx);
    await Promise.resolve();
    expect(local).toEqual(["n-stored"]);
    expect(read).toEqual(["n-new"]);
  } finally {
    rt.ops.hydrateSession = hydrate;
    rt.ops.restoreReplicaTail = restore;
    Object.assign(rt, { state, socket, socketReady, liveBootstrapped, cachedTailSessions, transcriptSessionCache, openedSessionId });
  }
});

test("an opening preempts speculative traffic and a completed idle tail still needs validation", async () => {
  const { state, openedSessionId, transcriptSessionCache, socketReady, cachedTailSessions } = rt;
  const hydrate = rt.ops.hydrateSession;
  const id = "idle-tail";
  const source = { source: "live" as const, syncedAt: 1 };
  const controller = new AbortController();
  let finish!: () => void;
  const promise = new Promise<void>(resolve => { finish = resolve; });
  try {
    rt.openedSessionId = "foreground";
    rt.socketReady = true;
    rt.transcriptSessionCache = [];
    rt.cachedTailSessions = new Set();
    rt.state = { ...state, connected: true, hydrated: new Set(), transcriptSources: new Map([[id, source]]),
      sessions: [{ id, status: "exited" } as SessionMeta] };
    rt.ops.hydrateSession = () => {
      sessionHydrations.set(id, { controller, promise });
      return promise;
    };
    prefetch.schedule([id]);
    expect(idleHistoryReserve("foreground")).toBe(0);
    prefetch.cancel("foreground");
    expect(controller.signal.aborted).toBe(true);
    finish();
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(readAheadSources.has(source)).toBe(false);
    sessionHydrations.delete(id);
    rt.ops.hydrateSession = () => Promise.resolve();
    prefetch.schedule([id]);
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(readAheadSources.has(source)).toBe(true);
  } finally {
    finish();
    sessionHydrations.delete(id);
    rt.ops.hydrateSession = hydrate;
    Object.assign(rt, { state, openedSessionId, transcriptSessionCache, socketReady, cachedTailSessions });
  }
});
