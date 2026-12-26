// Connection traces for store.ts in a unit test. The store runs unchanged:
// the product sync database is the real implementation over FakeIndexedDb,
// the device proof is a fixed subprotocol, and WebSocket, location and
// document are minimal stand-ins installed around the import. Tests in this
// file share one store instance and run in order. The module mocks and DOM
// stand-ins would leak into other files in one bun process, so this file is
// not a *.test.ts: `bun run test` and the Nix web build run it on its own.

import { expect, mock, spyOn, test } from "bun:test";
import type { ClientSnapshot } from "@cowboy/state-sync";
import * as realDatabase from "./productSyncDatabase.ts";
import * as realDevice from "./browserDevice.ts";
import * as observability from "./observability.ts";
import { FakeIndexedDb } from "./idbPersistence.fixture.ts";
import { bindProductSyncPrincipal, productSyncPrincipal } from "./productSyncIdentity.ts";
import { runSplitReply } from "./streamFold.isolated.ts";
import { FakeSocket, installVirtualClock, lostSidebarOrder, settle, until, virtualNow, withClock } from "./storeConnection.fixture.ts";

const dataset: realDatabase.SyncDataset = {
  schema: "dravengarden.cowboy.product-sync-dataset/v1",
  dataset_id: `dataset-${"a".repeat(64)}`,
  user_id: "user-1",
  database_version: 2,
  outbox_contract: "atomic-delta-v1",
};
const factory = new FakeIndexedDb();
const database = realDatabase.createProductSyncDatabase(
  productSyncPrincipal,
  async () => dataset,
  { factory },
);
mock.module("./productSyncDatabase.ts", () => ({
  ...realDatabase,
  productSyncDatabase: database,
}));
mock.module("./browserDevice.ts", () => ({
  ...realDevice,
  browserDeviceProtocol: () => Promise.resolve("cowboy-device-test"),
}));
const globals = globalThis as Record<string, unknown>;
installVirtualClock();
globals.WebSocket = FakeSocket;
globals.location = { protocol: "https:", host: "cowboy.test" };
// UI modules the store reaches probe the DOM at import; install the document
// only after the import so they take their non-browser paths.
const store = await import("./store.ts");
const storeState = await import("./store/state.ts");
const queueCore = await import("./store/queueCore.ts");
const { connect, recoverSocket } = await import("./store/connection.ts");
globals.window = globalThis;
globals.requestAnimationFrame = (callback: FrameRequestCallback): number =>
  globalThis.setTimeout(() => callback(performance.now()), 16) as unknown as number;
globals.cancelAnimationFrame = (handle: number): void => globalThis.clearTimeout(handle);
globals.document = Object.assign(new EventTarget(), {
  visibilityState: "visible",
  hidden: false,
  querySelector: () => null,
  querySelectorAll: () => [],
});

async function fireScheduledRetry(before: number): Promise<FakeSocket> {
  await until(() => store.getSyncStatus().retryAt !== undefined);
  await settle(store.getSyncStatus().retryAt! - virtualNow);
  await until(() => FakeSocket.all.length === before + 1, 4_000);
  return FakeSocket.all.at(-1)!;
}

test("foreground recovery, connect and user retry before principal binding do not start sync", async () => {
  expect(productSyncPrincipal()).toBeUndefined();
  const ready = spyOn(database, "ready");
  const hydrations = [...storeState.syncClients.values()].map((entry) => spyOn(entry, "hydrate"));
  try {
    // The pageshow/visibilitychange listeners enter through recoverSocket.
    recoverSocket("foreground_stale");
    recoverSocket("network_online");
    connect();
    store.retrySyncNow();
    await settle(3_000);
    expect(ready).not.toHaveBeenCalled();
    for (const hydrate of hydrations) expect(hydrate).not.toHaveBeenCalled();
    expect(storeState.rt.didHydrate).toBe(false);
    expect(storeState.rt.openingDataset).toBe(false);
    expect(storeState.reconnect.pending).toBe(false);
    expect(factory.requests).toHaveLength(0);
    expect(FakeSocket.all).toHaveLength(0);
  } finally {
    ready.mockRestore();
    for (const hydrate of hydrations) hydrate.mockRestore();
  }
});

test("authenticated bootstrap binds one socket; a failed queue scan cannot hide failed service hydration or suppress resend", async () => {
  expect(bindProductSyncPrincipal(dataset.user_id)).toBe(true);
  const titleKey = `cowboy:dataset:${dataset.dataset_id}:service:title`;
  const cachedTitle: ClientSnapshot<Record<string, string>> = {
    base: { version: 1, value: {} },
    pending: [{
      id: "cached-rename",
      client: "previous-tab",
      name: "rename",
      args: { session_id: "cached-session", title: "Cached title" },
    }],
  };
  factory.data.set(titleKey, cachedTitle);
  const releaseTitle = Promise.withResolvers<void>();
  const title = storeState.syncClients.get("title")!;
  const hydrateTitle = title.hydrate;
  const delayed = spyOn(title, "hydrate").mockImplementationOnce(() =>
    releaseTitle.promise.then(() => hydrateTitle())
  );
  const order = storeState.syncClients.get("order")!;
  const failedOrder = spyOn(order, "hydrate").mockRejectedValueOnce(new Error("temporary order read failure"));
  const failedScan = spyOn(database, "queueSessions").mockRejectedValueOnce(new Error("queue enumeration failed"));
  const log = spyOn(observability, "reportClientLog").mockImplementation(() => {});
  // ProductAuthGate binds before mounting the app; its first subscriber owns
  // the normal bootstrap, not the earlier foreground listeners.
  const unsubscribe = store.subscribe(() => {});
  try {
    expect(storeState.rt.didHydrate).toBe(true);
    await until(() => FakeSocket.all.length === 1);
    const [socket] = FakeSocket.all;
    const url = new URL(socket!.url);
    expect(url.protocol).toBe("wss:");
    expect(url.host).toBe("cowboy.test");
    expect(url.pathname).toBe("/ws");
    expect(url.searchParams.get("dataset")).toBe(dataset.dataset_id);
    expect(url.searchParams.get("bootstrap")).toBe("lazy");
    expect(url.searchParams.get("session_deltas")).toBe("1");
    expect(socket!.protocols).toEqual([realDatabase.PRODUCT_SYNC_SUBPROTOCOL, "cowboy-device-test"]);
    socket!.accept();
    socket!.receive({ type: "bootstrap_complete" });
    await until(() => store.getSyncStatus().phase === "live");

    // Bootstrap's initial resend ran before the title read. Even with the
    // independent enumeration failure, the late restored row must be sent.
    const sent = () => socket!.sent.map((data) => JSON.parse(data));
    expect(sent().some((frame) => frame.id === "cached-rename")).toBe(false);
    releaseTitle.resolve();
    await until(() => sent().some((frame) => frame.id === "cached-rename"));
    expect(log.mock.calls.some((call) => call[1] === "sync_outbox_hydrate_failed" &&
      call[3]?.sync_state === "order" && call[3].operation === "hydrate")).toBe(true);
    expect(log.mock.calls.some((call) => call[1] === "sync_outbox_hydrate_failed" &&
      call[3]?.sync_state === "queue" && call[3].operation === "enumerate")).toBe(true);

    store.renameSession("new-session", "New title");
    await until(() => sent().some((frame) => frame.type === "sync" &&
      frame.state === "title" && frame.args.session_id === "new-session"));
    const authored = sent().find((frame) => frame.type === "sync" &&
      frame.state === "title" && frame.args.session_id === "new-session");
    expect(authored.args).toEqual({ session_id: "new-session", title: "New title" });
    const stored = factory.data.get(titleKey) as ClientSnapshot<Record<string, string>>;
    expect(stored.pending).toContainEqual(expect.objectContaining({
      id: authored.id, name: "rename", args: authored.args,
    }));
    expect(stored.pending).toContainEqual(cachedTitle.pending[0]);
    expect(log.mock.calls.some((call) => call[1] === "sync_durable_write_failed")).toBe(false);
    socket!.receive({
      type: "sync_patch", state: "title", version: 2,
      value: { "cached-session": "Cached title", "new-session": "New title" },
      confirmed: ["cached-rename", authored.id],
    });
    await settle(50);
    expect(FakeSocket.all.length).toBe(1);
    const optimistic = store.renameSessionAcknowledged("new-session", "Retain typed name");
    const outcome = optimistic.then(() => "ok", (error: Error) => error.message);
    await until(() => sent().some((frame) => frame.type === "sync" && frame.args?.title === "Retain typed name"));
    const refused = sent().find((frame) => frame.type === "sync" && frame.args?.title === "Retain typed name");
    // A different operation's refusal cannot retire this pending mutation.
    socket!.receive({ type: "command_result", session_id: "", cmid: "someone-elses-id", outcome: "rejected", message: "Other refusal" });
    await settle(50);
    expect((factory.data.get(titleKey) as ClientSnapshot<Record<string,string>>).pending).toContainEqual(expect.objectContaining({ id: refused.id }));
    socket!.receive({ type: "command_result", session_id: "", cmid: refused.id, outcome: "rejected", message: "Rename refused" });
    await until(() => !(factory.data.get(titleKey) as ClientSnapshot<Record<string,string>>).pending.some((mutation) => mutation.id === refused.id));
    expect(await outcome).toBe("Rename refused");
    const confirmedRename = store.renameSessionAcknowledged("new-session", "Retry");
    await until(() => sent().some((frame) => frame.type === "sync" && frame.args?.title === "Retry"));
    const retry = sent().find((frame) => frame.type === "sync" && frame.args?.title === "Retry");
    socket!.receive({ type: "sync_patch", state: "title", version: 3, value: { "cached-session": "Cached title", "new-session": "Retry" }, confirmed: [retry.id] });
    await confirmedRename;
    await order.hydrate();
    await lostSidebarOrder(socket!, store.reorderWorkspaceItems, () =>
      (factory.data.get(titleKey.replace(/title$/, "workspace-order")) as ClientSnapshot<string[]> | undefined)?.pending ?? []);
  } finally {
    releaseTitle.resolve();
    unsubscribe();
    delayed.mockRestore();
    failedOrder.mockRestore();
    failedScan.mockRestore();
    log.mockRestore();
  }
});

test("a user retry replaces the socket and respects the original dataset", async () => {
  store.retrySyncNow();
  await until(() => FakeSocket.all.length === 2);
  const socket = FakeSocket.all.at(-1)!;
  const url = new URL(socket.url);
  expect(url.searchParams.get("dataset")).toBe(dataset.dataset_id);
  expect(socket.protocols).toEqual([realDatabase.PRODUCT_SYNC_SUBPROTOCOL, "cowboy-device-test"]);
  await settle(50);
  expect(FakeSocket.all.length).toBe(2);
});

test("a second retry replaces the socket and the superseded one's close is inert", async () => {
  const first = FakeSocket.all.at(-1)!;
  store.retrySyncNow();
  await until(() => FakeSocket.all.length === 3);
  expect(first.readyState).toBe(FakeSocket.CLOSED);
  // The replaced socket's late close must not schedule another reconnect.
  first.drop();
  await settle(1500);
  expect(FakeSocket.all.length).toBe(3);
});

test("losing the current socket reconnects after the first backoff, not before", async () => {
  const current = FakeSocket.all.at(-1)!;
  const before = FakeSocket.all.length;
  current.drop();
  await settle(700);
  expect(FakeSocket.all.length).toBe(before);
  await settle(3_000);
  await until(() => FakeSocket.all.length === before + 1, 3000);
  expect(new URL(FakeSocket.all.at(-1)!.url).searchParams.get("dataset")).toBe(dataset.dataset_id);
});

test("an open socket is live only after bootstrap completes", async () => {
  const socket = FakeSocket.all.at(-1)!;
  socket.accept();
  expect(store.getSyncStatus().phase).not.toBe("live");
  socket.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
});

test("a focus commit does not reopen the session selected by the click", () => {
  const socket = FakeSocket.all.at(-1)!;
  const first = socket.sent.length;
  store.openSession("focused");
  store.openSession("focused", { reassert: false });
  store.openSession("restored", { reassert: false });
  store.openSession("restored");
  const opens = socket.sent.slice(first).map((data) => JSON.parse(data))
    .filter((frame) => frame.type === "open_session");
  expect(opens.map((frame) => frame.session_id)).toEqual(["focused", "restored", "restored"]);
});

test("capacity admission presents waiting with the queue position", async () => {
  const before = FakeSocket.all.length;
  store.retrySyncNow();
  await until(() => FakeSocket.all.length === before + 1);
  const socket = FakeSocket.all.at(-1)!;
  socket.accept();
  socket.receive({
    type: "client_capacity",
    capacity: { status: "waiting", position: 3, channel_limit: 4 },
  });
  await until(() => store.getSyncStatus().phase === "waiting");
  expect(store.getSyncStatus().position).toBe(3);
  socket.receive({ type: "client_capacity", capacity: { status: "active", channel_limit: 4 } });
  socket.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
});

test("a user retry during backoff clears the pending retry countdown", async () => {
  const live = FakeSocket.all.at(-1)!;
  live.drop();
  await until(() => store.getSyncStatus().retryAt !== undefined);
  const before = FakeSocket.all.length;
  store.retrySyncNow();
  await until(() => FakeSocket.all.length === before + 1);
  // The scheduled retry was cancelled; presenting its countdown would claim a
  // retry that never comes.
  expect(store.getSyncStatus().retryAt).toBeUndefined();
});

test("a capacity close waits for the admission retry delay before reconnecting", async () => {
  const current = FakeSocket.all.at(-1)!;
  current.accept();
  current.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
  const before = FakeSocket.all.length;
  current.drop(4429);
  // No retry_after_ms was announced, so the Controller default of 5 s applies.
  await settle(4_999);
  expect(FakeSocket.all.length).toBe(before);
  await settle(1);
  await until(() => FakeSocket.all.length === before + 1, 4_000);
}, 10_000);

test("active queue edit holds re-declare after socket reconnect until cleared", async () => {
  const first = FakeSocket.all.at(-1)!;
  first.accept();
  first.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
  store.setQueueEditing("s-hold", "q-42");
  const initialFrames = first.sent.map((raw) => JSON.parse(raw))
    .filter((f) => f.type === "set_queue_editing" && f.session_id === "s-hold");
  expect(initialFrames).toEqual([
    expect.objectContaining({ type: "set_queue_editing", session_id: "s-hold", id: "q-42", token: expect.any(String) }),
  ]);

  // Drop and reconnect: the store must automatically re-declare the active hold.
  const before = FakeSocket.all.length;
  first.drop();
  const reconnected = await fireScheduledRetry(before);
  reconnected.accept();
  reconnected.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
  const replayedFrames = reconnected.sent.map((raw) => JSON.parse(raw))
    .filter((f) => f.type === "set_queue_editing" && f.session_id === "s-hold");
  expect(replayedFrames).toEqual([
    expect.objectContaining({ type: "set_queue_editing", session_id: "s-hold", id: "q-42", token: expect.any(String) }),
  ]);
  expect(replayedFrames[0].token).not.toBe(initialFrames[0].token);

  // Clearing the hold stops future replays.
  store.setQueueEditing("s-hold", null);
  const beforeClear = FakeSocket.all.length;
  reconnected.drop();
  const afterClear = await fireScheduledRetry(beforeClear);
  afterClear.accept();
  afterClear.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
  const clearedFrames = afterClear.sent.map((raw) => JSON.parse(raw))
    .filter((f) => f.type === "set_queue_editing" && f.session_id === "s-hold");
  expect(clearedFrames).toEqual([]);
}, 15_000);

test("session_updated and session_removed incrementally update live store sessions", async () => {
  const socket = FakeSocket.all.at(-1)!;
  socket.accept();
  const base = {
    provider: "codex",
    machine_id: "hawk",
    cwd: "/tmp",
    origin: "web",
    paused: false,
    context_used: 0,
    context_size: 0,
  };
  socket.receive({
    type: "sessions",
    sessions: [
      { ...base, id: "delta-1", title: "First", status: "running" },
      { ...base, id: "delta-2", title: "Second", status: "running" },
    ],
  });
  socket.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
  await settle(25);
  expect(store.currentSessions().map((s) => `${s.id}:${s.status}`)).toEqual([
    "delta-1:running",
    "delta-2:running",
  ]);

  socket.receive({
    type: "session_updated",
    session: { ...base, id: "delta-1", title: "First", status: "busy", context_used: 4200, context_size: 200000 },
  });
  socket.receive({
    type: "session_updated",
    session: { ...base, id: "delta-3", title: "Third", status: "starting" },
  });
  await settle(25);
  expect(store.currentSessions().map((s) => `${s.id}:${s.status}:${s.context_used}`)).toEqual([
    "delta-1:busy:4200",
    "delta-2:running:0",
    "delta-3:starting:0",
  ]);

  const records = new Map<string, string>();
  const fakeStorage: Storage = {
    get length() {
      return records.size;
    },
    key: (index: number) => [...records.keys()][index] ?? null,
    getItem: (key: string) => records.get(key) ?? null,
    setItem: (key: string, value: string) => {
      records.set(key, value);
    },
    removeItem: (key: string) => {
      records.delete(key);
    },
    clear: () => {
      records.clear();
    },
  };
  const previousStorage = globals.localStorage;
  globals.localStorage = fakeStorage;
  try {
    fakeStorage.setItem(
      "matrix:composer-draft:delta-2",
      JSON.stringify({ text: "bye", attachments: [] }),
    );
    fakeStorage.setItem(
      "matrix:composer-draft:other-tab-unseen",
      JSON.stringify({ text: "keep me", attachments: [] }),
    );
    const goneEditKey = `matrix:pending-edit:${JSON.stringify(["delta-2", "draft", "row-1"])}`;
    const keptEditKey = `matrix:pending-edit:${JSON.stringify(["other-tab-unseen", "draft", "row-2"])}`;
    fakeStorage.setItem(goneEditKey, JSON.stringify({ text: "drop" }));
    fakeStorage.setItem(keptEditKey, JSON.stringify({ text: "preserve" }));

    socket.receive({ type: "session_removed", session_id: "delta-2" });
    await settle(25);
    expect(store.currentSessions().map((s) => s.id)).toEqual(["delta-1", "delta-3"]);
    // Individual removal deletes only the removed session's draft and pending
    // edits, never another tab's buffers for a session this tab has not seen.
    expect(fakeStorage.getItem("matrix:composer-draft:delta-2")).toBeNull();
    expect(fakeStorage.getItem("matrix:composer-draft:other-tab-unseen")).not.toBeNull();
    expect(fakeStorage.getItem(goneEditKey)).toBeNull();
    expect(fakeStorage.getItem(keptEditKey)).not.toBeNull();
  } finally {
    globals.localStorage = previousStorage;
  }
});

test("stale replica trims only cached prefix without dropping live events or resurrecting clears", async () => {
  const socket = FakeSocket.all.at(-1)!;
  const sessionId = "delta-replica-trim";
  await database.cache({ kind: "session", session: sessionId, state: "tail" }).save({
    receivedAt: Date.now() - 60_000,
    lastSeq: 1,
    reachedStart: false,
    events: [
      {
        session_id: sessionId,
        seq: 1,
        kind: "update",
        update: {
          sessionUpdate: "agent_message_chunk",
          messageId: "stale-msg",
          content: { type: "text", text: "stale" },
        },
      },
    ],
  });
  store.openSession(sessionId);
  await settle(25);
  // Newer live WS event arrives after the stale replica was painted.
  socket.receive({
    type: "event",
    envelope: {
      session_id: sessionId,
      seq: 102,
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        messageId: "live-msg",
        content: { type: "text", text: "after" },
      },
    },
  });
  await settle(25);
  // Snapshot for [100..101] drops stale prefix seq=1 without paging history,
  // while keeping newer live event seq=102 intact.
  socket.receive({
    type: "snapshot",
    session_id: sessionId,
    reached_start: false,
    events: [
      {
        session_id: sessionId,
        seq: 100,
        kind: "update",
        update: { sessionUpdate: "user_message_chunk", content: { type: "text", text: "hi" } },
      },
      {
        session_id: sessionId,
        seq: 101,
        kind: "update",
        update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "reply" } },
      },
    ],
  });
  await settle(25);
  expect((store.canonicalTimeline(sessionId) ?? []).map((e) => e.seq)).toEqual([100, 101, 102]);

  // A live context_cleared arriving while an older pre-clear snapshot is in
  // flight must never resurrect cleared rows.
  socket.receive({
    type: "event",
    envelope: {
      session_id: sessionId,
      seq: 150,
      kind: "update",
      update: { sessionUpdate: "context_cleared" },
    },
  });
  socket.receive({
    type: "snapshot",
    session_id: sessionId,
    reached_start: true,
    events: [
      {
        session_id: sessionId,
        seq: 100,
        kind: "update",
        update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "ghost" } },
      },
    ],
  });
  await settle(25);
  expect((store.canonicalTimeline(sessionId) ?? []).map((e) => e.seq)).toEqual([150]);
});

for (const matchingRecovery of [true, false]) {
  test(matchingRecovery
    ? "a matching server recovery draft retires a departed Send now bubble on resync"
    : "a different recovery draft does not retire the Send now bubble; its watchdog still ends escapable", async () => {
    const sessionId = `s-parked-send-${matchingRecovery}`;
    const text = "doc lacks syntax highlighting";
    const content = [{ type: "text", text }];
    let version = 0;
    const queuePatch = (socket: FakeSocket, value: unknown, confirmed: string[], resync = false): void => {
      socket.receive({ type: "sync_patch", state: `queue:${sessionId}`, version: ++version, value, confirmed, resync });
    };
    const bubbles = (): string[] =>
      (storeState.rt.state.optimisticMessages.get(sessionId) ?? []).map((row) => `${row.cmid}:${row.status}`);
    const first = FakeSocket.all.at(-1)!;
    first.receive({
      type: "sessions",
      sessions: [{
        id: sessionId, title: "Parked", status: "busy", provider: "antigravity", machine_id: "ovh",
        cwd: "/tmp", origin: "web", paused: false, context_used: 0, context_size: 0,
      }],
    });
    const cmid = `c-parked-original-${matchingRecovery}`;
    queuePatch(first, { queue: [{ id: "q1", text, content, cmid }], drafts: [] }, [cmid]);
    await settle(25);
    void store.requestSendQueued(sessionId, "q1").catch(() => undefined);
    await settle(50);
    expect(first.sent.map((raw) => JSON.parse(raw)).some((frame) =>
      frame.type === "request_send_queued" && frame.id === "q1"
    )).toBe(true);
    expect(bubbles()).toEqual([`${cmid}:sending`]);
    // The Hub hands the row to the agent: the transition settles, the bubble
    // now waits for its echo.
    queuePatch(first, { queue: [], drafts: [] }, []);
    await settle(25);
    expect(bubbles()).toEqual([`${cmid}:sending`]);

    // The Machine drops before the echo; the Hub parks the prompt as a
    // `recovery-*` draft (no cmid) and confirms the original cmid once, while
    // this tab's socket is down. The reconnect resync carries only the cmids the
    // lists hold, so no later frame names the original send again.
    const before = FakeSocket.all.length;
    first.drop();
    const second = await fireScheduledRetry(before);
    second.accept();
    const recoveredText = matchingRecovery ? text : "a different parked message";
    const draft = { id: "recovery-1", text: recoveredText, content: [{ type: "text", text: recoveredText }] };
    queuePatch(second, { queue: [], drafts: [draft] }, [], true);
    second.receive({ type: "bootstrap_complete" });
    await until(() => store.getSyncStatus().phase === "live");
    await settle(25);
    if (matchingRecovery) {
      expect(bubbles()).toEqual([]);
      expect(storeState.optTimers.has(cmid)).toBe(false);
      expect(storeState.rt.state.drafts.get(sessionId)?.map((row) => row.id)).toEqual([draft.id]);
      return;
    }
    expect(bubbles()).toEqual([`${cmid}:sending`]);

    // Watchdog totality: the echo deadline owns the bubble and ends it in the
    // escapable failed phase instead of an immortal "Sending…".
    await settle(180_000);
    expect(bubbles()).toEqual([`${cmid}:failed`]);

    // Retry replays the original cmid; the Hub's duplicate receipt retires it.
    store.retryMessage(sessionId, cmid);
    expect(second.sent.map((raw) => JSON.parse(raw)).some((frame) =>
      frame.type === "submit" && frame.cmid === cmid
    )).toBe(true);
    queuePatch(second, { queue: [], drafts: [draft] }, [cmid]);
    await settle(25);
    expect(bubbles()).toEqual([]);
  }, 20_000);
}

for (const alreadyVisible of [true, false]) {
  test(alreadyVisible
    ? "saving a failed transcript delivery skips the already-present anonymous recovery draft"
    : "a racing server park confirms the browser recovery add without a second draft", async () => {
    const sessionId = `s-save-recovered-${alreadyVisible}`;
    const cmid = `c-save-recovered-${alreadyVisible}`;
    const text = "按你建议做";
    const socket = FakeSocket.all.at(-1)!;
    socket.receive({
      type: "sessions",
      sessions: [{
        id: sessionId, title: "Recovered", status: "running", provider: "antigravity", machine_id: "ovh",
        cwd: "/tmp", origin: "web", paused: false, context_used: 0, context_size: 0,
      }],
    });
    socket.receive({
      type: "sync_patch", state: `queue:${sessionId}`, version: 1, value: { queue: [], drafts: [] },
      confirmed: [], resync: true,
    });
    await settle(25);
    await storeState.rt.ops.qAdd("transcript", sessionId, text, [], { cmid });
    await settle(25);
    expect(socket.sent.map((raw) => JSON.parse(raw)).some((frame) =>
      frame.type === "submit" && frame.cmid === cmid
    )).toBe(true);

    // The Controller's one-shot original cmid confirmation was missed, but
    // the server recovery draft is in the resynced list at the failure deadline.
    const parkReceipt = (confirmed: string[]): void => socket.receive({
      type: "sync_patch", state: `queue:${sessionId}`, version: 2,
      value: { queue: [], drafts: [{ id: "recovery-q8849", text, content: [{ type: "text", text }] }] },
      confirmed, resync: true,
    });
    if (alreadyVisible) parkReceipt([]);
    await settle(25);
    expect(storeState.qClients.get(sessionId)?.pending().some((m) => m.id === cmid)).toBe(true);
    queueCore.failDelivery(sessionId, [cmid]);
    const saving = queueCore.saveRecoveredSendAsDraft(sessionId, cmid);
    const creationSent = (): boolean => socket.sent.map((raw) => JSON.parse(raw)).some((frame) =>
      frame.type === "add_draft" && frame.cmid === `recovery-${cmid}`
    );
    if (!alreadyVisible) {
      // The server parked first, but its row was not visible when the browser
      // started saving. The addressed alias receipt must settle this local add.
      await until(creationSent);
      parkReceipt([cmid, `recovery-${cmid}`]);
    }
    expect(await saving).toBe(true);
    await settle(25);
    expect(creationSent()).toBe(!alreadyVisible);
    expect(storeState.rt.state.drafts.get(sessionId)?.map((row) => row.id)).toEqual(["recovery-q8849"]);
    expect(storeState.rt.state.optimisticMessages.get(sessionId) ?? []).toEqual([]);
    expect(storeState.qClients.get(sessionId)?.pending()).toEqual([]);
  });
}

test("bootstrap watchdog retires a stalled socket into one automatic backoff", async () => {
  const before = FakeSocket.all.length;
  store.retrySyncNow();
  await until(() => FakeSocket.all.length === before + 1);
  const stalled = FakeSocket.all.at(-1)!;
  stalled.accept();
  const admission = Promise.withResolvers<realDatabase.SyncDataset>();
  const lookup = spyOn(database, "connection").mockImplementationOnce(() => admission.promise);
  await settle(11_999);
  expect(FakeSocket.all.length).toBe(before + 1);
  await settle(1);
  expect(stalled.readyState).toBe(FakeSocket.CLOSED);
  expect(FakeSocket.all.length).toBe(before + 1);
  recoverSocket("liveness_stale");
  recoverSocket("delivery_unconfirmed");
  connect();
  await settle(10);
  expect(FakeSocket.all.length).toBe(before + 1);
  admission.resolve(dataset);
  lookup.mockRestore();
  await until(() => store.getSyncStatus().retryAt !== undefined);
  const retryAt = store.getSyncStatus().retryAt!;
  // The failed socket's late close and automatic recovery hints must not
  // cancel the countdown or dispatch another connection ahead of it.
  stalled.drop();
  recoverSocket("liveness_stale");
  recoverSocket("delivery_unconfirmed");
  await settle(retryAt - virtualNow - 1);
  expect(FakeSocket.all.length).toBe(before + 1);
  expect(store.getSyncStatus().retryAt).toBe(retryAt);
  await settle(1);
  await until(() => FakeSocket.all.length === before + 2);
}, 15_000);

test("a failed foreground liveness probe and a stuck upgrade both back off", async () => {
  const live = FakeSocket.all.at(-1)!;
  live.accept();
  live.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
  const before = FakeSocket.all.length;
  recoverSocket("foreground_stale");
  expect(live.sent.some((raw) => JSON.parse(raw).type === "connection_probe")).toBe(true);
  await settle(7_999);
  expect([live.readyState, storeState.outage.failures]).toEqual([FakeSocket.OPEN, 0]);
  await settle(1);
  expect([live.readyState, storeState.outage.failures, FakeSocket.all.length]).toEqual([FakeSocket.CLOSED, 1, before]);
  live.drop();
  expect(storeState.outage.failures).toBe(1);
  const stuck = await fireScheduledRetry(before);
  // FakeSocket.close does not invoke onclose: the guard retires the attempt.
  await settle(8_000);
  expect([stuck.readyState, FakeSocket.all.length]).toEqual([FakeSocket.CLOSED, before + 1]);
  stuck.drop();
  await fireScheduledRetry(before + 1);
}, 15_000);

// Hidden tabs throttle timers; silence while hidden must not tear down an open socket.
test("hidden tab silence defers liveness teardown and clean 1001 caps accumulated backoff", async () => {
  const live = FakeSocket.all.at(-1)!;
  live.accept();
  live.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
  const doc = globals.document as { visibilityState: string; hidden: boolean };
  doc.visibilityState = "hidden";
  doc.hidden = true;
  const before = FakeSocket.all.length;
  try {
    await settle(90_000);
    expect([live.readyState, FakeSocket.all.length]).toEqual([FakeSocket.OPEN, before]);
  } finally {
    doc.visibilityState = "visible";
    doc.hidden = false;
  }
  // Drive backoff high with brief abnormal drops, then verify clean 1001 caps to <= 2s.
  let current = live;
  for (let i = 0; i < 4; i++) {
    const count = FakeSocket.all.length;
    current.drop(1006, false);
    current = await fireScheduledRetry(count);
    current.accept();
    current.receive({ type: "bootstrap_complete" });
    await until(() => store.getSyncStatus().phase === "live");
  }
  const beforeReload = FakeSocket.all.length;
  current.drop(1001, true);
  await until(() => store.getSyncStatus().retryAt !== undefined);
  expect(store.getSyncStatus().retryAt! - virtualNow).toBeLessThanOrEqual(2_000);
  await fireScheduledRetry(beforeReload);
}, 15_000);

async function goLive(socket: FakeSocket): Promise<void> {
  socket.accept();
  socket.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
}

test("a phone that resumes into a dead socket reconnects at once despite grown backoff", () => withClock(async (advance) => {
  await goLive(FakeSocket.all.at(-1)!);
  // Several short visits: every resume finds the socket already gone.
  for (let i = 0; i < 5; i++) {
    await advance(10_000);
    const before = FakeSocket.all.length;
    const live = FakeSocket.all.at(-1)!;
    recoverSocket("apple_foreground");
    live.drop();
    await advance(250);
    await until(() => FakeSocket.all.length === before + 1);
    // Duplicate events of the same return cannot add a second socket.
    recoverSocket("network_online");
    recoverSocket("apple_foreground");
    await advance(100);
    expect(FakeSocket.all.length).toBe(before + 1);
    await goLive(FakeSocket.all.at(-1)!);
  }
}), 15_000);

test("an HTTP answer ends one backoff wait; a server that refuses sockets is not stormed", () => withClock(async (advance) => {
  const answer = async (): Promise<void> => {
    const { createHttpClient } = await import("./api/httpClient.ts");
    await createHttpClient({ request: (async () => new Response(null, { status: 204 })) as unknown as typeof fetch })("/api/usage");
  };
  await advance(10_000);
  let before = FakeSocket.all.length;
  recoverSocket("apple_foreground");
  FakeSocket.all.at(-1)!.drop();
  await advance(250);
  await until(() => FakeSocket.all.length === before + 1);
  // The attempt at once still found no network. The first answer proves it.
  FakeSocket.all.at(-1)!.drop();
  for (let i = 0; i < 50 && store.getSyncStatus().retryAt === undefined; i++) await advance(100);
  expect(store.getSyncStatus().retryAt! - virtualNow).toBeGreaterThan(1_000);
  await answer();
  await advance(250);
  await until(() => FakeSocket.all.length === before + 2);
  // From here HTTP answers all the time, but every socket is refused.
  before = FakeSocket.all.length;
  for (let ms = 0; ms < 60_000; ms += 500) {
    const socket = FakeSocket.all.at(-1)!;
    if (socket.readyState !== FakeSocket.CLOSED) socket.drop();
    await answer();
    await advance(500);
  }
  expect(FakeSocket.all.length - before).toBeLessThanOrEqual(10);
  store.retrySyncNow();
  await until(() => FakeSocket.all.at(-1)!.readyState === FakeSocket.CONNECTING);
}), 30_000);

test("a reply split by a subagent row stays whole after reconnecting, and one late read settles a doubt",
  () => runSplitReply(store, goLive, fireScheduledRetry), 15_000);

// Last: an auth-required close pauses until the sign-in cookie changes.
test("an auth-required close pauses reconnecting until sign-in changes", async () => {
  const current = FakeSocket.all.at(-1)!;
  current.accept();
  current.receive({ type: "bootstrap_complete" });
  await until(() => store.getSyncStatus().phase === "live");
  const before = FakeSocket.all.length;
  current.drop(4001);
  await until(() => store.getSyncStatus().phase === "auth_required");
  await settle(1_500);
  store.retrySyncNow();
  await settle(200);
  expect(FakeSocket.all.length).toBe(before);
  expect(store.getSyncStatus().phase).toBe("auth_required");
});
