import { afterEach, beforeEach, expect, test } from "bun:test";
// Initialize the shared runtime bridge as the product does before using its
// internal store slices.
import "../store";
import { type ClientSnapshot, type LocalPersistence, replicatedStore } from "@cowboy/state-sync";
import type { Attachment } from "../attachments";
import {
  COMMITTING_STALL_MS,
  CONNECTED_PENDING_STALL_MS,
  SENDING_STALL_MS,
} from "../localFirstDelivery";
import type { Envelope, Inbound } from "../protocol";
import { decodeReplicaDelivery, type ReplicaDelivery } from "../replica";
import { addDraft, queuedToDraft } from "./queueActions";
import { handle } from "./inbound";
import {
  commitQueue,
  dispatchQueueMutation,
  durableQueue,
  mutateQueueDurably,
  reconcileStallWatchdogsForEverySession,
  restoreQueue,
  retireEchoedRecoveryDrafts,
} from "./queueCore";
import { applyQueuePatch, discardQueued, patchMessage, retryQueued } from "./queueRecovery";
import { persistHeld, restoreHeld, saveHeldDeliveryAsDraft } from "./replica";
import {
  clearOptTimers,
  currentTurnRequests,
  currentTurns,
  optTimers,
  qClients,
  qFailure,
  qLiveGeneration,
  qNativeReceipts,
  parkedSends,
  qRestores,
  qSaving,
  qStatus,
  queuePreviews,
  replica,
  rt,
  stallTimers,
  suppressedInFlight,
} from "./state";
import { type QValue, type QueuedMessage, SEND_CHECK_MS, qMut } from "./types";

const image: Attachment = {
  id: "img-test",
  name: "image.png",
  mimeType: "image/png",
  isImage: true,
  block: { type: "image", data: "YWJj", mimeType: "image/png" },
};
const sessionId = "delivery-watchdog-test";
const cmid = "c-delivery-watchdog";
const empty = { queue: [], drafts: [], inFlight: [] };

function manualClock() {
  const realSetTimeout = globalThis.setTimeout;
  const realClearTimeout = globalThis.clearTimeout;
  const realNow = Date.now;
  let now = 100_000;
  let sequence = 0;
  const timers = new Map<number, { due: number; run: () => void }>();
  Date.now = () => now;
  globalThis.setTimeout = ((run: (...args: unknown[]) => void, delay = 0, ...args: unknown[]) => {
    const id = ++sequence;
    timers.set(id, { due: now + delay, run: () => run(...args) });
    return id;
  }) as unknown as typeof setTimeout;
  globalThis.clearTimeout = ((id: unknown) => {
    timers.delete(Number(id));
  }) as typeof clearTimeout;
  return {
    advance(ms: number) {
      const until = now + ms;
      for (;;) {
        const first = [...timers.entries()]
          .filter(([, timer]) => timer.due <= until)
          .sort(([, a], [, b]) => a.due - b.due)[0];
        if (first === undefined) break;
        const [id, timer] = first;
        timers.delete(id);
        now = timer.due;
        timer.run();
      }
      now = until;
    },
    restore() {
      Date.now = realNow;
      globalThis.setTimeout = realSetTimeout;
      globalThis.clearTimeout = realClearTimeout;
    },
  };
}

let clock: ReturnType<typeof manualClock>;
let sent: Inbound[];
let held: ReplicaDelivery | null;
let probes: string[];
let restoreFixture: () => void;
let allowSend: boolean;

function connected(value: boolean): void {
  rt.socket = value ? ({ readyState: WebSocket.OPEN } as WebSocket) : undefined;
  rt.socketReady = value;
  rt.socketReadyAt = Date.now();
  reconcileStallWatchdogsForEverySession();
}

beforeEach(() => {
  const original = {
    state: rt.state,
    presentedState: rt.presentedState,
    ops: rt.ops,
    socket: rt.socket,
    socketReady: rt.socketReady,
    socketReadyAt: rt.socketReadyAt,
    socketGeneration: rt.socketGeneration,
    visibleSince: rt.visibleSince,
    notifyScheduled: rt.notifyScheduled,
    notifyTimer: rt.notifyTimer,
    notifyFrame: rt.notifyFrame,
  };
  const originalSession = replica.session;
  clock = manualClock();
  sent = [];
  probes = [];
  held = null;
  allowSend = true;
  rt.notifyScheduled = false;
  rt.notifyTimer = undefined;
  rt.notifyFrame = 0;
  rt.ops = {
    ...rt.ops,
    publishSyncStatus: () => {},
    clearOptTimers,
    checkUnconfirmedDelivery: (_session: string, id: string) => {
      probes.push(id);
    },
    send: (command: Inbound) => {
      if (!rt.socketReady || !allowSend) return false;
      sent.push(command);
      return true;
    },
    patchMessage,
    durableQueue,
  };
  replica.session = (id) =>
    id === sessionId
      ? {
          ...originalSession(id),
          loadDelivery: () => Promise.resolve(held),
          saveDelivery: (delivery) => {
            held = delivery;
            return Promise.resolve();
          },
        }
      : originalSession(id);
  connected(true);
  rt.socketReadyAt -= SEND_CHECK_MS;
  rt.visibleSince = rt.socketReadyAt;
  restoreFixture = () => {
    Object.assign(rt, original);
    replica.session = originalSession;
    clock.restore();
  };
});

afterEach(() => {
  qClients.delete(sessionId);
  qRestores.delete(sessionId);
  qLiveGeneration.delete(sessionId);
  qSaving.delete(sessionId);
  queuePreviews.delete(sessionId);
  for (const id of optTimers.keys()) {
    if (optTimers.get(id)?.session === sessionId) clearOptTimers(id);
  }
  for (const [id, entry] of stallTimers) {
    if (entry.session === sessionId) {
      clearTimeout(entry.timer);
      stallTimers.delete(id);
    }
  }
  rt.state = {
    ...rt.state,
    drafts: new Map(),
    queues: new Map(),
    optimisticMessages: new Map(),
  };
  // Let the reconciliation forget any status ownership this fixture created.
  commitQueue(sessionId);
  qStatus.delete(cmid);
  qFailure.delete(cmid);
  qNativeReceipts.delete(cmid);
  parkedSends.delete(cmid);
  suppressedInFlight.delete(cmid);
  restoreFixture();
});

function queue(local?: LocalPersistence<ClientSnapshot<QValue>>) {
  const client = replicatedStore({
    clientId: sessionId,
    mutators: qMut,
    initial: empty as QValue,
    send: (mutation) => dispatchQueueMutation(sessionId, mutation),
    onChange: () => commitQueue(sessionId),
    ...(local !== undefined ? { local } : {}),
  });
  qClients.set(sessionId, client);
  return client;
}

const draft = (): QueuedMessage | undefined => rt.state.drafts.get(sessionId)?.[0];
const emptyPatch = (version: number): void => applyQueuePatch(sessionId, version, empty, [], true);

const deliveryTarget = { worker_epoch: "epoch-1", turn_id: "turn-1" };
function nativeRow(id = cmid): QueuedMessage {
  return { id: `opt-${id}`, cmid: id, text: "native message", attachments: [image], currentTurn: true };
}

function nativeHttpFixture() {
  const original = globalThis.fetch;
  const requests: { url: string; method: string; body?: unknown; reply: ReturnType<typeof Promise.withResolvers<Response>> }[] = [];
  const arrivals = new Map<number, ReturnType<typeof Promise.withResolvers<void>>>();
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (!url.includes(`/api/sessions/${sessionId}/`) || !(/\/prompt$|\/delivery\//.test(url))) return new Response("", { status: 404 });
    const reply = Promise.withResolvers<Response>();
    requests.push({ url, method: init?.method ?? "GET", body: init?.body ? JSON.parse(String(init.body)) : undefined, reply });
    arrivals.get(requests.length)?.resolve();
    return reply.promise;
  }) as typeof fetch;
  return {
    requests,
    async arrival(count: number) {
      if (requests.length >= count) return;
      const next = Promise.withResolvers<void>();
      arrivals.set(count, next);
      await next.promise;
    },
    restore() { globalThis.fetch = original; },
  };
}

test("native receipt operations coalesce before dispatch and own their deadlines across socket reconnect", async () => {
  const client = queue();
  const http = nativeHttpFixture();
  const second = "native-second";
  try {
    currentTurns.stage(cmid, deliveryTarget, false);
    await mutateQueueDurably(sessionId, "addQueue", { row: nativeRow() }, cmid);
    await http.arrival(1);
    const firstWork = currentTurnRequests.get(cmid)!;
    currentTurns.stage(second, deliveryTarget, true);
    await mutateQueueDurably(sessionId, "addQueue", { row: nativeRow(second) }, second);
    const secondWork = currentTurnRequests.get(second)!;
    for (let i = 0; i < 10; i++) {
      client.resend();
      retryQueued(sessionId, cmid);
      retryQueued(sessionId, second);
    }
    // No generic websocket probe or timeout can expire the serialized
    // HTTP owner, including the operation waiting behind the first.
    clock.advance(SENDING_STALL_MS * 2);
    expect(probes).toEqual([]);
    expect(qStatus.get(cmid)).toBe("sending");
    expect(qStatus.get(second)).toBe("sending");
    expect(http.requests).toHaveLength(1);
    expect(currentTurnRequests.get(second)).toBe(secondWork);
    connected(false);
    http.requests[0]!.reply.resolve(Response.json({ status: "not_delivered" }));
    await firstWork;
    await http.arrival(2);
    expect(http.requests.map((r) => r.method)).toEqual(["POST", "POST"]);
    expect(http.requests[1]!.body).toEqual(expect.objectContaining({
      operation: second, target: deliveryTarget, delivery: "next_checkpoint",
    }));
    http.requests[1]!.reply.resolve(Response.json({ status: "not_delivered" }));
    await secondWork;
    connected(true);
    for (let i = 0; i < 10; i++) {
      client.resend();
      retryQueued(sessionId, cmid);
      retryQueued(sessionId, second);
    }
    expect(http.requests).toHaveLength(2);
    expect(held?.nativeReceipts).toEqual({ [cmid]: "not_delivered", [second]: "not_delivered" });
    expect(sent).toEqual([]);
  } finally {
    http.restore();
  }
});

async function endedSteerRunsOnce(busy: boolean): Promise<void> {
  const client = queue();
  const http = nativeHttpFixture();
  try {
    if (busy) applyQueuePatch(sessionId, 1, { queue: [{ id: "q-later", text: "later", content: [] }], drafts: [] }, [], true);
    currentTurns.stage(cmid, deliveryTarget, false);
    await mutateQueueDurably(sessionId, "addQueue", { row: nativeRow() }, cmid);
    const work = currentTurnRequests.get(cmid)!;
    await http.arrival(1);
    http.requests[0]!.reply.resolve(Response.json({ status: "not_delivered", reason: "turn_unavailable" }));
    await work;
    expect(http.requests).toHaveLength(1);
    // Exactly one new send under its own identity; the steer has retired.
    expect(sent).toEqual([expect.objectContaining({
      type: "submit", front: true, content: [image.block, { type: "text", text: "native message" }],
    })]);
    const next = client.pending().map((m) => m.id);
    expect(next).toHaveLength(1);
    expect(next[0]).not.toBe(cmid);
    expect(rt.state.queues.get(sessionId)?.[0]).toEqual(expect.objectContaining({ cmid: next[0], text: "native message" }));
    expect(rt.state.queues.get(sessionId)?.some((r) => r.currentTurn || r.status === "failed")).toBe(false);
    expect(rt.presentationHoldCount).toBe(0);
    expect(held?.nativeReceipts).toBeUndefined();
  } finally {
    http.restore();
  }
}

test("a steer whose turn ended runs once as the next turn", () => endedSteerRunsOnce(false));
test("a steer whose turn ended runs once ahead of a waiting queue", () => endedSteerRunsOnce(true));

test("a turn_unavailable receipt first read after a reload stays the owner's decision", async () => {
  held = { held: [cmid] };
  queue({
    load: () => Promise.resolve({ base: { version: 0, value: empty }, pending: [{ id: cmid, client: sessionId, name: "addQueue", args: { row: nativeRow() } }] }),
    save: () => Promise.resolve(),
  });
  const http = nativeHttpFixture();
  try {
    await restoreQueue(sessionId);
    retryQueued(sessionId, cmid);
    const work = currentTurnRequests.get(cmid)!;
    await http.arrival(1);
    http.requests[0]!.reply.resolve(Response.json({ status: "not_delivered", reason: "turn_unavailable" }));
    await work;
    expect(sent).toEqual([]);
    expect(rt.state.queues.get(sessionId)?.[0]?.nativeReceipt).toBe("not_delivered");
  } finally {
    http.restore();
  }
});

test("a restored unknown steer is observed once and its terminal receipt stops repeated checks", async () => {
  const row = nativeRow();
  held = { held: [cmid] };
  const client = queue({
    load: () => Promise.resolve({ base: { version: 0, value: empty }, pending: [{ id: cmid, client: sessionId, name: "addQueue", args: { row } }] }),
    save: () => Promise.resolve(),
  });
  const http = nativeHttpFixture();
  try {
    await restoreQueue(sessionId);
    expect(http.requests).toHaveLength(0);
    for (let i = 0; i < 10; i++) retryQueued(sessionId, cmid);
    const work = currentTurnRequests.get(cmid)!;
    await http.arrival(1);
    expect(http.requests[0]!.method).toBe("GET");
    http.requests[0]!.reply.resolve(Response.json({ status: "unknown" }));
    await work;
    for (let i = 0; i < 10; i++) {
      retryQueued(sessionId, cmid);
      client.resend();
    }
    expect(http.requests).toHaveLength(1);
    expect(held?.nativeReceipts).toEqual({ [cmid]: "unknown" });
    expect(rt.state.queues.get(sessionId)?.[0]?.nativeReceipt).toBe("unknown");
    expect(sent).toEqual([]);
  } finally {
    http.restore();
  }
});

for (const outcome of ["not_delivered", "unknown"] as const) {
  test(`a ${outcome} source-bound steer never removes or clones the source`, async () => {
    const client = queue();
    const http = nativeHttpFixture();
    try {
      applyQueuePatch(sessionId, 1, { queue: [{ id: "q-source", text: "native message", content: [image.block] }], drafts: [] }, [], true);
      const consume = { kind: "queued", id: "q-source" } as const;
      const settled = currentTurns.stage(cmid, deliveryTarget, false, consume)!;
      await mutateQueueDurably(sessionId, "addQueue", { row: { ...nativeRow(), nativeConsumeSource: consume } }, cmid);
      const work = currentTurnRequests.get(cmid)!;
      await http.arrival(1);
      expect(http.requests[0]!.body).toEqual(expect.objectContaining({ consume_source: consume }));
      http.requests[0]!.reply.resolve(Response.json({ status: outcome }));
      await work;
      expect(await settled).toBe(outcome);
      expect(client.baseValue().queue.map((r) => r.id)).toEqual(["q-source"]);
      if (outcome === "not_delivered") expect(client.pending()).toEqual([]);
      else {
        await expect(saveHeldDeliveryAsDraft(sessionId, cmid)).rejects.toThrow();
        expect(client.pending().map((m) => m.id)).toEqual([cmid]);
      }
      expect(sent).toEqual([]);
      expect(draft()).toBeUndefined();
    } finally {
      http.restore();
    }
  });
}

async function checkNativeDraftRecovery(fails: boolean): Promise<void> {
  const row: QueuedMessage = {
    id: `opt-${cmid}`,
    cmid,
    text: "Keep this held steer",
    attachments: [image],
    currentTurn: true,
    nativeDelivery: "current_turn",
  };
  const recovery = `recovery-${cmid}`;
  held = { held: [cmid] };
  const client = queue({
    load: () => Promise.resolve({
      base: { version: 0, value: empty },
      pending: [{ id: cmid, client: sessionId, name: "addQueue", args: { row } }],
    }),
    save: (snapshot) => fails && snapshot.pending.some((m) => m.id === recovery)
      ? Promise.reject(new Error("write failed"))
      : Promise.resolve(),
  });
  await restoreQueue(sessionId);
  expect(rt.state.queues.get(sessionId)?.[0]?.status).toBe("failed");
  expect(sent).toEqual([]);
  if (fails) {
    await expect(saveHeldDeliveryAsDraft(sessionId, cmid)).rejects.toThrow();
    expect(client.pending().map((m) => m.id)).toEqual([cmid]);
    expect(rt.state.queues.get(sessionId)?.[0]?.attachments).toEqual([image]);
    expect(sent).toEqual([]);
    return;
  }
  await saveHeldDeliveryAsDraft(sessionId, cmid);
  expect(client.pending().map((m) => m.id)).toEqual([recovery]);
  expect(rt.state.queues.get(sessionId)).toBeUndefined();
  expect(draft()).toEqual(expect.objectContaining({ cmid: recovery, text: row.text, attachments: [image] }));
  expect(sent).toEqual([expect.objectContaining({
    type: "add_draft",
    cmid: recovery,
    content: [image.block, { type: "text", text: row.text }],
  })]);
  // A reconnect and another Return to drafts cannot submit the old steer.
  await saveHeldDeliveryAsDraft(sessionId, cmid);
  client.resend();
  expect(sent.every((frame) => frame.type === "add_draft" && frame.cmid === recovery)).toBe(true);
}

test("return to drafts preserves a legacy held steer with attachments without replaying it", () => checkNativeDraftRecovery(false));

test("failed recovery draft persistence retains the original native delivery outbox", () => checkNativeDraftRecovery(true));

for (const edited of [false, true]) {
  test(`late native echo waits for a server draft id and ${edited ? "retains edited attachment bytes" : "retires the unchanged copy"}`, async () => {
    const row = nativeRow();
    const recovery = `recovery-${cmid}`;
    held = { held: [cmid] };
    queue({
      load: () => Promise.resolve({
        base: { version: 0, value: empty },
        pending: [{ id: cmid, client: sessionId, name: "addQueue", args: { row } }],
      }),
      save: () => Promise.resolve(),
    });
    const removals: string[] = [];
    rt.ops.removeDraft = async (_session: string, id: string) => { removals.push(id); };
    await restoreQueue(sessionId);
    await saveHeldDeliveryAsDraft(sessionId, cmid);
    const echo: Envelope = { session_id: sessionId, seq: 1, cmid, kind: "update", update: {
      sessionUpdate: "user_message_chunk", content: image.block,
    } };
    expect(draft()?.id).toBe(`opt-${recovery}`);
    retireEchoedRecoveryDrafts(sessionId, [echo]);
    expect(removals).toEqual([]);
    expect(parkedSends.has(cmid)).toBe(true);
    applyQueuePatch(sessionId, 2, { queue: [], drafts: [{
      id: "recovery-q1", cmid: recovery, text: row.text,
      content: [edited ? { ...image.block, data: "ZGVm" } : image.block, { type: "text", text: row.text }],
    }] }, [recovery], true);
    retireEchoedRecoveryDrafts(sessionId, [echo]);
    expect(removals).toEqual(edited ? [] : ["recovery-q1"]);
  });
}

test("an unacknowledged image draft reaches failed, retries by the same id, and settles on its row receipt", async () => {
  const client = queue();
  await addDraft(sessionId, "Look at this image", [image], cmid);
  expect(draft()?.status).toBe("sending");
  expect(sent).toEqual([
    expect.objectContaining({
      type: "add_draft",
      cmid,
      content: [image.block, { type: "text", text: "Look at this image" }],
    }),
  ]);
  emptyPatch(1);
  clock.advance(SENDING_STALL_MS - 1);
  expect(draft()?.status).toBe("sending");
  clock.advance(1);
  expect(draft()).toEqual(
    expect.objectContaining({
      cmid,
      status: "failed",
      failure: expect.stringContaining("did not confirm"),
      attachments: [image],
    }),
  );
  expect(held).toEqual({ held: [cmid] });
  expect(probes).toEqual([cmid]);
  expect(optTimers.has(cmid)).toBe(false);
  client.resend();
  expect(sent).toHaveLength(1);

  retryQueued(sessionId, cmid);
  expect(draft()?.status).toBe("sending");
  expect(draft()?.failure).toBeUndefined();
  expect(sent).toHaveLength(2);
  expect(sent[1]).toEqual(sent[0]);
  // The durable creation id in a snapshot is sufficient even when a
  // one-shot confirmed list was missed. No matching by text/attachment count.
  const command = sent[0] as Extract<Inbound, { type: "add_draft" }>;
  applyQueuePatch(
    sessionId,
    2,
    {
      queue: [],
      drafts: [{ id: "server-draft", cmid, text: command.text, content: command.content }],
    },
    [],
    true,
  );
  expect(draft()).toEqual(expect.objectContaining({ id: "server-draft", cmid }));
  expect(draft()?.status).toBeUndefined();
  expect(draft()?.failure).toBeUndefined();
  expect(client.pending()).toEqual([]);
  expect(qStatus.has(cmid)).toBe(false);
  expect(optTimers.has(cmid)).toBe(false);
  expect(stallTimers.has(cmid)).toBe(false);
  clock.advance(SENDING_STALL_MS * 2);
  expect(draft()?.status).toBeUndefined();
});

test("a sending row whose timer was lost across reconnect has one non-extending deadline", async () => {
  const client = queue();
  await addDraft(sessionId, "unconfirmed", [], cmid);
  clearOptTimers(cmid);
  connected(false);
  rt.socketGeneration += 1;
  connected(true);
  // Replay may have missed this already-sending row; reconciliation of the
  // empty server snapshot must adopt a deadline regardless of retransmission.
  emptyPatch(1);
  expect(draft()?.status).toBe("sending");
  expect(optTimers.get(cmid)?.fail).toBeDefined();
  const timer = optTimers.get(cmid)?.fail;
  for (let i = 0; i < 2; i++) {
    clock.advance(20_000);
    client.resend();
    emptyPatch(i + 2);
    expect(optTimers.get(cmid)?.fail).toBe(timer);
    expect(draft()?.status).toBe("sending");
  }
  clock.advance(20_000);
  expect(draft()?.status).toBe("failed");
  expect(draft()?.failure).toContain("did not confirm");
  await discardQueued(sessionId, cmid);
  expect(draft()).toBeUndefined();
  expect(client.pending()).toEqual([]);
  expect(held).toEqual({ held: [] });
});

test("a stalled initial restore is watched before pending() exists; discard revokes admission", async () => {
  const read = Promise.withResolvers<ClientSnapshot<QValue> | null>();
  const reading = Promise.withResolvers<void>();
  const client = queue({
    load: () => {
      reading.resolve();
      return read.promise;
    },
    save: () => Promise.resolve(),
  });
  const adding = addDraft(sessionId, "not yet durable", [image], cmid).then(
    () => "saved",
    () => "discarded",
  );
  await reading.promise;
  expect(client.pending()).toEqual([]);
  expect(draft()?.status).toBe("committing");
  clock.advance(COMMITTING_STALL_MS);
  expect(draft()?.status).toBe("failed");
  expect(draft()?.failure).toContain("saving on this device");
  // No new held record may overwrite the one that restore still owns.
  expect(held).toBeNull();
  retryQueued(sessionId, cmid);
  expect(draft()?.status).toBe("committing");
  expect(sent).toEqual([]);
  clock.advance(COMMITTING_STALL_MS);
  expect(draft()?.status).toBe("failed");
  await discardQueued(sessionId, cmid);
  expect(draft()).toBeUndefined();
  read.resolve(null);
  expect(await adding).toBe("discarded");
  expect(client.pending()).toEqual([]);
  expect(sent).toEqual([]);
});

test("a stalled IndexedDB mutation becomes escapable without allowing a premature or late send", async () => {
  const write = Promise.withResolvers<void>();
  const writing = Promise.withResolvers<void>();
  let blocked = true;
  const client = queue({
    load: () => Promise.resolve(null),
    save: () => {
      if (!blocked) return Promise.resolve();
      writing.resolve();
      return write.promise;
    },
  });
  const adding = addDraft(sessionId, "persist this", [image], cmid);
  await writing.promise;
  expect(client.pending()).toHaveLength(1);
  expect(draft()?.status).toBe("committing");
  clock.advance(COMMITTING_STALL_MS);
  expect(draft()?.status).toBe("failed");
  expect(draft()?.failure).toContain("saving on this device");
  expect(sent).toEqual([]);

  retryQueued(sessionId, cmid);
  client.resend();
  expect(draft()?.status).toBe("committing");
  expect(sent).toEqual([]);
  clock.advance(COMMITTING_STALL_MS);
  expect(draft()?.status).toBe("failed");

  // IndexedDB may eventually unblock; the callback cannot send behind the
  // user's failed row. The outbox still owns the full image and text.
  blocked = false;
  write.resolve();
  await adding;
  expect(draft()?.status).toBe("failed");
  expect(draft()?.attachments).toEqual([image]);
  expect(held).toEqual({ held: [cmid] });
  expect(sent).toEqual([]);
  retryQueued(sessionId, cmid);
  expect(sent).toHaveLength(1);
  expect(draft()?.status).toBe("sending");
});

test("an offline pending row waits without failure; a dropped connected replay has a bounded re-drive", async () => {
  const client = queue();
  connected(false);
  await addDraft(sessionId, "offline", [], cmid);
  expect(draft()?.status).toBe("pending");
  clock.advance(SENDING_STALL_MS * 3);
  expect(draft()?.status).toBe("pending");
  expect(stallTimers.has(cmid)).toBe(false);
  allowSend = false;
  connected(true);
  client.resend();
  clock.advance(CONNECTED_PENDING_STALL_MS);
  expect(draft()?.status).toBe("failed");
  expect(draft()?.failure).toContain("did not confirm");
  expect(held).toEqual({ held: [cmid] });
});

test("reload restores held decisions before replay; a late authoritative receipt clears the failure", async () => {
  const row: QueuedMessage = { id: `opt-${cmid}`, cmid, text: "held image", attachments: [image] };
  held = { held: [cmid] };
  const client = queue({
    load: () =>
      Promise.resolve({
        base: { version: 0, value: empty },
        pending: [{ id: cmid, client: sessionId, name: "addDraft", args: { row } }],
      }),
    save: () => Promise.resolve(),
  });
  await restoreQueue(sessionId);
  expect(draft()?.status).toBe("failed");
  expect(draft()?.failure).toContain("did not confirm");
  expect(sent).toEqual([]);
  applyQueuePatch(
    sessionId,
    1,
    { queue: [], drafts: [{ ...row, id: "confirmed", content: [image.block] }] },
    [cmid],
    true,
  );
  expect(client.pending()).toEqual([]);
  expect(draft()?.status).toBeUndefined();
  expect(draft()?.failure).toBeUndefined();
  expect(held).toEqual({ held: [] });
});

test("confirming an operation with a different row cmid does not leave its draft spinning", async () => {
  const client = queue();
  const row = { id: "server-row", cmid, text: "move to drafts", content: [] };
  applyQueuePatch(sessionId, 1, { queue: [row], drafts: [] }, [cmid], true);
  await queuedToDraft(sessionId, row.id);
  expect(draft()?.status).toBe("sending");
  const id = client.pending()[0]!.id;
  expect(id).not.toBe(cmid);
  applyQueuePatch(sessionId, 2, { queue: [], drafts: [row] }, [id], false);
  expect(client.pending()).toEqual([]);
  expect(draft()?.status).toBeUndefined();
  expect(qStatus.has(id)).toBe(false);
  expect(qStatus.has(cmid)).toBe(false);
  expect(optTimers.has(id)).toBe(false);
});

test("a message stays \"sending\" while the Controller still stores its rows", async () => {
  const client = queue();
  await addDraft(sessionId, "the Store is slow", [], cmid);
  const saving = (version: number) =>
    applyQueuePatch(sessionId, version, { queue: [], drafts: [], saving: true }, [], true);
  saving(1);
  for (let i = 0; i < 9; i++) {
    clock.advance(SENDING_STALL_MS);
    expect(draft()?.status).toBe("sending");
  }
  expect(probes.length).toBeGreaterThan(0);
  expect(sent).toHaveLength(1);
  // Stored at last: the row comes with its receipt.
  applyQueuePatch(
    sessionId,
    2,
    { queue: [], drafts: [{ id: "q-1", cmid, text: "the Store is slow", content: [] }] },
    [cmid],
    false,
  );
  expect(draft()?.status).toBeUndefined();
  expect(client.pending()).toEqual([]);
});

test("the usual deadline is back once nothing is being stored, also from an older Controller", async () => {
  queue();
  await addDraft(sessionId, "lost on the way", [], cmid);
  applyQueuePatch(sessionId, 1, { queue: [], drafts: [], saving: true }, [], true);
  clock.advance(2 * SENDING_STALL_MS);
  expect(draft()?.status).toBe("sending");
  // An older Controller does not know the field.
  emptyPatch(2);
  clock.advance(SENDING_STALL_MS);
  expect(draft()?.status).toBe("failed");
});

test("a stale patch does not change whether the Controller still stores rows", async () => {
  queue();
  await addDraft(sessionId, "waits", [], cmid);
  applyQueuePatch(sessionId, 5, { queue: [], drafts: [], saving: true }, [], false);
  applyQueuePatch(sessionId, 4, empty, [], false);
  expect(qSaving.has(sessionId)).toBe(true);
});

test("a refusal while rows are being stored keeps the text and sends nothing by itself", async () => {
  const client = queue();
  await addDraft(sessionId, "refused by the Store", [image], cmid);
  applyQueuePatch(sessionId, 1, { queue: [], drafts: [], saving: true }, [], true);
  handle({
    type: "command_result",
    session_id: sessionId,
    cmid,
    outcome: "rejected",
    message: "This message could not be stored",
  });
  expect(draft()?.status).toBe("failed");
  expect(draft()?.failure).toBe("This message could not be stored");
  expect(draft()?.text).toBe("refused by the Store");
  clock.advance(3 * SENDING_STALL_MS);
  client.resend();
  expect(sent).toHaveLength(1);
  retryQueued(sessionId, cmid);
  expect(sent).toHaveLength(2);
  expect(sent.map((one) => (one as { cmid?: string }).cmid)).toEqual([cmid, cmid]);
});

test("an addressed refusal ends the deadline immediately and retains its reason", async () => {
  const client = queue();
  await addDraft(sessionId, "refused", [image], cmid);
  handle({
    type: "command_result",
    session_id: sessionId,
    cmid,
    outcome: "rejected",
    message: "Draft could not be accepted",
  });
  expect(draft()?.status).toBe("failed");
  expect(draft()?.failure).toBe("Draft could not be accepted");
  expect(optTimers.has(cmid)).toBe(false);
  expect(stallTimers.has(cmid)).toBe(false);
  expect(held).toEqual({ held: [cmid] });
  clock.advance(SENDING_STALL_MS);
  client.resend();
  expect(sent).toHaveLength(1);
  await discardQueued(sessionId, cmid);
  expect(client.pending()).toEqual([]);
  expect(draft()).toBeUndefined();
});

test("a restore completing after its preview timed out admits a held row, not a transport frame", async () => {
  const read = Promise.withResolvers<ClientSnapshot<QValue> | null>();
  const reading = Promise.withResolvers<void>();
  const client = queue({
    load: () => {
      reading.resolve();
      return read.promise;
    },
    save: () => Promise.resolve(),
  });
  const adding = addDraft(sessionId, "late durable image", [image], cmid);
  await reading.promise;
  clock.advance(COMMITTING_STALL_MS);
  expect(draft()?.status).toBe("failed");
  read.resolve(null);
  await adding;
  expect(client.pending()).toHaveLength(1);
  expect(draft()?.status).toBe("failed");
  expect(sent).toEqual([]);
  expect(held).toEqual({ held: [cmid] });
  retryQueued(sessionId, cmid);
  expect(sent).toHaveLength(1);
  expect(draft()?.status).toBe("sending");
});

test("an older resync can confirm a mutation without overwriting the newer empty base", async () => {
  const client = queue();
  await addDraft(sessionId, "was saved then removed", [], cmid);
  emptyPatch(2);
  applyQueuePatch(
    sessionId,
    1,
    {
      queue: [],
      drafts: [{ id: "old-draft", cmid, text: "was saved then removed", content: [] }],
    },
    [cmid],
    true,
  );
  expect(client.version()).toBe(2);
  expect(client.pending()).toEqual([]);
  expect(draft()).toBeUndefined();
  expect(optTimers.has(cmid)).toBe(false);
});

test("a confirmed queue handoff gives the retained transcript bubble its own bounded deadline", async () => {
  const client = queue();
  const queued = { id: "server-row", cmid, text: "handoff", content: [] };
  applyQueuePatch(sessionId, 1, { queue: [queued], drafts: [] }, [cmid], true);
  const operation = "c-handoff";
  await mutateQueueDurably(
    sessionId,
    "sendQueued",
    {
      id: queued.id,
      row: { id: "opt-handoff", cmid, text: queued.text, attachments: [] },
    },
    operation,
  );
  const bubble = () => rt.state.optimisticMessages.get(sessionId)?.[0];
  expect(bubble()?.status).toBe("sending");
  expect(optTimers.get(operation)?.owner).toBe("mutation");
  emptyPatch(2);
  expect(client.pending()).toEqual([]);
  expect(optTimers.has(operation)).toBe(false);
  expect(optTimers.get(cmid)?.owner).toBe("echo");
  clock.advance(SENDING_STALL_MS);
  expect(bubble()?.status).toBe("failed");
  expect(bubble()?.failure).toContain("did not confirm");
});

test("a refused edit is shown with its reason, keeps its text and is not sent again by itself", async () => {
  const client = queue();
  const stored = { id: "q-1", cmid, text: "as stored", content: [] };
  applyQueuePatch(sessionId, 1, { queue: [stored], drafts: [] }, [cmid], true);
  const row: QueuedMessage = { id: "q-1", cmid, text: "as edited", attachments: [] };
  const edit = "c-refused-edit";
  await mutateQueueDurably(sessionId, "editQueue", { id: "q-1", row }, edit);
  expect(sent).toHaveLength(1);
  applyQueuePatch(sessionId, 2, { queue: [stored], drafts: [], saving: true }, [cmid], false);
  handle({
    type: "command_result",
    session_id: sessionId,
    cmid: edit,
    outcome: "rejected",
    message: "This edit could not be stored",
  });
  const shown = () => rt.state.queues.get(sessionId)?.[0];
  expect(shown()?.text).toBe("as edited");
  expect(shown()?.status).toBe("failed");
  expect(shown()?.failure).toBe("This edit could not be stored");
  clock.advance(3 * SENDING_STALL_MS);
  client.resend();
  expect(sent).toHaveLength(1);
  await discardQueued(sessionId, edit);
  expect(shown()?.text).toBe("as stored");
});

test("a joined refusal survives a reload and a later move into retained text", async () => {
  const joined = "n-refusal";
  const reason = "Sign in again. Your prompt was not sent.";
  const row = { id: cmid, cmid, text: "preserve", attachments: [] };
  const original = replica.session;
  const client = queue();
  qClients.set(joined, client);
  replica.session = (id) => original(id === joined ? sessionId : id);
  try {
    await client.mutateDurably("submitPrompt", { row }, cmid);
    qStatus.set(cmid, "failed");
    qFailure.set(cmid, reason);
    persistHeld(joined);
    held = decodeReplicaDelivery(held);
    qStatus.delete(cmid);
    qFailure.delete(cmid);
    await restoreHeld(joined);
    expect(qFailure.get(cmid)).toBe(reason);
    const copies: unknown[] = [];
    rt.ops.qAdd = async (...args: unknown[]) => { copies.push(args); };
    rt.ops.discardQueued = async () => {};
    await saveHeldDeliveryAsDraft(joined, cmid);
    expect(copies).toEqual([["drafts", joined, row.text, [], expect.objectContaining({ retainedReason: reason })]]);
  } finally {
    replica.session = original;
    qClients.delete(joined);
  }
});

test("a person can consider an earlier message longer than a local save", async () => {
  queue();
  const decision = Promise.withResolvers<void>();
  const entered = Promise.withResolvers<void>();
  const work = mutateQueueDurably(sessionId, "addQueue", { row: {
    id: "opt-" + cmid, cmid, text: "new words", attachments: [],
  } }, cmid, async () => {
    const preview = queuePreviews.get(sessionId)?.get(cmid);
    if (!preview) throw new Error("no preview");
    preview.deciding = true;
    commitQueue(sessionId);
    entered.resolve();
    await decision.promise;
    preview.deciding = false;
    commitQueue(sessionId);
  });
  await entered.promise;
  clock.advance(COMMITTING_STALL_MS * 2);
  expect(qStatus.get(cmid)).toBe("committing");
  expect(sent).toEqual([]);
  decision.resolve();
  await work;
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({ type: "submit", text: "new words", session_id: sessionId });
});
