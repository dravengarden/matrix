import { afterEach, beforeEach, expect, test } from "bun:test";
import { currentTurnPrompt } from "../store";
import { type ClientSnapshot, type LocalPersistence, replicatedStore } from "../../../components/state-sync/index.ts";
import { clearDeliveryOptionsCache } from "../deliveryPolicy";
import type { Inbound, SessionMeta } from "../protocol";
import { continuedSends } from "./queueActions";
import { applyQueuePatch } from "./queueRecovery";
import { commitQueue, dispatchQueueMutation } from "./queueCore";
import { clearOptTimers, currentTurnRequests, optTimers, qClients, qFailure, qNativeReceipts, qRestores, qStatus, replica, rt } from "./state";
import { type QValue, qMut } from "./types";

const sessionId = "current-turn-send-test";
const cmid = "steer-1";
const target = { worker_epoch: "epoch-1", turn_id: "turn-1" };
const empty: QValue = { queue: [], drafts: [], inFlight: [] };

let sent: Inbound[];
let requests: { method: string; path: string; body?: Record<string, unknown> }[];
let options: () => Response;
let prompt: () => Response;
let saved: ClientSnapshot<QValue> | undefined;
let restoreFixture: () => void;

const optionsReply = (over: Record<string, unknown> = {}) => () =>
  Response.json({
    target, steer: true, controls: { version: 1, next_checkpoint: true }, status: "busy",
    paused: false, hold: null, policy: { mode: "steer", revision: 1 }, ...over,
  });
const unreachable = (): never => {
  throw new TypeError("Load failed");
};

function socket(up: boolean): void {
  rt.socket = up ? ({ readyState: WebSocket.OPEN } as WebSocket) : undefined;
  rt.socketReady = up;
}

function session(over: Partial<SessionMeta> = {}): void {
  const meta = { id: sessionId, status: "busy", supports_current_turn: true, paused: false, ...over } as SessionMeta;
  rt.state = { ...rt.state, sessions: [meta], sessionsById: new Map([[sessionId, meta]]) };
}

function reconnect(): void {
  socket(true);
  qClients.get(sessionId)!.resend();
}

const posts = () => requests.filter((request) => request.method === "POST");
const submits = () => sent.filter((command) => command.type === "submit");
const settled = () => Promise.all(currentTurnRequests.values());

beforeEach(() => {
  const original = {
    state: rt.state, presentedState: rt.presentedState, ops: rt.ops, socket: rt.socket, socketReady: rt.socketReady,
  };
  const originalSession = replica.session;
  const originalFetch = globalThis.fetch;
  sent = [];
  requests = [];
  saved = undefined;
  options = optionsReply();
  prompt = () => Response.json({ status: "injected" });
  replica.session = (id) => ({
    ...originalSession(id),
    loadDelivery: () => Promise.resolve(null),
    saveDelivery: () => Promise.resolve(),
  });
  rt.ops = {
    ...rt.ops,
    publishSyncStatus: () => {},
    checkUnconfirmedDelivery: () => {},
    send: (command: Inbound) => {
      if (!rt.socketReady) return false;
      sent.push(command);
      return true;
    },
  };
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input).split(`/api/sessions/${sessionId}`)[1];
    if (path !== "/delivery-options" && path !== "/prompt" && !path?.startsWith("/delivery/")) {
      return new Response("", { status: 404 });
    }
    requests.push({
      method: init?.method ?? "GET", path,
      ...(init?.body ? { body: JSON.parse(String(init.body)) as Record<string, unknown> } : {}),
    });
    return path === "/delivery-options" ? options() : prompt();
  }) as typeof fetch;
  const local: LocalPersistence<ClientSnapshot<QValue>> = {
    load: () => Promise.resolve({ base: { version: 0, value: empty }, pending: [] }),
    save: (snapshot) => {
      saved = structuredClone(snapshot);
      return Promise.resolve();
    },
  };
  qClients.set(sessionId, replicatedStore({
    clientId: sessionId,
    mutators: qMut,
    initial: empty,
    send: (mutation) => dispatchQueueMutation(sessionId, mutation),
    onChange: () => commitQueue(sessionId),
    local,
  }));
  session();
  socket(true);
  restoreFixture = () => {
    Object.assign(rt, original);
    replica.session = originalSession;
    globalThis.fetch = originalFetch;
  };
});

afterEach(async () => {
  await settled();
  qClients.delete(sessionId);
  qRestores.delete(sessionId);
  for (const [id, entry] of Array.from(optTimers)) if (entry.session === sessionId) clearOptTimers(id);
  for (const ids of [qStatus, qFailure, qNativeReceipts]) ids.clear();
  continuedSends.clear();
  clearDeliveryOptionsCache();
  restoreFixture();
});

test("a steer pressed while the socket reconnects reaches the running turn once", async () => {
  socket(false);
  await currentTurnPrompt(sessionId, "hello", [], target, false, undefined, cmid);
  await settled();
  expect(posts()).toEqual([
    expect.objectContaining({ path: "/prompt", body: expect.objectContaining({ operation: cmid, target }) }),
  ]);
  reconnect();
  await settled();
  expect(posts()).toHaveLength(1);
  expect(submits()).toEqual([]);
  expect(qClients.get(sessionId)!.pending()).toEqual([]);
});

test("an offline steer is saved and runs next after the reconnect", async () => {
  socket(false);
  options = unreachable;
  await currentTurnPrompt(sessionId, "hello", [], target, false, undefined, cmid);
  expect(posts()).toEqual([]);
  expect(submits()).toEqual([]);
  expect(saved?.pending.map((mutation) => [mutation.id, mutation.name])).toEqual([[cmid, "frontQueue"]]);
  expect(qStatus.get(cmid)).toBe("pending");
  reconnect();
  expect(submits()).toEqual([expect.objectContaining({ cmid, front: true })]);
  expect(posts()).toEqual([]);
});

test("several offline steers keep their order", async () => {
  applyQueuePatch(sessionId, 1, { queue: [{ id: "q-1", text: "queued", content: [] }], drafts: [] }, [], true);
  socket(false);
  options = unreachable;
  await currentTurnPrompt(sessionId, "first", [], target, false, undefined, cmid);
  // The network is back before the socket: the second must not overtake.
  options = optionsReply();
  await currentTurnPrompt(sessionId, "second", [], target, false, undefined, "steer-2");
  expect(rt.state.queues.get(sessionId)?.map((row) => row.text)).toEqual(["first", "queued", "second"]);
  reconnect();
  expect(submits().map((command) => (command as { cmid?: string }).cmid)).toEqual([cmid, "steer-2"]);
  expect(posts()).toEqual([]);
});

test("a steer lost after the socket dropped stays held and is never sent again", async () => {
  socket(false);
  prompt = unreachable;
  await currentTurnPrompt(sessionId, "hello", [], target, false, undefined, cmid);
  await settled();
  expect(posts()).toHaveLength(1);
  expect(qStatus.get(cmid)).toBe("failed");
  reconnect();
  await settled();
  expect(posts()).toHaveLength(1);
  expect(submits()).toEqual([]);
});

test("a turn that changed while the socket was away is not steered", async () => {
  socket(false);
  options = optionsReply({ target: { ...target, turn_id: "turn-2" } });
  await currentTurnPrompt(sessionId, "hello", [], target, false, undefined, cmid);
  expect(posts()).toEqual([]);
  reconnect();
  expect(submits()).toEqual([expect.objectContaining({ cmid, front: true })]);
});

test("a busy session whose steering support is not known yet asks the Controller", async () => {
  session({ supports_current_turn: false });
  await currentTurnPrompt(sessionId, "steered", [], target, false, undefined, cmid);
  await settled();
  expect(posts()).toHaveLength(1);
  // The Controller does not know either: the message waits in its queue.
  options = optionsReply({ steer: false, target: null });
  await currentTurnPrompt(sessionId, "next", [], target, false, undefined, "steer-2");
  expect(posts()).toHaveLength(1);
  expect(submits()).toEqual([expect.objectContaining({ cmid: "steer-2", front: true })]);
});

for (const status of ["starting", "running", "interrupted", "exited", "crashed"] as const) {
  test(`a steer into a session that is ${status} runs next`, async () => {
    for (const up of [true, false]) {
      sent = [];
      session({ status });
      socket(up);
      await currentTurnPrompt(sessionId, "hello", [], target, false, undefined, `${cmid}-${up}`);
      if (!up) reconnect();
      expect(submits().length).toBeGreaterThan(0);
    }
    expect(requests).toEqual([]);
  });
}

test("a queued row steered offline keeps its place without an error", async () => {
  applyQueuePatch(sessionId, 1, {
    queue: ["q-1", "q-2"].map((id) => ({ id, text: id, content: [] })), drafts: [],
  }, [], true);
  socket(false);
  options = unreachable;
  await currentTurnPrompt(sessionId, "q-2", [], target, false, { kind: "queued", id: "q-2" }, cmid);
  expect(posts()).toEqual([]);
  expect(rt.state.queues.get(sessionId)?.map((row) => row.id)).toEqual(["q-1", "q-2"]);
  expect(rt.state.lastError?.severity).toBe("info");
});
