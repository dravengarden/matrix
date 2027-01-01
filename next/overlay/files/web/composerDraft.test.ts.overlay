import { expect, test } from "bun:test";
import type { Attachment } from "./src/attachments";
import type { Draft } from "./src/draftStore";

const old = "check ![a.png](matrix-att:img1)";
const text = old + " ![b.png](matrix-att:att2)";
const image = (id: string): Attachment => ({
  id, name: id + ".png", mimeType: "image/png", isImage: true,
  block: { type: "image", data: "cGl4ZWw=", mimeType: "image/png" },
});
const first = image("img1");
const second = image("att2");
const sessions = ["n-switch", "n-fullscreen"];
const records = new Map(sessions.map(session => ["matrix:composer-draft:" + session,
  JSON.stringify({ text: old, attachments: [], attachmentsInDatabase: true })]));
Object.assign(globalThis, {
  matrixOnlyNew: true,
  localStorage: {
    get length() { return records.size; },
    key: (i: number) => [...records.keys()][i] ?? null,
    getItem: (key: string) => records.get(key) ?? null,
    setItem: (key: string, value: string) => records.set(key, value),
    removeItem: (key: string) => records.delete(key),
  },
});
const { getDraft, setDraft, subscribeDraftRestore, removeCardToken, handOffSettledAttachments } = await import("./composerDraft");
const { attachDraftDatabase, announceDraft } = await import("./src/draftStore");

test("an old inline picture survives a session switch and full screen remount while its bytes are pending", async () => {
  const read = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const restored = Promise.withResolvers<void>();
  attachDraftDatabase({
    cacheSessions: async () => sessions,
    cache: () => ({
      load: async () => {
        read.resolve();
        await release.promise;
        return { text: old, attachments: [first], savedAt: 1 };
      },
      save: async () => {},
      update: async () => {},
      discard: async () => {},
    }),
  });
  await read.promise;
  const premature: string[] = [];
  const stops = sessions.map(session => {
    expect(getDraft(session)).toEqual({ text: old, attachments: [] });
    setDraft(session, { text, attachments: [second] });
    if (session === "n-switch") getDraft("n-other");
    const seed = getDraft(session);
    return subscribeDraftRestore(session, (draft: Draft) => {
      if (!draft.attachments.some(a => a.id === first.id)) {
        premature.push(session);
        setDraft(session, { ...draft, text: text.slice(old.length) });
      }
      if (session === "n-fullscreen" && draft.attachments.includes(first)) restored.resolve();
    }, seed.attachments, seed.attachments);
  });
  release.resolve();
  try {
    expect(premature).toEqual([]);
    await restored.promise;
    for (const session of sessions) expect(getDraft(session)).toEqual({ text, attachments: [second, first] });
  } finally {
    for (const stop of stops) stop();
  }
});

test("mount adopts only arrivals since render and leaves local writes alone", () => {
  const session = "n-mount";
  for (const own of [true, false]) {
    setDraft(session, { text, attachments: [] });
    const seed = getDraft(session);
    let held = own ? [second] : [];
    setDraft(session, { text, attachments: [second] });
    if (!own) announceDraft(session);
    let calls = 0;
    const stop = subscribeDraftRestore(session, (draft: Draft) => {
      calls++;
      held = draft.attachments;
    }, seed.attachments, held);
    stop();
    expect(calls).toBe(own ? 0 : 1);
    setDraft(session, { text, attachments: held });
    expect(getDraft(session).attachments).toEqual([second]);
  }
});

test("catch-up skips both seeded and locally staged IDs and cannot remove tokens", () => {
  const session = "n-mixed";
  const incoming = image("from-storage");
  setDraft(session, { text, attachments: [first, second, incoming] });
  const events: string[][] = [];
  const stop = subscribeDraftRestore(session, (draft, cleanup = true) => {
    events.push([String(cleanup), ...draft.attachments.map(file => file.id)]);
  }, [first], [second]);
  try {
    setDraft(session, { text, attachments: [second] });
    announceDraft(session);
    setDraft(session, { text, attachments: [first, second] });
    announceDraft(session);
    expect(events).toEqual([
      ["false", incoming.id],
      ["false", second.id],
      ["true", first.id, second.id],
    ]);
  } finally {
    stop();
  }
});

test("card removal targets one ID even with another picture pending", () => {
  let stored = text;
  let shown = text;
  const editor = {
    applyRemoteText(next: string) { shown = next; return true; },
    deleteImage() { throw Error("unexpected fallback"); },
  };
  removeCardToken(second.id, text, editor, next => { stored = next; });
  expect(stored).toBe(old + " ");
  expect(shown).toBe(stored);
});

test("late bytes respect a removal, including a file and a reloaded edited mirror", async () => {
  const { mergeRestoredDraft } = await import("./draftArrival");
  const file = { ...second, isImage: false };
  const record = { text, attachments: [first, file], savedAt: 1 };
  const live = { text: old, attachments: [], attachmentsInDatabase: true };
  for (const hydrated of [text, old]) {
    expect(mergeRestoredDraft(live, record, hydrated)?.attachments).toEqual([first]);
  }
  // A read for the first image cannot settle the second paste.
  const typing = { ...live, text };
  expect(mergeRestoredDraft(typing, { text: old, attachments: [first], savedAt: 1 }, old))
    .toEqual({ text, attachments: [first] });
  expect(mergeRestoredDraft(typing, null, old)?.text).toContain("matrix-att:att2");
  const session = "n-encoding";
  setDraft(session, { text: old, attachments: [] });
  handOffSettledAttachments(session, [{ ...second, pending: true }], [second]);
  expect(getDraft(session)).toEqual({ text: old, attachments: [] });
  handOffSettledAttachments(session, [{ ...first, pending: true }], [first]);
  expect(getDraft(session).attachments).toEqual([first]);
  setDraft(session, { text: "", attachments: [] });
  handOffSettledAttachments(session, [{ ...first, pending: true }], [first]);
  expect(getDraft(session)).toEqual({ text: "", attachments: [] });
});

test("without the new adapter the original subscription only delivers future events", () => {
  Reflect.deleteProperty(globalThis, "matrixOnlyNew");
  const session = "n-legacy";
  setDraft(session, { text, attachments: [first] });
  let calls = 0;
  const stop = subscribeDraftRestore(session, () => { calls++; }, [], []);
  try {
    expect(calls).toBe(0);
    announceDraft(session);
    expect(calls).toBe(1);
  } finally {
    stop();
  }
});
