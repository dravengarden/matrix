import { expect, test } from "bun:test";
import "../store";
import type { SessionMeta } from "../protocol";
import { type BoundSocketContext, handleBoundSocketReady } from "./connection";
import { rt } from "./state";

test("a line that becomes ready reads idle sessions the device never stored", async () => {
  const { state, socket, liveBootstrapped, cachedTailSessions, transcriptSessionCache, openedSessionId } = rt;
  const hydrate = rt.ops.hydrateSession;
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
    rt.ops.hydrateSession = (id: string) => { read.push(id); return Promise.resolve(); };
    rt.socket = ws;
    rt.openedSessionId = undefined;
    rt.transcriptSessionCache = [];
    rt.cachedTailSessions = new Set(["n-stored"]);
    rt.state = { ...state, connected: false, sessionsLoaded: true, hydrated: new Set(), sessions: [row("n-stored"), row("n-new")] };
    // The message that says the list is complete comes before the line is up.
    rt.liveBootstrapped = true;
    handleBoundSocketReady(ctx);
    await Promise.resolve();
    expect(read).toEqual(["n-new"]);
  } finally {
    rt.ops.hydrateSession = hydrate;
    Object.assign(rt, { state, socket, liveBootstrapped, cachedTailSessions, transcriptSessionCache, openedSessionId });
  }
});
