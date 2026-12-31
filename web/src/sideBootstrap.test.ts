import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import "./store";
import { applyBootstrapMessage } from "./store/inbound";
import { rt } from "./store/state";

test("opening a conversation cannot undo the live worker's side question decision", () => {
  const prior = { state: rt.state, rows: rt.rawSessions, meta: rt.lastAuthoritativeLinkMeta };
  const page = globalThis as { matrixOnlyNew?: boolean };
  const original = page.matrixOnlyNew;
  const id = "n-side";
  const row = (supported: boolean): import("./protocol").SessionMeta => ({
    id, provider: "codex", machine_id: "fixture", cwd: "/tmp", title: id, status: "running",
    origin: "web", paused: false, context_used: 0, context_size: 0,
    btw: { supported, streaming: supported, cancel: supported, multi_turn: supported, promote_native: false },
  });
  try {
    page.matrixOnlyNew = true;
    for (const supported of [true, false]) {
      const current = row(supported);
      rt.rawSessions = [current];
      rt.state = { ...prior.state, sessionsLoaded: true, sessionsSource: "live", sessions: [current],
        sessionsById: new Map([[id, current]]) };
      applyBootstrapMessage({ type: "session_updated", session: row(!supported) }, rt.socketGeneration, true);
      assertEquals(rt.state.sessionsById.get(id)?.btw, current.btw);
    }
  } finally {
    if (original === undefined) delete page.matrixOnlyNew;
    else page.matrixOnlyNew = original;
    rt.state = prior.state;
    rt.rawSessions = prior.rows;
    rt.lastAuthoritativeLinkMeta = prior.meta;
  }
});
