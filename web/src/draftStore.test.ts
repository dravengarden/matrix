import "./uiSignalPorts";
import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import type { Attachment } from "./attachments.ts";
import type { StoredDraft } from "./draftRestore.ts";

type DraftStore = typeof import("./draftStore.ts");

function image(id: string): Attachment {
  return {
    id,
    name: `${id}.png`,
    mimeType: "image/png",
    isImage: true,
    block: { type: "image", data: "cGl4ZWw=", mimeType: "image/png" },
  };
}

const KEY = "matrix:composer-draft:";
const TEXT = "左右边框有点 ![shot](cowboy-att:a1) 更多文字";

function fakeStorage(): Storage & { readonly records: Map<string, string> } {
  const records = new Map<string, string>();
  return {
    records,
    get length(): number {
      return records.size;
    },
    key: (index: number) => [...records.keys()][index] ?? null,
    getItem: (key: string) => records.get(key) ?? null,
    setItem: (key: string, value: string) => void records.set(key, value),
    removeItem: (key: string) => void records.delete(key),
    clear: () => records.clear(),
  };
}

interface Database {
  readonly records: Map<string, StoredDraft>;
  ready: boolean;
  /** Writes are accepted but never reach the disk: the page died first. */
  dropWrites: boolean;
  loads: number;
}

function fakeDatabase(onWrite?: (kind: "save" | "discard") => void): Database &
  Parameters<DraftStore["attachDraftDatabase"]>[0] {
  const state: Database = { records: new Map(), ready: true, dropWrites: false, loads: 0 };
  const tick = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 2));
  const admit = (): void => {
    if (!state.ready) throw new Error("Product dataset requires an authenticated principal");
  };
  return Object.assign(state, {
    cache: <T>(scope: { kind: string; session?: string }) => ({
      load: async (): Promise<T | null> => {
        admit();
        await tick();
        state.loads += 1;
        return (state.records.get(scope.session!) ?? null) as T | null;
      },
      save: async (value: T): Promise<void> => {
        admit();
        await tick();
        await tick();
        if (!state.dropWrites) {
          state.records.set(scope.session!, value as StoredDraft);
          onWrite?.("save");
        }
      },
      discard: async (): Promise<void> => {
        admit();
        await tick();
        if (!state.dropWrites) {
          state.records.delete(scope.session!);
          onWrite?.("discard");
        }
      },
      update: async (merge: (current: T | null) => T | null): Promise<void> => {
        admit();
        await tick();
        const next = merge((state.records.get(scope.session!) ?? null) as T | null);
        if (state.dropWrites) return;
        if (next === null) {
          state.records.delete(scope.session!);
          onWrite?.("discard");
        } else {
          state.records.set(scope.session!, next as StoredDraft);
          onWrite?.("save");
        }
      },
    }),
    cacheSessions: async (): Promise<string[]> => {
      admit();
      await tick();
      return [...state.records.keys()];
    },
  }) as Database & Parameters<DraftStore["attachDraftDatabase"]>[0];
}

let generation = 0;
/** A page load: the module is evaluated again over the same storage. */
async function loadPage(storage: Storage): Promise<DraftStore> {
  (globalThis as { localStorage?: Storage }).localStorage = storage;
  generation += 1;
  return await import(`./draftStore.ts?page=${String(generation)}`) as DraftStore;
}

/** Waits in the database's own small steps: after a stall, one long timer
 * could fire before a chain of short ones had finished. */
async function settle(): Promise<void> {
  for (let step = 0; step < 15; step += 1) {
    await new Promise((resolve) => setTimeout(resolve, 2));
  }
}
const leavePage = (): void => void globalThis.dispatchEvent(new Event("pagehide"));
const mirror = (storage: { records: Map<string, string> }, session: string): unknown =>
  JSON.parse(storage.records.get(KEY + session) ?? "null");

async function writeImageDraft(
  storage: Storage,
  database: ReturnType<typeof fakeDatabase>,
  session: string,
): Promise<void> {
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  page.setDraft(session, { text: TEXT, attachments: [image("a1")] });
  await settle();
  leavePage();
}

test("a pasted image survives a reload that reads the database before the account is bound", async () => {
  const storage = fakeStorage();
  const database = fakeDatabase();
  await writeImageDraft(storage, database, "early");

  // The reloaded page evaluates the store before its account is bound.
  database.ready = false;
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  assertEquals(page.getDraft("early").text, TEXT);

  // The composer mounts meanwhile and writes its seed back, as it always does.
  const seed = page.getDraft("early");
  page.setDraft("early", { text: seed.text, attachments: seed.attachments });
  leavePage();
  assertEquals(mirror(storage, "early"), {
    text: TEXT,
    attachments: [],
    attachmentsInDatabase: true,
  });
  assertEquals(database.records.has("early"), true);

  const restored: string[][] = [];
  page.subscribeDraftRestore("early", (draft) => {
    restored.push(draft.attachments.map((attachment) => attachment.id));
  });
  database.ready = true;
  page.retryDraftRestore();
  await settle();
  assertEquals(page.getDraft("early").text, TEXT);
  assertEquals(page.getDraft("early").attachments.map((attachment) => attachment.id), ["a1"]);
  assertEquals(restored, [["a1"]]);
});

test("text typed while the bytes are still promised keeps its image", async () => {
  const storage = fakeStorage();
  const database = fakeDatabase();
  await writeImageDraft(storage, database, "typing");

  database.ready = false;
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  page.setDraft("typing", { text: `${TEXT} 继续写`, attachments: [] });
  database.ready = true;
  page.retryDraftRestore();
  await settle();
  assertEquals(page.getDraft("typing").text, `${TEXT} 继续写`);
  assertEquals(page.getDraft("typing").attachments.length, 1);
  leavePage();
  await settle();
  assertEquals(database.records.get("typing")?.text, `${TEXT} 继续写`);
});

test("an image deleted while its bytes were promised does not come back", async () => {
  const storage = fakeStorage();
  const database = fakeDatabase();
  await writeImageDraft(storage, database, "deleted");

  database.ready = false;
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  page.setDraft("deleted", { text: "左右边框有点 更多文字", attachments: [] });
  database.ready = true;
  page.retryDraftRestore();
  await settle();
  assertEquals(page.getDraft("deleted"), { text: "左右边框有点 更多文字", attachments: [] });
});

test("a record that really is gone drops only its token", async () => {
  const storage = fakeStorage();
  const database = fakeDatabase();
  storage.setItem(
    KEY + "gone",
    JSON.stringify({ text: `    indented  ${TEXT}`, attachments: [], attachmentsInDatabase: true }),
  );
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  assertEquals(page.getDraft("gone").text, "    indented  左右边框有点 更多文字");
});

test("a draft sent before the database answered is not brought back by its record", async () => {
  const storage = fakeStorage();
  const database = fakeDatabase();
  await writeImageDraft(storage, database, "sent");

  database.ready = false;
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  page.setDraft("sent", { text: "", attachments: [] });
  assertEquals(storage.records.has(KEY + "sent"), false);
  database.ready = true;
  page.retryDraftRestore();
  await settle();
  assertEquals(page.getDraft("sent"), { text: "", attachments: [] });
  assertEquals(database.records.has("sent"), false);

  const next = await loadPage(storage);
  next.attachDraftDatabase(database);
  await settle();
  assertEquals(next.getDraft("sent"), { text: "", attachments: [] });
});

test("a save cannot land after the discard that followed it", async () => {
  const storage = fakeStorage();
  const operations: string[] = [];
  const writes = Promise.withResolvers<void>();
  const database = fakeDatabase((kind) => {
    operations.push(kind);
    if (operations.length === 2) writes.resolve();
  });
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  page.setDraft("ordered", { text: TEXT, attachments: [image("a1")] });
  page.setDraft("ordered", { text: "", attachments: [] });
  await writes.promise;
  assertEquals(operations, ["save", "discard"]);
  assertEquals(database.records.has("ordered"), false);
});

test("new attachment bytes start their write at once and hold a reload until they land", async () => {
  const storage = fakeStorage();
  const database = fakeDatabase();
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  page.setDraft("bytes", { text: TEXT, attachments: [image("a1")] });
  // No typing pause has elapsed, yet the mirror is written and the bytes are
  // on their way.
  assertEquals(mirror(storage, "bytes"), {
    text: TEXT,
    attachments: [],
    attachmentsInDatabase: true,
  });
  assertEquals(page.draftsDurable(), false);
  await settle();
  assertEquals(page.draftsDurable(), true);
  assertEquals(database.records.get("bytes")?.attachments.length, 1);
});

test("a reload leaves a text draft exactly as typed", async () => {
  const storage = fakeStorage();
  const text = "def f():\n    return  1  # two  spaces\n\n\ttabbed";
  const first = await loadPage(storage);
  first.setDraft("code", { text, attachments: [] });
  leavePage();
  const second = await loadPage(storage);
  assertEquals(second.getDraft("code").text, text);
});

test("discardDraft deletes IndexedDB attachment drafts immediately before listing without leaving keys", async () => {
  const storage = fakeStorage();
  const database = fakeDatabase();
  const tabB = await loadPage(storage);
  tabB.attachDraftDatabase(database);
  await settle();
  tabB.setDraft("cross-tab-removed", { text: TEXT, attachments: [image("a1")] });
  await settle();
  assertEquals(database.records.get("cross-tab-removed")?.attachments.length, 1);

  // Tab A receives removal even before its initial cacheSessions scan finishes.
  const tabA = await loadPage(storage);
  tabA.attachDraftDatabase({
    ...database,
    cacheSessions: async () => {
      throw new Error("scan failed");
    },
  });
  tabA.discardDraft("cross-tab-removed");
  await settle();
  assertEquals(database.records.has("cross-tab-removed"), false);
  assertEquals(storage.records.has(KEY + "cross-tab-removed"), false);

  // Both the receiving tab and a stale peer tab sharing localStorage are
  // fenced from recreating the removed session's draft without IndexedDB tombstones.
  tabA.setDraft("cross-tab-removed", { text: `${TEXT} late`, attachments: [image("a2")] });
  tabB.setDraft("cross-tab-removed", { text: `${TEXT} peer-late`, attachments: [image("a3")] });
  await settle();
  assertEquals(database.records.has("cross-tab-removed"), false);
  assertEquals(storage.records.has(KEY + "cross-tab-removed"), false);

  // A reloaded page sees no restored draft.
  const reloaded = await loadPage(storage);
  reloaded.attachDraftDatabase(database);
  await settle();
  assertEquals(reloaded.getDraft("cross-tab-removed"), { text: "", attachments: [] });
});

test("identical draft writes retain the captured repository revision", async () => {
  const page = await loadPage(fakeStorage());
  const attachment = image("same");
  page.setDraft("same-revision", { text: "ready", attachments: [attachment] });
  const captured = page.getDraft("same-revision");
  page.setDraft("same-revision", { text: "ready", attachments: [attachment] });
  if (page.getDraft("same-revision") !== captured) throw new Error("no-op replaced revision");
  page.setDraft("same-revision", { text: "ready", attachments: [{ ...attachment }] });
  if (page.getDraft("same-revision") === captured) throw new Error("new attachment did not replace revision");
});

test("mirrored text-only changes do not rewrite stored attachment bytes", async () => {
  const storage = fakeStorage();
  const operations: string[] = [];
  const database = fakeDatabase((kind) => operations.push(kind));
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  const attachment = image("a1");
  page.setDraft("text-only", { text: TEXT, attachments: [attachment] });
  await settle();
  page.setDraft("text-only", { text: TEXT + " more", attachments: [{ ...attachment }] });
  leavePage();
  await settle();
  assertEquals(operations, ["save"]);
  assertEquals(mirror(storage, "text-only"), {
    text: TEXT + " more", attachments: [], attachmentsInDatabase: true,
  });
  page.setDraft("text-only", { text: TEXT + " more", attachments: [image("a2")] });
  await settle();
  assertEquals(operations, ["save", "save"]);
});

test("a failed text mirror still updates the database fallback", async () => {
  const storage = fakeStorage();
  const database = fakeDatabase();
  const page = await loadPage(storage);
  page.attachDraftDatabase(database);
  await settle();
  const attachment = image("a1");
  page.setDraft("mirror-failure", { text: TEXT, attachments: [attachment] });
  await settle();
  storage.setItem = () => { throw new Error("quota"); };
  page.setDraft("mirror-failure", { text: TEXT + " more", attachments: [attachment] });
  leavePage();
  await settle();
  assertEquals(database.records.get("mirror-failure")?.text, TEXT + " more");
});

test("returning through a previous page keeps new-session text and never revives a sent draft", async () => {
  const storage = fakeStorage();
  const session = "n-rollback";
  const original = await loadPage(storage);
  original.setDraft(session, { text: "keep this locally", attachments: [] });
  original.setDraft("old", { text: "old text", attachments: [] });
  leavePage();
  // The previous bundle knows only the original prefix and only old sessions.
  for (const key of storage.records.keys()) {
    if (key.startsWith(KEY) && key !== KEY + "old") storage.removeItem(key);
  }
  const joined = await loadPage(storage);
  assertEquals(joined.getDraft(session).text, "keep this locally");
  assertEquals(joined.getDraft("old").text, "old text");
  joined.setDraft(session, { text: "", attachments: [] });
  const again = await loadPage(storage);
  assertEquals(again.getDraft(session).text, "");
});
