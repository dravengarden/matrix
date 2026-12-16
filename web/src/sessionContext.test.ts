import { afterEach, expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { PREFERENCES_CHANGED } from "./aboutPreferences";
import { derive } from "./derive";
import { composerDraftIsEmpty, getDraft, setDraft } from "./draftStore";
import { NextAgentCue } from "./NextAgentCue";
import { restoreCancelledHandoffDrafts } from "./SessionHandoffCancel";
import { isSessionRemoved } from "./removedSessionFence";
import {
  announceContext,
  CONTEXT_CHANGED,
  evictSessionContext,
  invalidateReferencingContexts,
  loadSessionContext,
  openContextDestination,
  requireCurrentAgentContext,
  saveSessionContext,
  subscribeSessionContext,
  sendWithContext,
  withoutAgentSwitch,
  type SessionContext,
} from "./sessionContext";
import { sendStagedQueuePrompt } from "./stagedQueuePrompt";
import { qClients, rt } from "./store/state";
import type { Envelope } from "./protocol";

const fetchOriginal = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = fetchOriginal;
});

test("plain HTTP failures allow a corrected send while successful handoffs leave the source usable", async () => {
  const context = {
    revision: 1,
    applied_revision: 0,
    sources: [],
    next_agent: null,
    delivery: null,
  };
  let status = 413;
  let posts = 0;
  globalThis.fetch = ((_input: RequestInfo | URL, init?: RequestInit) => {
    if (!init?.method) return Promise.resolve(Response.json(context));
    posts++;
    if (status !== 200) {
      return Promise.resolve(new Response("Payload too large", { status }));
    }
    return Promise.resolve(Response.json({ ...context, revision: 2 }));
  }) as typeof fetch;
  await loadSessionContext("plain-http-failure");
  await expect(sendWithContext("plain-http-failure", "large", [])).rejects
    .toThrow("too large");
  status = 403;
  await expect(sendWithContext("plain-http-failure", "corrected", [])).rejects
    .toThrow("HTTP 403");
  expect(posts).toBe(2);
  status = 200;
  await saveSessionContext("plain-http-failure", {
    revision: 1,
    sources: [],
    next_agent: null,
  });
  globalThis.fetch = (() =>
    Promise.resolve(Response.json({
      revision: 2,
      applied_revision: 2,
      sources: [],
      next_agent: null,
      delivery: {
        operation: "accepted",
        session_id: "different-session",
        state: "accepted",
      },
    }))) as typeof fetch;
  await expect(sendWithContext("plain-http-failure", "keep working here", []))
    .rejects.toThrow("previous message");
  expect(await sendWithContext("plain-http-failure", "keep working here", []))
    .toBe(false);
});

test("context bootstrap does not swallow or duplicate the user's message", () => {
  const reminder =
    '<system-reminder>\nLinked Cowboy sessions: [{"session_id":"old","before":9}]\nRead evidence.\n</system-reminder>';
  // The links follow the first dispatched authored prompt, which may be an
  // ordinary composer message when the queued bootstrap was removed.
  for (
    const [cmid, texts] of [
      ["context-once", [reminder, "Continue with this fix"]],
      ["context-once", [reminder + "Continue with this fix"]],
      ["c-composer", [reminder, "Continue with this fix"]],
      ["c-composer", [reminder + "Continue with this fix"]],
    ] as const
  ) {
    const timeline: Envelope[] = texts.map((text, index) => ({
      session_id: "new",
      seq: index + 1,
      kind: "update",
      cmid,
      update: {
        sessionUpdate: "user_message_chunk",
        content: { type: "text", text },
      },
    }));
    const items = derive(timeline);
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({
      kind: "message",
      role: "user",
      origin: { actor: "human" },
      chunks: [{ type: "text", text: "Continue with this fix" }],
    });
  }
});

test("ordinary sessions preserve the existing send path without extra HTTP", async () => {
  globalThis.fetch = (() => {
    throw new Error("Unexpected network request");
  }) as typeof fetch;
  expect(await sendWithContext("ordinary-no-context", "hello", [])).toBe(false);
});

test("concurrent context reads share one request", async () => {
  let reads = 0;
  globalThis.fetch = (() => {
    reads++;
    return Promise.resolve(Response.json({ revision: 0 }));
  }) as typeof fetch;
  await Promise.all([
    loadSessionContext("read-shared"),
    loadSessionContext("read-shared"),
  ]);
  expect(reads).toBe(1);
});

test("a change during an in-flight read cannot hide the newer revision", async () => {
  const previous = Promise.withResolvers<Response>();
  let reads = 0;
  globalThis.fetch = (() => {
    reads++;
    return reads === 1
      ? previous.promise
      : Promise.resolve(Response.json({ revision: 2 }));
  }) as typeof fetch;
  const old = loadSessionContext("read-race");
  announceContext("read-race");
  const current = loadSessionContext("read-race");
  previous.resolve(Response.json({ revision: 1 }));
  const snapshots = await Promise.all([old, current]);
  expect(snapshots.map((snapshot) => snapshot.revision)).toEqual([2, 2]);
});

test("unknown sends retain their operation and never send edited text", async () => {
  const context: SessionContext = {
    revision: 1,
    applied_revision: 0,
    sources: [],
    next_agent: null,
    source_sessions: [],
    max_sources: 32,
    delivery: null,
  };
  const requests: { operation: string; text: string }[] = [];
  globalThis.fetch = ((_input: RequestInfo | URL, init?: RequestInit) => {
    if (!init?.method) return Promise.resolve(Response.json(context));
    requests.push(JSON.parse(String(init.body)));
    return Promise.reject(new TypeError("Lost response"));
  }) as typeof fetch;
  await loadSessionContext("uncertain-send");
  await expect(sendWithContext("uncertain-send", "once", [])).rejects.toThrow(
    "Lost response",
  );
  await expect(sendWithContext("uncertain-send", "changed", [])).rejects
    .toThrow("unresolved");
  await expect(sendWithContext("uncertain-send", "once", [])).rejects.toThrow(
    "Lost response",
  );
  expect(requests).toHaveLength(2);
  expect(requests[0]!.operation).toBe(requests[1]!.operation);
});

test("going back from a staged agent keeps independent links", () => {
  expect(withoutAgentSwitch({ sources: ["self", "other"] }, "self")).toEqual({
    sources: ["other"],
    next_agent: null,
  });
});

test("unchanged preferences resync skips only after a successful read and retries failures", async () => {
  const announced: (string | null)[] = [];
  const listener = (event: Event) => {
    announced.push((event as CustomEvent<string | null>).detail);
  };
  let failNext = true;
  globalThis.fetch = (() => {
    if (failNext) return Promise.reject(new TypeError("offline"));
    return Promise.resolve(Response.json({
      revision: 1,
      applied_revision: 1,
      sources: [],
      next_agent: null,
      delivery: {
        operation: "op-1",
        session_id: "s-dest",
        state: "cancelled",
        returned: { source_session_id: "resync-dedupe", text: "huge", content: [{ type: "image" }] },
      },
    }));
  }) as typeof fetch;
  globalThis.addEventListener(CONTEXT_CHANGED, listener);
  try {
    globalThis.dispatchEvent(
      new CustomEvent(PREFERENCES_CHANGED, {
        detail: { "session_context:resync-dedupe": 4 },
      }),
    );
    await expect(loadSessionContext("resync-dedupe")).rejects.toThrow("offline");
    // Reconnect announcing the same revision must retry because the prior GET failed.
    globalThis.dispatchEvent(
      new CustomEvent(PREFERENCES_CHANGED, {
        detail: { "session_context:resync-dedupe": 4 },
      }),
    );
    failNext = false;
    await loadSessionContext("resync-dedupe");
    // Now that rev 4 succeeded, another reconnect announcing rev 4 is skipped.
    globalThis.dispatchEvent(
      new CustomEvent(PREFERENCES_CHANGED, {
        detail: { "session_context:resync-dedupe": 4 },
      }),
    );
    // A newer revision announces a real change.
    globalThis.dispatchEvent(
      new CustomEvent(PREFERENCES_CHANGED, {
        detail: { "session_context:resync-dedupe": 8 },
      }),
    );
    // Blanket invalidation (undefined detail) refreshes every listener.
    globalThis.dispatchEvent(new CustomEvent(PREFERENCES_CHANGED));
    evictSessionContext("resync-dedupe");
  } finally {
    globalThis.removeEventListener(CONTEXT_CHANGED, listener);
  }
  expect(announced).toEqual(["resync-dedupe", "resync-dedupe", "resync-dedupe", null]);
});

test("invalidateReferencingContexts refreshes cached views referencing a changed linked session", async () => {
  const announced: (string | null)[] = [];
  const listener = (event: Event) => {
    announced.push((event as CustomEvent<string | null>).detail);
  };
  globalThis.fetch = ((input: RequestInfo | URL) => {
    const url = String(input);
    const isReader = url.includes("reader-sess");
    return Promise.resolve(Response.json({
      revision: 1,
      applied_revision: 1,
      sources: isReader ? ["linked-src"] : [],
      source_sessions: isReader ? [{ id: "linked-src", available: false }] : [],
      links: isReader ? [{ id: "linked-src", available: false, title: "Old", before: 42 }] : [],
      next_agent: null,
      delivery: null,
      max_sources: 32,
    }));
  }) as typeof fetch;
  globalThis.dispatchEvent(
    new CustomEvent(PREFERENCES_CHANGED, {
      detail: { "session_context:reader-sess": 1 },
    }),
  );
  await loadSessionContext("reader-sess");
  // Evict reader-sess from the 64-entry display LRU; mounted dependencies must survive.
  for (let i = 0; i < 66; i += 1) {
    const filler = `filler-ctx-${String(i)}`;
    globalThis.dispatchEvent(
      new CustomEvent(PREFERENCES_CHANGED, {
        detail: { [`session_context:${filler}`]: 1 },
      }),
    );
    await loadSessionContext(filler);
  }
  globalThis.addEventListener(CONTEXT_CHANGED, listener);
  try {
    invalidateReferencingContexts("unrelated-session");
    invalidateReferencingContexts(["linked-src"]);
    evictSessionContext("reader-sess");
    for (let i = 0; i < 66; i += 1) evictSessionContext(`filler-ctx-${String(i)}`);
  } finally {
    globalThis.removeEventListener(CONTEXT_CHANGED, listener);
  }
  expect(announced).toEqual(["reader-sess"]);
});

test("first context read revalidates if a returned linked session changed while in flight", async () => {
  const first = Promise.withResolvers<Response>();
  let reads = 0;
  globalThis.fetch = (() => {
    reads += 1;
    return reads === 1
      ? first.promise
      : Promise.resolve(Response.json({
          revision: 1,
          applied_revision: 1,
          sources: ["linked-inflight"],
          source_sessions: [{ id: "linked-inflight", available: true, title: "Fresh" }],
          links: [{ id: "linked-inflight", available: true, title: "Fresh", before: 10 }],
          next_agent: null,
          delivery: null,
          max_sources: 32,
        }));
  }) as typeof fetch;
  globalThis.dispatchEvent(
    new CustomEvent(PREFERENCES_CHANGED, {
      detail: { "session_context:first-read-race": 1 },
    }),
  );
  const pending = loadSessionContext("first-read-race");
  // Linked session changes BEFORE first-read-race's first GET returns.
  invalidateReferencingContexts(["linked-inflight"]);
  first.resolve(Response.json({
    revision: 1,
    applied_revision: 1,
    sources: ["linked-inflight"],
    source_sessions: [{ id: "linked-inflight", available: false }],
    links: [{ id: "linked-inflight", available: false, title: "Stale", before: 10 }],
    next_agent: null,
    delivery: null,
    max_sources: 32,
  }));
  const resolved = await pending;
  expect(reads).toBe(2);
  expect(resolved.links?.[0]?.title).toBe("Fresh");
  evictSessionContext("first-read-race");
});

test("only clean announced context bypasses send revalidation", async () => {
  for (const [name, announced, patch] of [
    ["clean", true, {}],
    ["ownerless", false, {}],
    ["staged", true, { applied_revision: 0 }],
    ["handoff", true, { delivery: { state: "accepted", session_id: "destination", operation: "handoff-cache-test" } }],
    ["preparing", true, { delivery: { state: "preparing" } }],
    ["unknown", true, { delivery: { state: "unknown" } }],
  ] as const) {
    const id = `cached-send-${name}`;
    let reads = 0;
    const notifyRevision = (revision: number) => globalThis.dispatchEvent(
      new CustomEvent(PREFERENCES_CHANGED, { detail: { [`session_context:${id}`]: revision } }),
    );
    globalThis.fetch = (() => {
      reads++;
      // On revalidation the server reports that the change has settled.
      return Promise.resolve(Response.json({
        revision: 1, applied_revision: 1, sources: [], next_agent: null, delivery: null,
        ...(reads === 1 ? patch : {}),
      }));
    }) as typeof fetch;
    try {
      if (announced) notifyRevision(1);
      await loadSessionContext(id);
      expect(await sendWithContext(id, "hello", [])).toBe(false);
      expect(reads).toBe(name === "clean" ? 1 : 2);
      // Re-prime the initial snapshot for the direct-agent guard.
      reads = 0;
      await loadSessionContext(id);
      await requireCurrentAgentContext(id);
      expect(reads).toBe(name === "clean" ? 1 : 2);
      if (name === "clean") {
        notifyRevision(2);
        expect(await sendWithContext(id, "hello", [])).toBe(false);
        expect(reads).toBe(2);
        notifyRevision(3);
        await requireCurrentAgentContext(id);
        expect(reads).toBe(3);
      }
    } finally {
      evictSessionContext(id);
    }
  }
});

test("context subscribers share listeners and receive only relevant announcements", () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "window");
  const target = new EventTarget();
  const adds: string[] = [];
  const removes: string[] = [];
  const add = target.addEventListener.bind(target);
  const remove = target.removeEventListener.bind(target);
  target.addEventListener = (type, listener, options) => {
    adds.push(type);
    add(type, listener, options);
  };
  target.removeEventListener = (type, listener, options) => {
    removes.push(type);
    remove(type, listener, options);
  };
  Object.defineProperty(globalThis, "window", { configurable: true, value: target });
  const received: string[] = [];
  const dispose = [
    subscribeSessionContext("a", () => received.push("a"), true),
    subscribeSessionContext("b", () => received.push("b"), true),
    subscribeSessionContext("a", () => received.push("read")),
  ];
  try {
    expect(adds).toEqual([CONTEXT_CHANGED, PREFERENCES_CHANGED]);
    target.dispatchEvent(new CustomEvent(CONTEXT_CHANGED, { detail: "a" }));
    expect(received.splice(0)).toEqual(["a", "read"]);
    target.dispatchEvent(new CustomEvent(CONTEXT_CHANGED, { detail: "missing" }));
    expect(received).toEqual([]);
    target.dispatchEvent(new CustomEvent(CONTEXT_CHANGED, { detail: null }));
    expect(received.splice(0)).toEqual(["a", "read", "b"]);
    target.dispatchEvent(new Event(PREFERENCES_CHANGED));
    expect(received.splice(0)).toEqual(["a", "b"]);
    dispose[0]?.();
    expect(removes).toEqual([]);
    target.dispatchEvent(new CustomEvent(CONTEXT_CHANGED, { detail: "a" }));
    expect(received).toEqual(["read"]);
  } finally {
    for (const unsubscribe of dispose) unsubscribe();
    if (original) Object.defineProperty(globalThis, "window", original);
    else Reflect.deleteProperty(globalThis, "window");
  }
  expect(removes).toEqual([CONTEXT_CHANGED, PREFERENCES_CHANGED]);
});

test("openContextDestination preserves unsent Composer draft on Replace without marking source removed", () => {
  const src = "draft-carry-src";
  const dst = "draft-carry-dst";
  const existingDst = "draft-carry-occupied";
  const attachment = {
    id: "att-1",
    name: "shot.png",
    mimeType: "image/png",
    size: 3,
    block: { type: "image" as const, mimeType: "image/png", data: "AQID" },
  };
  setDraft(src, { text: "unsent follow-up", attachments: [attachment] });
  setDraft(dst, { text: "", attachments: [] });
  try {
    openContextDestination(
      { operation: "op-carry-1", session_id: dst, state: "accepted" },
      src,
    );
    expect(getDraft(dst)).toEqual({ text: "unsent follow-up", attachments: [attachment] });
    expect(composerDraftIsEmpty(src)).toBe(true);
    expect(isSessionRemoved(src)).toBe(false);

    // Never overwrite a non-empty draft already on the destination.
    setDraft(src, { text: "source text", attachments: [] });
    setDraft(existingDst, { text: "destination text", attachments: [] });
    openContextDestination(
      { operation: "op-carry-2", session_id: existingDst, state: "accepted" },
      src,
    );
    expect(getDraft(existingDst).text).toBe("destination text");
    expect(getDraft(src).text).toBe("source text");

    // Never carry Composer draft for non-accepted receipts (failed, preparing, unknown).
    for (const state of ["failed", "preparing", "unknown"] as const) {
      const target = `draft-carry-${state}`;
      setDraft(src, { text: "keep on source", attachments: [] });
      setDraft(target, { text: "", attachments: [] });
      openContextDestination({ operation: `op-${state}`, session_id: target, state }, src);
      expect(getDraft(src).text).toBe("keep on source");
      expect(composerDraftIsEmpty(target)).toBe(true);
    }

    // Never carry Composer draft when source has handoff_resumed.
    const resumedTarget = "draft-carry-resumed";
    setDraft(src, { text: "written for original agent", attachments: [] });
    setDraft(resumedTarget, { text: "", attachments: [] });
    openContextDestination(
      { operation: "op-resumed", session_id: resumedTarget, state: "accepted" },
      src,
      { sourceHandoffResumed: true },
    );
    expect(getDraft(src).text).toBe("written for original agent");
    expect(composerDraftIsEmpty(resumedTarget)).toBe(true);

    // Carry-followed-by-cancel restores both the cancelled bootstrap prompt and
    // the carried destination Composer draft (with attachments) back to source.
    setDraft(src, { text: "unsent follow-up", attachments: [attachment] });
    setDraft(dst, { text: "", attachments: [] });
    openContextDestination(
      { operation: "op-carry-cancel", session_id: dst, state: "accepted" },
      src,
    );
    expect(getDraft(dst)).toEqual({ text: "unsent follow-up", attachments: [attachment] });
    expect(composerDraftIsEmpty(src)).toBe(true);
    restoreCancelledHandoffDrafts(dst, {
      source_session_id: src,
      text: "bootstrap prompt",
      content: [],
    });
    expect(getDraft(src).text).toBe("bootstrap prompt\n\nunsent follow-up");
    expect(getDraft(src).attachments).toEqual([attachment]);
    expect(composerDraftIsEmpty(dst)).toBe(true);
  } finally {
    setDraft(src, { text: "", attachments: [] });
    setDraft(dst, { text: "", attachments: [] });
    setDraft(existingDst, { text: "", attachments: [] });
    for (const id of [
      "draft-carry-failed",
      "draft-carry-preparing",
      "draft-carry-unknown",
      "draft-carry-resumed",
    ]) {
      setDraft(id, { text: "", attachments: [] });
    }
  }
});

test("sendStagedQueuePrompt and NextAgentCue send queued item with consume_queued_id and carry unsent Composer draft", async () => {
  const src = "queued-replace-src";
  const dst = "queued-replace-dst";
  const queued = [
    { id: "q1", text: "first queued prompt", attachments: [], cmid: "cmid-q1" },
    { id: "q2", text: "second queued prompt", attachments: [], cmid: "cmid-q2" },
  ];
  const prevQueues = new Map(rt.state.queues);
  const prevClient = qClients.get(src);
  const posted: Record<string, unknown>[] = [];
  const context: SessionContext = {
    revision: 3,
    applied_revision: 2,
    sources: [src],
    next_agent: {
      provider: "codex",
      provider_account_id: "default",
      machine_id: "hawk",
      runtime_machine_id: null,
      cwd: "matrix",
      preset: null,
    },
    source_sessions: [],
    max_sources: 32,
    delivery: null,
  };
  globalThis.fetch = ((_input: RequestInfo | URL, init?: RequestInit) => {
    if (!init?.method) return Promise.resolve(Response.json(context));
    posted.push(JSON.parse(String(init.body)) as Record<string, unknown>);
    return Promise.resolve(
      Response.json({
        operation: posted.at(-1)?.operation,
        session_id: dst,
        state: "accepted",
      }),
    );
  }) as typeof fetch;

  rt.state.queues.set(src, queued);
  qClients.set(src, {
    baseValue: () => ({ queue: queued, drafts: [] }),
  } as unknown as NonNullable<typeof prevClient>);
  setDraft(src, { text: "unsent composer text", attachments: [] });
  setDraft(dst, { text: "", attachments: [] });

  try {
    // NextAgentCue shows "Send queued" for BOTH 1 and multiple queued items.
    const multiHtml = renderToStaticMarkup(
      createElement(NextAgentCue, { sessionId: src, revision: 3, label: "Codex" }),
    );
    expect(multiHtml).toContain("Send queued");
    expect(multiHtml).toContain('aria-label="Send queued message to new agent"');
    expect(multiHtml).toContain("2 queued · Codex");

    await sendStagedQueuePrompt(src, 3, queued[0]!);
    expect(posted).toHaveLength(1);
    expect(posted[0]).toMatchObject({
      revision: 3,
      text: "first queued prompt",
      consume_queued_id: "q1",
    });
    expect(getDraft(dst).text).toBe("unsent composer text");
    expect(composerDraftIsEmpty(src)).toBe(true);
  } finally {
    rt.state.queues.clear();
    for (const [k, v] of prevQueues) rt.state.queues.set(k, v);
    if (prevClient) qClients.set(src, prevClient);
    else qClients.delete(src);
    setDraft(src, { text: "", attachments: [] });
    setDraft(dst, { text: "", attachments: [] });
    evictSessionContext(src);
  }
});
